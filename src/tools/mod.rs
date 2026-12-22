pub mod edit;
pub mod jobs;
pub mod search;
pub mod web;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::io::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::approval::{ApprovalRequest, Choice, CHOICES_FULL, CHOICES_ONCE_DENY};
use crate::config::Settings;
use crate::fs_util::{atomic_write_bytes, expand_user, path_inside, realpath_lexically};
use crate::guardrails::sha256_hex;
use crate::store::Store;

pub const READ_MAX_LINES: usize = 2000;
pub const COUNT_LINES_UP_TO: u64 = 20 * 1024 * 1024;
pub const SHELL_MAX_BYTES: usize = 65_536;
pub const DIR_MAX_ENTRIES: usize = 200;
pub const READ_MAX_LINE_BYTES: usize = 256 * 1024;

pub const LOCAL_TOOLS: &[&str] = &[
    "list_dir",
    "read_file",
    "write_file",
    "run_shell",
    "battery_status",
];

pub const OWNER_GROUPS: &[&str] = &["skills", "memory", "cron", "web", "shell_jobs", "notes"];

pub const PURPOSE_DESC: &str = "One plain sentence for the owner, who reads it on a small screen before approving: what this does and why, in everyday words, no jargon. Example: 'Check how full storage is, because you asked why downloads fail.'";

#[derive(Debug, Clone)]
pub struct ToolError(pub String);

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for ToolError {}

pub struct ToolCtx<'a> {
    pub store: &'a Store,
    pub session_id: i64,
    pub guest: bool,
    pub actor: &'a str, // "foreground" | "review" | "cron"
    pub viewed: &'a mut HashSet<(String, String)>,
    pub staged: &'a mut Vec<String>,
    pub memory_failures: &'a mut usize,
    pub memory_notes: &'a mut Vec<String>,
    pub note_changes: &'a mut Vec<String>,
    pub edit_misses: &'a mut HashMap<String, usize>,
    pub live_history: &'a [Value],
    pub approve: &'a mut dyn FnMut(ApprovalRequest) -> Choice,
    pub on_event: &'a mut dyn FnMut(&str, &str),
}

pub fn int_arg(args: &Value, key: &str, default: i64, min: i64, max: i64) -> Result<i64, ToolError> {
    let Some(v) = args.get(key) else {
        return Ok(default);
    };
    if v.is_null() {
        return Ok(default);
    }
    let n = if let Some(i) = v.as_i64() {
        i
    } else if let Some(f) = v.as_f64() {
        if !f.is_finite() {
            return Err(ToolError(format!("{key} must be a finite integer")));
        }
        f as i64
    } else {
        return Err(ToolError(format!("{key} must be an integer")));
    };
    Ok(n.clamp(min, max))
}

pub fn off_limits(s: &Settings) -> Vec<PathBuf> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"));
    vec![
        s.config_dir.clone(),
        s.data_dir.clone(),
        s.notes_root(),
        home.join(".ssh"),
    ]
}

pub fn resolve_path(s: &Settings, raw: &str, guest: bool) -> Result<PathBuf, ToolError> {
    if raw.trim().is_empty() {
        return Err(ToolError("path must not be empty".to_string()));
    }
    if raw.contains('\0') {
        return Err(ToolError("path contains NUL byte".to_string()));
    }
    let expanded = expand_user(raw.trim());
    let joined = if expanded.is_absolute() {
        expanded
    } else {
        Path::new(&s.workdir).join(expanded)
    };
    let real = realpath_lexically(&joined)
        .map_err(|e| ToolError(format!("invalid path '{raw}': {e}")))?;

    for blocked in off_limits(s) {
        if let Ok(b_real) = realpath_lexically(&blocked) {
            if path_inside(&real, &b_real) {
                return Err(ToolError(format!("access to '{}' is blocked", raw.trim())));
            }
        }
    }
    if guest {
        let work = realpath_lexically(Path::new(&s.workdir))
            .map_err(|e| ToolError(format!("invalid workdir: {e}")))?;
        if !path_inside(&real, &work) {
            return Err(ToolError("guests may only access files inside workdir".to_string()));
        }
        if let Ok(rel) = real.strip_prefix(&work) {
            for comp in rel.components() {
                let s = comp.as_os_str().to_string_lossy();
                if s.starts_with('.') && s != "." {
                    return Err(ToolError("guests may not access hidden files".to_string()));
                }
            }
        }
    }
    Ok(real)
}

