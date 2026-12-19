use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use globset::Glob;
use regex::Regex;
use serde_json::Value;
use walkdir::WalkDir;

use crate::config::Settings;
use crate::fs_util::path_inside;
use crate::tools::{int_arg, off_limits, resolve_path, ToolCtx, ToolError};

pub const DEFAULT_LIMIT: usize = 50;
pub const MAX_LIMIT: usize = 200;
pub const MAX_CONTEXT: usize = 3;
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_FILES: usize = 20_000;
pub const DEADLINE_S: u64 = 20;
pub const LINE_CHARS: usize = 300;
const SKIP_DIRS: &[&str] = &[".git", "node_modules", "__pycache__"];

fn clip_line(s: &str) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(LINE_CHARS).collect();
    if chars.next().is_some() {
        format!("{head} [...]")
    } else {
        head
    }
}

/// Native Rust search_files using walkdir + globset + linear-time regex (ReDoS-proof).
/// Prunes off_limits, SKIP_DIRS, and hidden dirs during traversal.
pub fn handle(s: &Settings, args: &Value, ctx: &mut ToolCtx<'_>) -> Result<String, ToolError> {
    let pattern = args
        .get("pattern")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError("pattern must be a string".to_string()))?;
    if pattern.is_empty() {
        return Err(ToolError("pattern must not be empty".to_string()));
    }
    let raw_path = args.get("path").and_then(Value::as_str).unwrap_or(".");
    let root = resolve_path(s, raw_path, ctx.guest)?;
    let mode = args.get("mode").and_then(Value::as_str).unwrap_or("content");
    if mode != "content" && mode != "names" {
        return Err(ToolError("mode must be 'content' or 'names'".to_string()));
    }
    let glob_matcher = match args.get("glob").and_then(Value::as_str) {
        Some(g) if !g.is_empty() => Some(
            Glob::new(g)
                .map_err(|e| ToolError(format!("bad glob {g:?}: {e}")))?
                .compile_matcher(),
        ),
        _ => None,
    };
    let context = int_arg(args, "context", 0, 0, MAX_CONTEXT as i64)? as usize;
    let files_only = args
        .get("files_only")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let limit = int_arg(args, "limit", DEFAULT_LIMIT as i64, 1, MAX_LIMIT as i64)? as usize;

    let blocked: Vec<PathBuf> = off_limits(s);
    let is_blocked = |p: &Path| blocked.iter().any(|b| path_inside(p, b));
    let deadline = Instant::now() + Duration::from_secs(DEADLINE_S);

    if mode == "names" {
        if !root.is_dir() {
            return Err(ToolError(format!("{} is not a directory", root.display())));
        }
        let pat_glob = Glob::new(pattern)
            .map_err(|e| ToolError(format!("bad name pattern {pattern:?}: {e}")))?
            .compile_matcher();
        let mut results = Vec::new();
        let mut files_seen = 0usize;
        let mut truncated = false;

        let walker = WalkDir::new(&root)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| {
                if e.depth() == 0 {
                    return true;
                }
                let name = e.file_name().to_string_lossy();
                if e.file_type().is_dir() {
                    if SKIP_DIRS.contains(&name.as_ref()) || name.starts_with('.') {
                        return false;
                    }
                    if is_blocked(e.path()) {
                        return false;
                    }
                }
                true
            });

        for entry in walker.filter_map(Result::ok) {
            if Instant::now() >= deadline || files_seen >= MAX_FILES {
                truncated = true;
                break;
            }
            if !entry.file_type().is_file() {
                continue;
            }
            let p = entry.path();
            let name = entry.file_name().to_string_lossy();
            if ctx.guest && name.starts_with('.') {
                continue;
            }
            if is_blocked(p) {
                continue;
            }
            files_seen += 1;
            let rel = p.strip_prefix(&root).unwrap_or(p);
            if pat_glob.is_match(name.as_ref()) || pat_glob.is_match(rel) {
                if results.len() >= limit {
                    truncated = true;
                    break;
                }
                results.push(rel.to_string_lossy().into_owned());
            }
        }
        if results.is_empty() {
            return Ok(format!("No files found for '{pattern}' under {}.", root.display()));
        }
        let mut out = format!("{}:\n{}", root.display(), results.join("\n"));
        if truncated {
            out.push_str(&format!(
                "\n[stopped at {limit} files, or the search limit; narrow the path, glob or pattern for more]"
            ));
        }
        return Ok(out);
    }

    // content mode
    let re = Regex::new(pattern).map_err(|e| ToolError(format!("bad regex: {e}")))?;
    let mut out_lines = Vec::new();
    let mut hits = 0usize;
    let mut files_seen = 0usize;
    let mut truncated = false;
    let mut seen_files = HashSet::new();

    let single_file = root.is_file();
    let files_iter: Box<dyn Iterator<Item = PathBuf>> = if single_file {
        Box::new(std::iter::once(root.clone()))
    } else {
        let walker = WalkDir::new(&root)
            .follow_links(false)
            .into_iter()
            .filter_entry(move |e| {
                if e.depth() == 0 {
                    return true;
                }
                let name = e.file_name().to_string_lossy();
                if e.file_type().is_dir() {
                    if SKIP_DIRS.contains(&name.as_ref()) || name.starts_with('.') {
                        return false;
                    }
                    if is_blocked(e.path()) {
                        return false;
                    }
                }
                true
            });
        Box::new(
            walker
                .filter_map(Result::ok)
                .filter(|e| e.file_type().is_file())
                .map(|e| e.into_path()),
        )
    };

    'outer: for p in files_iter {
        if Instant::now() >= deadline || files_seen >= MAX_FILES {
            truncated = true;
            break;
        }
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if ctx.guest && name.starts_with('.') {
            continue;
        }
        if blocked.iter().any(|b| path_inside(&p, b)) {
            continue;
        }
        let rel = if single_file {
            name.clone()
        } else {
            p.strip_prefix(&root)
                .unwrap_or(&p)
                .to_string_lossy()
                .into_owned()
        };
        if let Some(ref gm) = glob_matcher {
            if !gm.is_match(&name) && !gm.is_match(&rel) {
                continue;
            }
        }
        let Ok(meta) = fs::metadata(&p) else {
            continue;
        };
        if meta.len() > MAX_FILE_BYTES {
            continue;
        }
        files_seen += 1;
        let Ok(mut f) = File::open(&p) else {
            continue;
        };
        let mut probe = [0u8; 8192];
        let Ok(n_read) = f.read(&mut probe) else {
            continue;
        };
        if probe[..n_read].contains(&0) {
            continue;
        }
        let mut raw = Vec::with_capacity(meta.len() as usize);
        raw.extend_from_slice(&probe[..n_read]);
        if f.read_to_end(&mut raw).is_err() {
            continue;
        }
        let text = String::from_utf8_lossy(&raw);
        let lines: Vec<&str> = text.lines().collect();
        let mut printed = HashSet::new();
        for (idx, line) in lines.iter().enumerate() {
            if re.is_match(line) {
                if files_only {
                    if seen_files.insert(rel.clone()) {
                        if hits >= limit {
                            truncated = true;
                            break 'outer;
                        }
                        hits += 1;
                        out_lines.push(rel.clone());
                    }
                    break;
                }
                if hits >= limit {
                    truncated = true;
                    break 'outer;
                }
                hits += 1;
                let lo = idx.saturating_sub(context);
                let hi = (idx + context).min(lines.len().saturating_sub(1));
                for j in lo..=hi {
                    if !printed.insert(j) {
                        continue;
                    }
                    let sep = if j == idx || re.is_match(lines[j]) {
                        ':'
                    } else {
                        '-'
                    };
                    out_lines.push(format!("{rel}{sep}{}{sep} {}", j + 1, clip_line(lines[j])));
                }
            }
        }
    }

    if out_lines.is_empty() {
        return Ok(format!(
            "No matching lines found for '{pattern}' under {}.",
            root.display()
        ));
    }
    let mut out = format!("{}:\n{}", root.display(), out_lines.join("\n"));
    if truncated {
        let what = if files_only { "files" } else { "matches" };
        out.push_str(&format!(
            "\n[stopped at {limit} {what}, or the search limit; narrow the path, glob or pattern for more]"
        ));
    }
    Ok(out)
}