#[derive(Debug, Clone)]
pub struct ToolSpec {
    pub name: &'static str,
    pub group: &'static str,
    pub risky: bool,
    pub max_output: Option<usize>,
    pub spill: bool,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

pub fn all_tool_specs() -> &'static [ToolSpec] {
    static SPECS: std::sync::OnceLock<Vec<ToolSpec>> = std::sync::OnceLock::new();
    SPECS.get_or_init(|| {
        vec![
            ToolSpec {
                name: "list_dir",
                group: "core",
                risky: false,
                max_output: None,
                spill: true,
                description: "List files and folders inside a directory.",
                schema: || json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "Directory path (default: working directory)." }
                    },
                    "required": []
                }),
            },
            ToolSpec {
                name: "read_file",
                group: "core",
                risky: false,
                max_output: None,
                spill: false,
                description: "Read a UTF-8 text file, paged by lines. Long files include the next offset in the footer.",
                schema: || json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "Path to the file." },
                        "offset": { "type": "integer", "description": "1-based starting line (default 1)." },
                        "limit": { "type": "integer", "description": "Maximum lines to read (1-2000)." }
                    },
                    "required": ["path"]
                }),
            },
            ToolSpec {
                name: "write_file",
                group: "core",
                risky: true,
                max_output: None,
                spill: true,
                description: "Create or overwrite a UTF-8 text file. Requires owner approval.",
                schema: || json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "content": { "type": "string" },
                        "purpose": { "type": "string", "description": PURPOSE_DESC }
                    },
                    "required": ["path", "content", "purpose"]
                }),
            },
            ToolSpec {
                name: "edit_file",
                group: "core",
                risky: true,
                max_output: None,
                spill: true,
                description: "Replace exact text inside a UTF-8 file. Shows a diff for owner approval.",
                schema: || json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "old_string": { "type": "string" },
                        "new_string": { "type": "string" },
                        "replace_all": { "type": "boolean" },
                        "purpose": { "type": "string", "description": PURPOSE_DESC }
                    },
                    "required": ["path", "old_string", "new_string", "purpose"]
                }),
            },
            ToolSpec {
                name: "search_files",
                group: "core",
                risky: false,
                max_output: None,
                spill: true,
                description: "Search file contents by regex or find files by glob name.",
                schema: || json!({
                    "type": "object",
                    "properties": {
                        "pattern": { "type": "string" },
                        "path": { "type": "string" },
                        "mode": { "type": "string", "enum": ["content", "names"] },
                        "glob": { "type": "string" },
                        "context": { "type": "integer" },
                        "files_only": { "type": "boolean" },
                        "limit": { "type": "integer" }
                    },
                    "required": ["pattern"]
                }),
            },
            ToolSpec {
                name: "run_shell",
                group: "core",
                risky: true,
                max_output: None,
                spill: true,
                description: "Run a shell command on this device. Requires owner approval. Use background=true for slow commands.",
                schema: || json!({
                    "type": "object",
                    "properties": {
                        "command": { "type": "string" },
                        "timeout": { "type": "integer" },
                        "background": { "type": "boolean" },
                        "purpose": { "type": "string", "description": PURPOSE_DESC }
                    },
                    "required": ["command", "purpose"]
                }),
            },
            ToolSpec {
                name: "shell_jobs",
                group: "shell_jobs",
                risky: false,
                max_output: None,
                spill: true,
                description: "List, inspect logs of, or stop background shell jobs.",
                schema: || json!({
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["list", "log", "kill"] },
                        "id": { "type": "string" }
                    },
                    "required": ["action"]
                }),
            },
            ToolSpec {
                name: "battery_status",
                group: "core",
                risky: false,
                max_output: None,
                spill: true,
                description: "Check battery level, charging state, and temperature.",
                schema: || json!({ "type": "object", "properties": {}, "required": [] }),
            },
            ToolSpec {
                name: "web_fetch",
                group: "web",
                risky: false,
                max_output: Some(21_000),
                spill: false, // Audit fix: web_fetch already calls spill::fit internally.
                description: "Fetch a public http(s) web page as text with links.",
                schema: || json!({
                    "type": "object",
                    "properties": { "url": { "type": "string" } },
                    "required": ["url"]
                }),
            },
            ToolSpec {
                name: "web_search",
                group: "web",
                risky: false,
                max_output: Some(8000),
                spill: true,
                description: "Search the web (Brave Search if brave.key is configured, else DuckDuckGo HTML).",
                schema: || json!({
                    "type": "object",
                    "properties": {
                        "query": { "type": "string" },
                        "limit": { "type": "integer" }
                    },
                    "required": ["query"]
                }),
            },
            ToolSpec {
                name: "skills_list",
                group: "skills",
                risky: false,
                max_output: None,
                spill: true,
                description: "List saved skills.",
                schema: || json!({
                    "type": "object",
                    "properties": { "category": { "type": "string" } },
                    "required": []
                }),
            },
            ToolSpec {
                name: "skill_view",
                group: "skills",
                risky: false,
                max_output: Some(13_500),
                spill: true,
                description: "Load a skill's SKILL.md or a support file (paged).",
                schema: || json!({
                    "type": "object",
                    "properties": {
                        "name": { "type": "string" },
                        "file_path": { "type": "string" },
                        "page": { "type": "integer" }
                    },
                    "required": ["name"]
                }),
            },
            ToolSpec {
                name: "skill_manage",
                group: "skills",
                risky: false,
                max_output: None,
                spill: true,
                description: "Create, patch, write/remove support files, or archive a skill.",
                schema: || json!({
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["create", "patch", "write_file", "remove_file", "delete"] },
                        "name": { "type": "string" },
                        "purpose": { "type": "string", "description": PURPOSE_DESC },
                        "content": { "type": "string" },
                        "category": { "type": "string" },
                        "old_string": { "type": "string" },
                        "new_string": { "type": "string" },
                        "replace_all": { "type": "boolean" },
                        "file_path": { "type": "string" },
                        "file_content": { "type": "string" }
                    },
                    "required": ["action", "name", "purpose"]
                }),
            },
            ToolSpec {
                name: "memory",
                group: "memory",
                risky: false,
                max_output: None,
                spill: true,
                description: "Save, patch, or remove persistent facts in MEMORY.md or USER.md.",
                schema: || json!({
                    "type": "object",
                    "properties": {
                        "target": { "type": "string", "enum": ["memory", "user"] },
                        "action": { "type": "string", "enum": ["add", "patch", "remove"] },
                        "content": { "type": "string" },
                        "old_text": { "type": "string" },
                        "operations": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "action": { "type": "string" },
                                    "content": { "type": "string" },
                                    "old_text": { "type": "string" }
                                },
                                "required": ["action"]
                            }
                        }
                    },
                    "required": ["target"]
                }),
            },
            ToolSpec {
                name: "session_search",
                group: "memory",
                risky: false,
                max_output: Some(9000),
                spill: true,
                description: "Search, scroll, read, or browse past owner conversations.",
                schema: || json!({
                    "type": "object",
                    "properties": {
                        "query": { "type": "string" },
                        "limit": { "type": "integer" },
                        "sort": { "type": "string", "enum": ["relevance", "newest", "oldest"] },
                        "after": { "type": "string" },
                        "before": { "type": "string" },
                        "exclude_session_ids": { "type": "array", "items": { "type": "integer" } },
                        "session_id": { "type": "integer" },
                        "around_message_id": { "type": "integer" }
                    },
                    "required": []
                }),
            },
            ToolSpec {
                name: "notes_search",
                group: "notes",
                risky: false,
                max_output: None,
                spill: true,
                description: "Search the Markdown notes vault by text, tag, or folder.",
                schema: || json!({
                    "type": "object",
                    "properties": {
                        "query": { "type": "string" },
                        "tag": { "type": "string" },
                        "folder": { "type": "string" },
                        "limit": { "type": "integer" }
                    },
                    "required": []
                }),
            },
            ToolSpec {
                name: "note_read",
                group: "notes",
                risky: false,
                max_output: None,
                spill: true,
                description: "Read a note from the vault (paged), with its revision, links, and backlinks.",
                schema: || json!({
                    "type": "object",
                    "properties": {
                        "name": { "type": "string" },
                        "section": { "type": "string" },
                        "page": { "type": "integer" }
                    },
                    "required": ["name"]
                }),
            },
            ToolSpec {
                name: "note_write",
                group: "notes",
                risky: false,
                max_output: None,
                spill: true,
                description: "Create, append to, or replace a note in the Markdown vault.",
                schema: || json!({
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["create", "append", "replace"] },
                        "name": { "type": "string" },
                        "content": { "type": "string" },
                        "section": { "type": "string" },
                        "rev": { "type": "string" },
                        "tags": { "type": "array", "items": { "type": "string" } },
                        "aliases": { "type": "array", "items": { "type": "string" } }
                    },
                    "required": ["action", "name", "content"]
                }),
            },
            ToolSpec {
                name: "note_edit",
                group: "notes",
                risky: false,
                max_output: None,
                spill: true,
                description: "Replace one piece of text inside a note.",
                schema: || json!({
                    "type": "object",
                    "properties": {
                        "name": { "type": "string" },
                        "old_text": { "type": "string" },
                        "new_text": { "type": "string" }
                    },
                    "required": ["name", "old_text", "new_text"]
                }),
            },
            ToolSpec {
                name: "note_move",
                group: "notes",
                risky: false,
                max_output: None,
                spill: true,
                description: "Rename or move a note and rewrite links pointing to it.",
                schema: || json!({
                    "type": "object",
                    "properties": {
                        "name": { "type": "string" },
                        "to": { "type": "string" }
                    },
                    "required": ["name", "to"]
                }),
            },
            ToolSpec {
                name: "note_trash",
                group: "notes",
                risky: false,
                max_output: None,
                spill: true,
                description: "Move a note into the vault's .trash folder (nothing is erased).",
                schema: || json!({
                    "type": "object",
                    "properties": { "name": { "type": "string" } },
                    "required": ["name"]
                }),
            },
            ToolSpec {
                name: "cron",
                group: "cron",
                risky: false,
                max_output: Some(6000),
                spill: true,
                description: "Manage scheduled jobs (create, list, update, pause, resume, remove, run).",
                schema: || json!({
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["create", "list", "update", "pause", "resume", "remove", "run"] },
                        "job_id": { "type": "string" },
                        "schedule": { "type": "string" },
                        "prompt": { "type": "string" },
                        "name": { "type": "string" },
                        "repeat": { "type": "integer" },
                        "script": { "type": "string" },
                        "no_agent": { "type": "boolean" },
                        "catch_up": { "type": "boolean" },
                        "purpose": { "type": "string" }
                    },
                    "required": ["action"]
                }),
            },
        ]
    })
}

pub fn find_spec(name: &str) -> Option<&'static ToolSpec> {
    all_tool_specs().iter().find(|t| t.name == name)
}

pub fn available(guest: bool, disabled: &[String]) -> Vec<&'static str> {
    all_tool_specs()
        .iter()
        .filter(|t| {
            if disabled.iter().any(|d| d == t.name) {
                return false;
            }
            if guest && (t.risky || OWNER_GROUPS.contains(&t.group)) {
                return false;
            }
            true
        })
        .map(|t| t.name)
        .collect()
}

pub fn schemas(names: &[&str], compact: bool) -> Vec<Value> {
    names
        .iter()
        .filter_map(|&n| {
            let spec = find_spec(n)?;
            let (desc, params) = if compact {
                compact_schema(n, spec.description, (spec.schema)())
            } else {
                (spec.description, (spec.schema)())
            };
            Some(json!({
                "type": "function",
                "function": {
                    "name": n,
                    "description": desc,
                    "parameters": params,
                }
            }))
        })
        .collect()
}

fn compact_schema(name: &str, default_desc: &str, default_params: Value) -> (&'static str, Value) {
    let short_purpose = json!({ "type": "string", "description": "Why, in one plain sentence for the owner." });
    let path_p = json!({ "type": "string", "description": "Path relative to the working folder." });
    let folder_p = json!({ "type": "string", "description": "Folder name relative to the working folder." });
    match name {
        "list_dir" => (
            "List a folder.",
            json!({ "type": "object", "properties": { "path": folder_p }, "required": [] }),
        ),
        "read_file" => (
            "Read a text file. A long file comes in pieces; the footer says the next offset.",
            json!({ "type": "object", "properties": { "path": path_p, "offset": { "type": "integer" } }, "required": ["path"] }),
        ),
        "write_file" => (
            "Create or overwrite a text file. The owner approves it first.",
            json!({ "type": "object", "properties": { "path": path_p, "content": { "type": "string" }, "purpose": short_purpose }, "required": ["path", "content", "purpose"] }),
        ),
        "run_shell" => (
            "Run a shell command on this device. The owner approves it first.",
            json!({ "type": "object", "properties": { "command": { "type": "string" }, "purpose": short_purpose }, "required": ["command", "purpose"] }),
        ),
        "battery_status" => (
            "Battery level, charging state and temperature.",
            json!({ "type": "object", "properties": {}, "required": [] }),
        ),
        _ => (Box::leak(default_desc.to_string().into_boxed_str()), default_params),
    }
}

/// Strict boolean parsing for `background` (Audit fix: never accepts 1/0 ints).
pub fn shell_mode(s: &Settings, args: &Value) -> (bool, f64) {
    let asked = args.get("timeout").and_then(|v| {
        v.as_f64()
            .filter(|f| f.is_finite() && *f >= 1.0)
            .or_else(|| v.as_i64().filter(|i| *i >= 1).map(|i| i as f64))
    });
    let bg_arg = match args.get("background") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(st)) => st.eq_ignore_ascii_case("true"),
        _ => false,
    };
    let timeout = asked.unwrap_or(s.shell_timeout).min(s.shell_timeout);
    let over_limit = asked.is_some_and(|t| t > s.shell_timeout);
    (bg_arg || over_limit, timeout)
}

pub fn action_key(s: &Settings, name: &str, args: &mut Value) -> Result<String, ToolError> {
    let cwd = realpath_lexically(Path::new(&s.workdir))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| s.workdir.clone());
    let mut effect = BTreeMap::new();
    effect.insert("tool".to_string(), Value::String(name.to_string()));
    effect.insert("cwd".to_string(), Value::String(cwd));
    match name {
        "run_shell" => {
            let cmd = args
                .get("command")
                .and_then(Value::as_str)
                .filter(|c| !c.trim().is_empty())
                .ok_or_else(|| ToolError("command must be a non-empty string".to_string()))?;
            let (bg, _) = shell_mode(s, args);
            effect.insert("command".to_string(), Value::String(cmd.to_string()));
            effect.insert("background".to_string(), Value::Bool(bg));
        }
        "write_file" => {
            let raw_path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError("path must be a string".to_string()))?;
            let content = args
                .get("content")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError("content must be a string".to_string()))?
                .to_string();
            let resolved = resolve_path(s, raw_path, false)?;
            let rstr = resolved.to_string_lossy().into_owned();
            if let Some(obj) = args.as_object_mut() {
                obj.insert("path".to_string(), Value::String(rstr.clone()));
            }
            effect.insert("path".to_string(), Value::String(rstr));
            effect.insert("content".to_string(), Value::String(content));
        }
        "edit_file" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError("path must be a string".to_string()))?;
            let diff = args
                .get("_diff")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError("edit_file missing prepared diff".to_string()))?;
            effect.insert("path".to_string(), Value::String(path.to_string()));
            effect.insert("diff".to_string(), Value::String(diff.to_string()));
        }
        _ => {
            return Err(ToolError("no reusable approval for this tool".to_string()));
        }
    }
    let obj: serde_json::Map<String, Value> = effect.into_iter().collect();
    let canonical = serde_json::to_string(&Value::Object(obj)).unwrap_or_default();
    Ok(sha256_hex(&canonical))
}

pub fn describe_call(name: &str, args: &Value, s: &Settings, reusable: bool) -> ApprovalRequest {
    let purpose = args.get("purpose").and_then(Value::as_str).unwrap_or("");
    let choices = if reusable && matches!(name, "run_shell" | "write_file" | "edit_file") {
        CHOICES_FULL
    } else {
        CHOICES_ONCE_DENY
    };
    match name {
        "run_shell" => {
            let cmd = args.get("command").and_then(Value::as_str).unwrap_or("");
            let (bg, timeout) = shell_mode(s, args);
            let title = if bg {
                "Run a shell command in the background (up to 30 min)"
            } else {
                "Run a shell command"
            };
            let detail = if bg {
                format!("$ {cmd}")
            } else {
                format!("$ {cmd}\n(timeout: {timeout:.0}s)")
            };
            let summary = format!("run_shell: {:?}", cmd.chars().take(80).collect::<String>());
            ApprovalRequest::new(summary, title, purpose, detail, choices, None)
        }
        "write_file" => {
            let path = args.get("path").and_then(Value::as_str).unwrap_or("");
            let content = args.get("content").and_then(Value::as_str).unwrap_or("");
            let exists = resolve_path(s, path, false).map(|p| p.exists()).unwrap_or(false);
            let title = if exists {
                "Overwrite a file"
            } else {
                "Create a file"
            };
            let chars: Vec<char> = content.chars().collect();
            // Audit fix H7: show byte count + head and tail preview when > 300 chars.
            let preview = if chars.len() <= 300 {
                content.to_string()
            } else {
                let head: String = chars[..200].iter().collect();
                let tail: String = chars[chars.len() - 100..].iter().collect();
                format!(
                    "{head}\n... [{} more chars] ...\n{tail}",
                    chars.len() - 300
                )
            };
            let detail = format!("File: {path} ({} bytes)\n{preview}", content.len());
            let summary = format!("write_file: {path} ({} bytes)", content.len());
            ApprovalRequest::new(summary, title, purpose, detail, choices, None)
        }
        "edit_file" => {
            let path = args.get("path").and_then(Value::as_str).unwrap_or("");
            let diff = args.get("_diff").and_then(Value::as_str).unwrap_or("");
            let note = args.get("_note").and_then(Value::as_str).unwrap_or("");
            let mut detail = format!("File: {path}\n{}", edit::card_diff(diff));
            if !note.is_empty() {
                detail.push_str(&format!("\n({note})"));
            }
            let summary = format!("edit_file: {path}");
            ApprovalRequest::new(summary, "Edit a file", purpose, detail, choices, None)
        }
        _ => {
            let shown = serde_json::to_string(args).unwrap_or_else(|_| "{}".to_string());
            let summary = format!("{name}: {}", shown.chars().take(100).collect::<String>());
            ApprovalRequest::new(summary, name, purpose, shown, choices, None)
        }
    }
}

// ---- Core Handlers ----

pub fn handle_list_dir(s: &Settings, args: &Value, ctx: &mut ToolCtx<'_>) -> Result<String, ToolError> {
    let raw = args.get("path").and_then(Value::as_str).unwrap_or(".");
    let dir = resolve_path(s, raw, ctx.guest)?;
    if !dir.is_dir() {
        return Err(ToolError(format!("{} is not a directory", dir.display())));
    }
    let rd = fs::read_dir(&dir)
        .map_err(|e| ToolError(format!("cannot list {}: {e}", dir.display())))?;
    let mut entries: Vec<(String, String)> = Vec::new();
    for item in rd.filter_map(Result::ok) {
        let name = item.file_name().to_string_lossy().into_owned();
        if ctx.guest && name.starts_with('.') {
            continue;
        }
        let child = dir.join(&name);
        // Apply full confinement (including symlink target resolution) per entry.
        let Ok(resolved) = resolve_path(s, &child.to_string_lossy(), ctx.guest) else {
            continue;
        };
        let line = match fs::metadata(&resolved) {
            Ok(meta) if meta.is_dir() => format!("{name}/"),
            Ok(meta) => format!("{name}  {} bytes", meta.len()),
            Err(_) => format!("{name}  (unreadable)"),
        };
        entries.push((name, line));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let total = entries.len();
    let mut lines = vec![dir.to_string_lossy().into_owned()];
    if entries.is_empty() {
        lines.push("(empty)".to_string());
    } else {
        for (_, l) in entries.into_iter().take(DIR_MAX_ENTRIES) {
            lines.push(l);
        }
        if total > DIR_MAX_ENTRIES {
            lines.push(format!(
                "... ({} more entries not shown)",
                total - DIR_MAX_ENTRIES
            ));
        }
    }
    Ok(lines.join("\n"))
}

pub fn handle_read_file(s: &Settings, args: &Value, ctx: &mut ToolCtx<'_>) -> Result<String, ToolError> {
    let raw = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError("path must be a string".to_string()))?;
    let p = resolve_path(s, raw, ctx.guest)?;
    let meta = fs::metadata(&p)
        .map_err(|e| ToolError(format!("cannot read {}: {e}", p.display())))?;
    if !meta.is_file() {
        return Err(ToolError(format!("{} is not a regular file", p.display())));
    }
    let mut file = File::open(&p)
        .map_err(|e| ToolError(format!("cannot read {}: {e}", p.display())))?;
    let mut probe = [0u8; 8192];
    let n_probe = file
        .read(&mut probe)
        .map_err(|e| ToolError(format!("cannot read {}: {e}", p.display())))?;
    if probe[..n_probe].contains(&0) {
        return Err(ToolError(format!("{} looks like a binary file", p.display())));
    }
    drop(file);

    let mut offset = int_arg(args, "offset", 1, 0, i64::MAX)? as usize;
    if offset == 0 {
        offset = 1;
    }
    let limit = int_arg(args, "limit", READ_MAX_LINES as i64, 1, READ_MAX_LINES as i64)? as usize;
    let budget = (s.tool_output_chars.saturating_sub(300)).max(1000) as usize;
    let count_lines = meta.len() <= COUNT_LINES_UP_TO;

    use std::io::BufRead;
    let mut reader = io::BufReader::new(
        File::open(&p).map_err(|e| ToolError(format!("cannot read {}: {e}", p.display())))?,
    );
    let mut line_buf = Vec::new();
    let mut collected = String::new();
    let mut total_lines = 0usize;
    let mut shown_lines = 0usize;
    let mut end_line = offset.saturating_sub(1);
    let mut chars_used = 0usize;
    let mut cut_line = false;
    let mut more = false;

    loop {
        line_buf.clear();
        // Audit fix: cap single-line read to prevent OOM on giant minified lines.
        let mut take = (&mut reader).take((READ_MAX_LINE_BYTES as u64) + 1);
        let n = take
            .read_until(b'\n', &mut line_buf)
            .map_err(|e| ToolError(format!("error reading {}: {e}", p.display())))?;
        if n == 0 {
            break;
        }
        let line_hit_byte_cap = n > READ_MAX_LINE_BYTES && !line_buf.ends_with(b"\n");
        if line_hit_byte_cap {
            // Drain remainder of this overly long line safely without buffering.
            let mut skip = [0u8; 4096];
            loop {
                match reader.read(&mut skip) {
                    Ok(0) => break,
                    Ok(k) => {
                        if skip[..k].contains(&b'\n') {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        }
        total_lines += 1;
        if total_lines < offset {
            continue;
        }
        if more {
            if !count_lines {
                break;
            }
            continue;
        }
        let line_str = String::from_utf8_lossy(&line_buf);
        let line_chars = line_str.chars().count();
        if shown_lines == 0 && (line_chars > budget || line_hit_byte_cap) {
            let head: String = line_str.chars().take(budget).collect();
            collected.push_str(&head);
            collected.push('\n');
            shown_lines = 1;
            end_line = total_lines;
            cut_line = true;
            // Audit fix: only set more=true if another line actually exists after this one!
            if line_buf.ends_with(b"\n") {
                let mut peek = [0u8; 1];
                let has_next = reader.read(&mut peek).unwrap_or(0) > 0;
                more = has_next;
                if has_next && count_lines && peek[0] == b'\n' {
                    total_lines += 1;
                }
            }
            break;
        }
        if shown_lines >= limit || (shown_lines > 0 && chars_used + line_chars > budget) {
            more = true;
            if !count_lines {
                break;
            }
            continue;
        }
        collected.push_str(&line_str);
        chars_used += line_chars;
        shown_lines += 1;
        end_line = total_lines;
    }

    if offset > 1 && shown_lines == 0 {
        return Err(ToolError(format!(
            "offset {offset} is past the end of {} ({total_lines} lines)",
            p.display()
        )));
    }
    if offset == 1 && !more && !cut_line {
        if s.is_local() {
            return Ok(format!("[{raw}, {total_lines} lines]\n{collected}"));
        }
        return Ok(collected);
    }
    let of = if count_lines {
        format!("of {total_lines}")
    } else {
        "of a file too big to count".to_string()
    };
    let cut_note = if cut_line {
        format!("; line {end_line} is longer than {budget} characters and was cut")
    } else {
        String::new()
    };
    let more_note = if more {
        format!(". Read on with read_file offset={}", end_line + 1)
    } else {
        String::new()
    };
    Ok(format!(
        "{collected}\n[{}: lines {offset}-{end_line} {of}{cut_note}{more_note}]",
        p.display()
    ))
}

pub fn handle_write_file(s: &Settings, args: &Value, ctx: &mut ToolCtx<'_>) -> Result<String, ToolError> {
    let raw = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError("path must be a string".to_string()))?;
    let content = args
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError("content must be a string".to_string()))?;
    let p = resolve_path(s, raw, ctx.guest)?;
    if p.is_dir() {
        return Err(ToolError(format!("{} is a directory", p.display())));
    }
    let hint = edit::write_hint(&p, content);
    atomic_write_bytes(&p, content.as_bytes(), 0o644, true)
        .map_err(|e| ToolError(format!("cannot write {}: {e}", p.display())))?;
    Ok(format!("wrote {} bytes to {}{hint}", content.len(), p.display()))
}

/// Lets a caller see output as it comes and stop the command.
pub struct Watch<'a> {
    pub cancel: &'a AtomicBool,
    pub on_output: &'a mut dyn FnMut(&[u8]),
}

pub const STOPPED: &str = "stopped by the owner";

pub fn run_bounded(
    program: &str,
    cmd_args: &[&str],
    cwd: &Path,
    env_override: Option<&[(String, String)]>,
    timeout_s: f64,
    max_bytes: usize,
) -> Result<(i32, Vec<u8>, Vec<u8>, bool), ToolError> {
    run_watched(program, cmd_args, cwd, env_override, timeout_s, max_bytes, None)
}

pub fn run_watched(
    program: &str,
    cmd_args: &[&str],
    cwd: &Path,
    env_override: Option<&[(String, String)]>,
    timeout_s: f64,
    max_bytes: usize,
    mut watch: Option<&mut Watch<'_>>,
) -> Result<(i32, Vec<u8>, Vec<u8>, bool), ToolError> {
    let mut cmd = Command::new(program);
    cmd.args(cmd_args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(vars) = env_override {
        cmd.env_clear();
        for (k, v) in vars {
            cmd.env(k, v);
        }
    }
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| ToolError(format!("failed to run {program}: {e}")))?;
    let pgid = child.id() as i32;
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    set_nb(stdout.as_ref().map(|s| s.as_raw_fd()));
    set_nb(stderr.as_ref().map(|s| s.as_raw_fd()));

    let mut out_buf = Vec::new();
    let mut err_buf = Vec::new();
    let mut tmp = [0u8; 8192];
    let mut overflow = false;
    let deadline = Instant::now() + Duration::from_secs_f64(timeout_s.max(0.05));
    let cancel = watch.as_ref().map(|w| w.cancel);
    let is_stopped = || cancel.is_some_and(|c| c.load(Ordering::Relaxed));

    loop {
        if is_stopped() {
            kill_pg(pgid);
            let _ = child.wait();
            return Err(ToolError(STOPPED.to_string()));
        }
        if stdout.is_none() && stderr.is_none() {
            break;
        }
        let now = Instant::now();
        if now >= deadline {
            kill_pg(pgid);
            let _ = child.wait();
            return Err(ToolError(format!(
                "command timed out after {timeout_s}s"
            )));
        }
        let wait_ms = deadline
            .duration_since(now)
            .as_millis()
            .clamp(1, 200) as i32;
        let mut fds = Vec::new();
        if let Some(ref o) = stdout {
            fds.push(libc::pollfd { fd: o.as_raw_fd(), events: libc::POLLIN, revents: 0 });
        }
        if let Some(ref e) = stderr {
            fds.push(libc::pollfd { fd: e.as_raw_fd(), events: libc::POLLIN, revents: 0 });
        }
        unsafe {
            libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, wait_ms);
        }
        let (seen_out, seen_err) = (out_buf.len(), err_buf.len());
        let full = drain_bounded(&mut stdout, &mut out_buf, &err_buf, &mut tmp, max_bytes)
            || drain_bounded(&mut stderr, &mut err_buf, &out_buf, &mut tmp, max_bytes);
        if let Some(w) = watch.as_deref_mut() {
            for fresh in [&out_buf[seen_out..], &err_buf[seen_err..]] {
                if !fresh.is_empty() {
                    (w.on_output)(fresh);
                }
            }
        }
        if full {
            overflow = true;
            kill_pg(pgid);
            break;
        }
    }

    let code = loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                use std::os::unix::process::ExitStatusExt;
                break st.code().unwrap_or_else(|| -st.signal().unwrap_or(1));
            }
            Ok(None) => {
                if is_stopped() {
                    kill_pg(pgid);
                    let _ = child.wait();
                    return Err(ToolError(STOPPED.to_string()));
                }
                if Instant::now() >= deadline {
                    kill_pg(pgid);
                    let _ = child.wait();
                    return Err(ToolError(format!(
                        "command timed out after {timeout_s}s"
                    )));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                kill_pg(pgid);
                return Err(ToolError(format!("wait failed: {e}")));
            }
        }
    };
    Ok((code, out_buf, err_buf, overflow))
}

fn set_nb(fd: Option<i32>) {
    if let Some(fd) = fd {
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL, 0);
            if flags >= 0 {
                libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
            }
        }
    }
}

fn drain_bounded(
    pipe: &mut Option<impl Read>,
    dst: &mut Vec<u8>,
    other: &[u8],
    tmp: &mut [u8],
    max_bytes: usize,
) -> bool {
    let mut eof = false;
    let mut overflow = false;
    if let Some(r) = pipe.as_mut() {
        loop {
            match r.read(tmp) {
                Ok(0) => {
                    eof = true;
                    break;
                }
                Ok(n) => {
                    let used = dst.len() + other.len();
                    if used + n > max_bytes {
                        let room = max_bytes.saturating_sub(used);
                        dst.extend_from_slice(&tmp[..room]);
                        overflow = true;
                        break;
                    }
                    dst.extend_from_slice(&tmp[..n]);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(_) => {
                    eof = true;
                    break;
                }
            }
        }
    }
    if eof {
        *pipe = None;
    }
    overflow
}

fn kill_pg(pgid: i32) {
    if pgid > 1 {
        unsafe {
            libc::killpg(pgid, libc::SIGKILL);
        }
    }
}

pub fn handle_run_shell(s: &Settings, args: &Value, ctx: &mut ToolCtx<'_>) -> Result<String, ToolError> {
    run_shell(s, args, ctx.guest, None)
}

pub fn run_shell(
    s: &Settings,
    args: &Value,
    guest: bool,
    watch: Option<&mut Watch<'_>>,
) -> Result<String, ToolError> {
    if guest {
        return Err(ToolError("denied: risky tools are for the owner only".to_string()));
    }
    let command = args
        .get("command")
        .and_then(Value::as_str)
        .filter(|c| !c.trim().is_empty())
        .ok_or_else(|| ToolError("command must be a non-empty string".to_string()))?;
    let (bg, timeout) = shell_mode(s, args);
    if bg {
        if s.is_local() {
            return Err(ToolError(
                "background shell runs are disabled on the local profile".to_string(),
            ));
        }
        let purpose = args.get("purpose").and_then(Value::as_str).unwrap_or("");
        return jobs::start(s, command, purpose).map_err(|e| ToolError(e.0));
    }
    let shell = jobs::pick_shell();
    let (code, out_b, err_b, overflow) = run_watched(
        shell,
        &["-c", command],
        Path::new(&s.workdir),
        None,
        timeout,
        SHELL_MAX_BYTES,
        watch,
    )
    .map_err(|e| {
        if e.0.contains("timed out") {
            ToolError(format!(
                "{}. For long commands, pass background=true.",
                e.0
            ))
        } else {
            e
        }
    })?;
    let mut parts = Vec::new();
    if overflow {
        parts.push(format!(
            "error: shell output exceeded {SHELL_MAX_BYTES} bytes; process group stopped"
        ));
    }
    parts.push(format!("exit code {code}"));
    let stdout = String::from_utf8_lossy(&out_b);
    let stderr = String::from_utf8_lossy(&err_b);
    if !stdout.is_empty() {
        parts.push(format!("stdout:\n{}", stdout.trim_end()));
    }
    if !stderr.is_empty() {
        parts.push(format!("stderr:\n{}", stderr.trim_end()));
    }
    Ok(parts.join("\n"))
}

pub fn handle_shell_jobs(s: &Settings, args: &Value, ctx: &mut ToolCtx<'_>) -> Result<String, ToolError> {
    // Audit fix: defense-in-depth guest check.
    if ctx.guest {
        return Err(ToolError("shell_jobs is for the owner only".to_string()));
    }
    let action = args.get("action").and_then(Value::as_str).unwrap_or("list");
    match action {
        "list" => Ok(jobs::list(s)),
        "log" => {
            let id = args
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError("id is required for action='log'".to_string()))?;
            jobs::log(s, id).map_err(|e| ToolError(e.0))
        }
        "kill" => {
            let id = args
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError("id is required for action='kill'".to_string()))?;
            jobs::kill(s, id).map_err(|e| ToolError(e.0))
        }
        _ => Err(ToolError(format!("unknown shell_jobs action '{action}'"))),
    }
}

/// The battery as the Android app last reported it. Empty outside the app.
pub static APP_BATTERY: Mutex<Option<Value>> = Mutex::new(None);

pub fn handle_battery_status(s: &Settings) -> Result<String, ToolError> {
    if let Some(v) = APP_BATTERY.lock().ok().and_then(|g| g.clone()) {
        return Ok(v.to_string());
    }
    // Android hides the battery's files from apps, so in Termux its own program is the way.
    if let Some(v) = crate::device::battery(Path::new("/sys/class/power_supply")) {
        return Ok(v.to_string());
    }
    if !crate::manage::which_exists("termux-battery-status") {
        return Err(ToolError(
            "this device doesn't say anything about a battery (in Termux, it needs the termux-api package and the Termux:API app)".to_string(),
        ));
    }
    let (code, out_b, err_b, overflow) = run_bounded(
        "termux-battery-status",
        &[],
        Path::new(&s.workdir),
        None,
        15.0,
        SHELL_MAX_BYTES,
    )?;
    if overflow {
        return Err(ToolError("termux-battery-status output exceeded limit".to_string()));
    }
    if code != 0 {
        let err = String::from_utf8_lossy(&err_b);
        return Err(ToolError(format!(
            "termux-battery-status failed (exit {code}): {}",
            err.trim()
        )));
    }
    let parsed: Value = serde_json::from_slice(&out_b)
        .map_err(|e| ToolError(format!("invalid JSON from termux-battery-status: {e}")))?;
    let Some(obj) = parsed.as_object() else {
        return Err(ToolError(
            "unexpected non-object JSON from termux-battery-status".to_string(),
        ));
    };
    let mut kept = serde_json::Map::new();
    for k in ["percentage", "status", "plugged", "health", "temperature"] {
        if let Some(v) = obj.get(k) {
            kept.insert(k.to_string(), v.clone());
        }
    }
    Ok(serde_json::to_string(&Value::Object(kept)).unwrap_or_else(|_| "{}".to_string()))
}
