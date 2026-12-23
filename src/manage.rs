use std::env;
use std::fs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use walkdir::WalkDir;

use crate::codex_auth;
use crate::config::{load_settings, ConfigError, Settings, VERSION};
use crate::fs_util::atomic_write_str;
use crate::memory;
use crate::personas::{DEFAULT_PERSONA, LOCAL_PERSONA};
use crate::setup::{
    print_banner, prompt_choice, prompt_line, prompt_secret, run_wizard, write_config_updates,
};
use crate::skills;
use crate::stats::CPU_CACHE_PATH;
use crate::store::Store;
use crate::term;
use crate::tools::jobs;

macro_rules! shipped {
    ($($path:literal),* $(,)?) => {
        &[$(($path, include_str!(concat!("../skills/", $path)))),*]
    };
}

/// The skills every full install starts with, file by file. A skill's `SKILL.md` comes after
/// its other files, so one that was only half written is not taken for finished.
const STARTER_FILES: &[(&str, &str)] = shipped![
    "chelus/chelus-guide/references/commands.md",
    "chelus/chelus-guide/references/skills.md",
    "chelus/chelus-guide/SKILL.md",
    "chelus/scheduled-jobs/SKILL.md",
    "device/device-check/references/android.md",
    "device/device-check/references/small-linux.md",
    "device/device-check/SKILL.md",
    "device/free-up-space/SKILL.md",
    "device/install-software/SKILL.md",
    "device/keep-it-running/SKILL.md",
    "knowledge/long-documents/SKILL.md",
    "knowledge/notes/SKILL.md",
    "research/arxiv/SKILL.md",
    "research/grounded-citations/SKILL.md",
    "security/secret-scrub/SKILL.md",
    "software/systematic-debugging/SKILL.md",
    "software/write-a-script/SKILL.md",
    "web/blocked-page-recovery/SKILL.md",
    "web/call-an-api/references/agentmail.md",
    "web/call-an-api/references/vercel.md",
    "web/call-an-api/SKILL.md",
    "web/web-search/references/github.md",
    "web/web-search/SKILL.md",
];

/// What the marker meant while it only said "1".
const FIRST_STARTERS: [&str; 4] = [
    "research/arxiv",
    "research/grounded-citations",
    "software/systematic-debugging",
    "web/blocked-page-recovery",
];

/// The starter skills by folder, `category/name`.
fn starters() -> impl Iterator<Item = &'static str> {
    STARTER_FILES.iter().filter_map(|(path, _)| path.strip_suffix("/SKILL.md"))
}

fn short_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

fn prompt_yes_no(tty: bool, label: &str, default: bool) -> Result<bool, ConfigError> {
    let hint = if default { "Y/n" } else { "y/N" };
    loop {
        let ans = prompt_line(tty, &format!("{label} ({hint})"), None)?
            .trim()
            .to_ascii_lowercase();
        if ans.is_empty() {
            return Ok(default);
        }
        match ans.as_str() {
            "y" | "yes" | "1" | "true" => return Ok(true),
            "n" | "no" | "0" | "false" => return Ok(false),
            _ => eprintln!("  Please enter y or n."),
        }
    }
}

fn is_valid_env_key(key: &str) -> bool {
    !key.is_empty()
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !key.chars().next().is_some_and(|c| c.is_ascii_digit())
}

fn is_sensitive_key(key: &str) -> bool {
    let low = key.to_ascii_lowercase();
    ["key", "token", "secret", "pass", "auth"]
        .iter()
        .any(|needle| low.contains(needle))
}

fn shell_single_quote(val: &str) -> String {
    format!("'{}'", val.replace('\'', "'\"'\"'"))
}

// ---- ~/.config/chelus/env management ----

pub fn env_path(config_dir: &Path) -> PathBuf {
    config_dir.join("env")
}

pub fn env_list(config_dir: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(env_path(config_dir)) else {
        return Vec::new();
    };
    let mut keys = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let body = line.strip_prefix("export ").map(str::trim).unwrap_or(line);
        let Some((k, _)) = body.split_once('=') else {
            continue;
        };
        let key = k.trim();
        if is_valid_env_key(key) && !keys.iter().any(|existing| existing == key) {
            keys.push(key.to_string());
        }
    }
    keys
}

pub fn env_set(config_dir: &Path, key: &str, value: &str) -> Result<PathBuf, ConfigError> {
    let key = key.trim();
    if !is_valid_env_key(key) {
        return Err(ConfigError(format!(
            "invalid environment variable name '{key}' (use letters, digits, underscores)"
        )));
    }
    if value.contains('\n') || value.contains('\r') {
        return Err(ConfigError(
            "environment variable value cannot contain newlines".to_string(),
        ));
    }
    let path = env_path(config_dir);
    let existing = fs::read_to_string(&path).unwrap_or_default();
    let new_line = format!("export {key}={}", shell_single_quote(value));
    let mut out = Vec::new();
    let mut replaced = false;
    for line in existing.lines() {
        let trimmed = line.trim();
        let body = trimmed
            .strip_prefix("export ")
            .map(str::trim)
            .unwrap_or(trimmed);
        if let Some((k, _)) = body.split_once('=') {
            if k.trim() == key {
                if !replaced {
                    out.push(new_line.clone());
                    replaced = true;
                }
                continue;
            }
        }
        out.push(line.to_string());
    }
    if !replaced {
        out.push(new_line);
    }
    let mut rendered = out.join("\n");
    rendered.push('\n');
    atomic_write_str(&path, &rendered, 0o600, false)
        .map_err(|e| ConfigError(format!("failed to write {}: {e}", path.display())))?;
    Ok(path)
}

pub fn env_unset(config_dir: &Path, key: &str) -> Result<bool, ConfigError> {
    let key = key.trim();
    let path = env_path(config_dir);
    let existing = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => {
            return Err(ConfigError(format!(
                "could not read {}: {e}",
                path.display()
            )))
        }
    };
    let mut out = Vec::new();
    let mut removed = false;
    for line in existing.lines() {
        let trimmed = line.trim();
        let body = trimmed
            .strip_prefix("export ")
            .map(str::trim)
            .unwrap_or(trimmed);
        if let Some((k, _)) = body.split_once('=') {
            if k.trim() == key {
                removed = true;
                continue;
            }
        }
        out.push(line.to_string());
    }
    if removed {
        let rendered = if out.is_empty() {
            String::new()
        } else {
            format!("{}\n", out.join("\n"))
        };
        atomic_write_str(&path, &rendered, 0o600, false)
            .map_err(|e| ConfigError(format!("failed to write {}: {e}", path.display())))?;
    }
    Ok(removed)
}

// ---- config.toml CLI management ----

enum KeyKind {
    Str,
    Bool,
    Int,
    Float,
}

fn config_key_kind(key: &str) -> Option<KeyKind> {
    match key {
        "profile" | "provider" | "base_url" | "model" | "api_key_env" | "api_key_file"
        | "reasoning_effort" | "skill_approval" | "notes_dir" | "workdir" => Some(KeyKind::Str),
        "thinking" | "compaction" | "web" | "curator" | "memory" | "session_search" | "notes" => {
            Some(KeyKind::Bool)
        }
        "max_tokens"
        | "api_max_retries"
        | "max_tokens_limit"
        | "autorecover_cycles"
        | "max_iterations"
        | "tool_output_chars"
        | "web_chars"
        | "history_chars"
        | "review_interval"
        | "memory_char_limit"
        | "user_char_limit"
        | "memory_review_interval" => Some(KeyKind::Int),
        "temperature" | "request_timeout" | "request_deadline" | "shell_timeout" => {
            Some(KeyKind::Float)
        }
        _ => None,
    }
}

const ALL_CONFIG_KEYS: &[&str] = &[
    "profile",
    "provider",
    "base_url",
    "model",
    "api_key_env",
    "api_key_file",
    "thinking",
    "reasoning_effort",
    "temperature",
    "max_tokens",
    "request_timeout",
    "request_deadline",
    "api_max_retries",
    "max_tokens_limit",
    "autorecover_cycles",
    "compaction",
    "max_iterations",
    "tool_output_chars",
    "shell_timeout",
    "web",
    "web_chars",
    "history_chars",
    "skill_approval",
    "review_interval",
    "curator",
    "memory",
    "memory_char_limit",
    "user_char_limit",
    "memory_review_interval",
    "session_search",
    "notes",
    "notes_dir",
    "workdir",
];

fn setting_value_json(s: &Settings, key: &str) -> Option<String> {
    let val = match key {
        "profile" => serde_json::to_string(&s.profile).ok()?,
        "provider" => serde_json::to_string(&s.provider).ok()?,
        "base_url" => serde_json::to_string(&s.base_url).ok()?,
        "model" => serde_json::to_string(&s.model).ok()?,
        "api_key_env" => serde_json::to_string(&s.api_key_env).ok()?,
        "api_key_file" => serde_json::to_string(&s.api_key_file).ok()?,
        "thinking" => s.thinking.to_string(),
        "reasoning_effort" => serde_json::to_string(&s.reasoning_effort).ok()?,
        "temperature" => s.temperature.to_string(),
        "max_tokens" => s.max_tokens.to_string(),
        "request_timeout" => s.request_timeout.to_string(),
        "request_deadline" => s.request_deadline.to_string(),
        "api_max_retries" => s.api_max_retries.to_string(),
        "max_tokens_limit" => s.max_tokens_limit.to_string(),
        "autorecover_cycles" => s.autorecover_cycles.to_string(),
        "compaction" => s.compaction.to_string(),
        "max_iterations" => s.max_iterations.to_string(),
        "tool_output_chars" => s.tool_output_chars.to_string(),
        "shell_timeout" => s.shell_timeout.to_string(),
        "web" => s.web.to_string(),
        "web_chars" => s.web_chars.to_string(),
        "history_chars" => s.history_chars.to_string(),
        "skill_approval" => serde_json::to_string(&s.skill_approval).ok()?,
        "review_interval" => s.review_interval.to_string(),
        "curator" => s.curator.to_string(),
        "memory" => s.memory.to_string(),
        "memory_char_limit" => s.memory_char_limit.to_string(),
        "user_char_limit" => s.user_char_limit.to_string(),
        "memory_review_interval" => s.memory_review_interval.to_string(),
        "session_search" => s.session_search.to_string(),
        "notes" => s.notes.to_string(),
        "notes_dir" => serde_json::to_string(&s.notes_dir).ok()?,
        "workdir" => serde_json::to_string(&s.workdir).ok()?,
        _ => return None,
    };
    Some(val)
}

fn parse_toml_value(key: &str, raw: &str) -> Result<toml::Value, ConfigError> {
    let kind = config_key_kind(key).ok_or_else(|| {
        ConfigError(format!(
            "unknown setting '{key}' (run 'chelus config list' to see all settings)"
        ))
    })?;
    match kind {
        KeyKind::Str => Ok(toml::Value::String(raw.to_string())),
        KeyKind::Bool => match raw.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Ok(toml::Value::Boolean(true)),
            "false" | "0" | "no" | "off" => Ok(toml::Value::Boolean(false)),
            _ => Err(ConfigError(format!(
                "{key} must be true/false (or on/off, yes/no)"
            ))),
        },
        KeyKind::Int => raw
            .trim()
            .parse::<i64>()
            .map(toml::Value::Integer)
            .map_err(|_| ConfigError(format!("{key} must be an integer"))),
        KeyKind::Float => {
            let v: f64 = raw
                .trim()
                .parse()
                .map_err(|_| ConfigError(format!("{key} must be a number")))?;
            if !v.is_finite() {
                return Err(ConfigError(format!("{key} must be a finite number")));
            }
            Ok(toml::Value::Float(v))
        }
    }
}

pub fn config_list(s: &Settings) -> String {
    let path = s.config_dir.join("config.toml");
    let explicit: std::collections::HashSet<String> = fs::read_to_string(&path)
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
        .map(|tbl| tbl.keys().cloned().collect())
        .unwrap_or_default();
    let mut lines = vec![format!(
        "# {} ({})",
        path.display(),
        if path.exists() {
            "exists"
        } else {
            "using defaults"
        }
    )];
    for &key in ALL_CONFIG_KEYS {
        if let Some(val) = setting_value_json(s, key) {
            let marker = if explicit.contains(key) {
                ""
            } else {
                "  # default"
            };
            lines.push(format!("{key} = {val}{marker}"));
        }
    }
    lines.join("\n")
}

pub fn config_get(s: &Settings, key: &str) -> Result<String, ConfigError> {
    setting_value_json(s, key).ok_or_else(|| {
        ConfigError(format!(
            "unknown setting '{key}' (run 'chelus config list' to see all settings)"
        ))
    })
}

fn apply_validated_config_update(
    s: &Settings,
    updates: &[(&str, toml::Value)],
    remove: &[&str],
) -> Result<Settings, ConfigError> {
    let cfg_path = s.config_dir.join("config.toml");
    let before = fs::read_to_string(&cfg_path).ok();
    write_config_updates(s, updates, remove)?;
    let prev_env = env::var_os("CHELUS_CONFIG_DIR");
    env::set_var("CHELUS_CONFIG_DIR", &s.config_dir);
    let loaded = load_settings();
    match prev_env {
        Some(v) => env::set_var("CHELUS_CONFIG_DIR", v),
        None => env::remove_var("CHELUS_CONFIG_DIR"),
    }
    match loaded {
        Ok(updated) => Ok(updated),
        Err(e) => {
            match before {
                Some(old) => {
                    let _ = atomic_write_str(&cfg_path, &old, 0o600, false);
                }
                None => {
                    let _ = fs::remove_file(&cfg_path);
                }
            }
            Err(e)
        }
    }
}

pub fn config_set(s: &Settings, key: &str, raw_value: &str) -> Result<Settings, ConfigError> {
    let parsed = parse_toml_value(key, raw_value)?;
    apply_validated_config_update(s, &[(key, parsed)], &[])
}

pub fn config_unset(s: &Settings, key: &str) -> Result<Settings, ConfigError> {
    if config_key_kind(key).is_none() {
        return Err(ConfigError(format!(
            "unknown setting '{key}' (run 'chelus config list' to see all settings)"
        )));
    }
    apply_validated_config_update(s, &[], &[key])
}

// ---- Telegram setup & guest management ----

pub fn telegram_is_configured(config_dir: &Path) -> (bool, bool) {
    let token_ok = fs::read_to_string(config_dir.join("telegram.token"))
        .map(|t| {
            let s = t.trim();
            !s.is_empty() && s.contains(':')
        })
        .unwrap_or(false);
    let id_ok = fs::read_to_string(config_dir.join("telegram_user_id"))
        .map(|t| {
            let s = t.trim();
            !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
        })
        .unwrap_or(false);
    (token_ok, id_ok)
}

pub fn telegram_guests_list(config_dir: &Path) -> Vec<i64> {
    let Ok(text) = fs::read_to_string(config_dir.join("telegram_guests")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in text.lines() {
        let entry = line.split('#').next().unwrap_or("").trim();
        if let Ok(id) = entry.parse::<i64>() {
            if !out.contains(&id) {
                out.push(id);
            }
        }
    }
    out.sort_unstable();
    out
}

fn write_telegram_guests(config_dir: &Path, guests: &[i64]) -> Result<(), ConfigError> {
    let mut sorted = guests.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut body = String::new();
    for g in sorted {
        body.push_str(&format!("{g}\n"));
    }
    let path = config_dir.join("telegram_guests");
    atomic_write_str(&path, &body, 0o600, false)
        .map_err(|e| ConfigError(format!("failed to write {}: {e}", path.display())))
}

pub fn telegram_guests_add(config_dir: &Path, raw: &str) -> Result<Vec<i64>, ConfigError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ConfigError(format!(
            "Telegram user ID must be numeric, got '{raw}'"
        )));
    }
    let id: i64 = trimmed
        .parse()
        .map_err(|_| ConfigError(format!("invalid Telegram user ID '{raw}'")))?;
    let mut guests = telegram_guests_list(config_dir);
    if !guests.contains(&id) {
        guests.push(id);
    }
    guests.sort_unstable();
    write_telegram_guests(config_dir, &guests)?;
    Ok(guests)
}

pub fn telegram_guests_remove(
    config_dir: &Path,
    raw: &str,
) -> Result<(bool, Vec<i64>), ConfigError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ConfigError(format!(
            "Telegram user ID must be numeric, got '{raw}'"
        )));
    }
    let id: i64 = trimmed
        .parse()
        .map_err(|_| ConfigError(format!("invalid Telegram user ID '{raw}'")))?;
    let mut guests = telegram_guests_list(config_dir);
    let before = guests.len();
    guests.retain(|&g| g != id);
    let removed = guests.len() < before;
    if removed {
        write_telegram_guests(config_dir, &guests)?;
    }
    Ok((removed, guests))
}

pub fn setup_telegram(s: &Settings) -> Result<(), ConfigError> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err(ConfigError(
            "Telegram setup requires an interactive terminal.".to_string(),
        ));
    }
    let tty = term::stdout_is_tty();
    let (has_token, has_id) = telegram_is_configured(&s.config_dir);
    let existing_id = if has_id {
        fs::read_to_string(s.config_dir.join("telegram_user_id"))
            .ok()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
    } else {
        None
    };

    print_banner(
        tty,
        "Telegram Bot Setup",
        Some("Bot token from @BotFather + your numeric ID from @userinfobot."),
    );

    if has_token {
        println!("  Bot token: already saved (press Enter to keep it, or paste a new one).");
    } else {
        println!("  1) Create a bot with @BotFather on Telegram and copy its token.");
    }
    let new_token = loop {
        let tok = prompt_secret(tty, "Telegram bot token")?;
        if tok.is_empty() && has_token {
            break None;
        }
        if !tok.is_empty() && tok.contains(':') && !tok.chars().any(char::is_whitespace) {
            break Some(tok);
        }
        eprintln!("  That doesn't look like a BotFather token (expected digits:secret).");
    };

    if existing_id.is_none() {
        println!("  2) Find your numeric Telegram user ID (for example via @userinfobot).");
    }
    let owner_id = loop {
        let uid = prompt_line(tty, "Your numeric Telegram user ID", existing_id.as_deref())?;
        if !uid.is_empty() && uid.bytes().all(|b| b.is_ascii_digit()) {
            break uid;
        }
        eprintln!("  User ID must contain digits only.");
    };

    if let Some(tok) = new_token {
        atomic_write_str(
            &s.config_dir.join("telegram.token"),
            &format!("{tok}\n"),
            0o600,
            false,
        )
        .map_err(|e| ConfigError(format!("failed to save telegram.token: {e}")))?;
    }
    atomic_write_str(
        &s.config_dir.join("telegram_user_id"),
        &format!("{owner_id}\n"),
        0o600,
        false,
    )
    .map_err(|e| ConfigError(format!("failed to save telegram_user_id: {e}")))?;

    let guests = telegram_guests_list(&s.config_dir);
    if !guests.is_empty() {
        let joined = guests
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        println!("  Current guest IDs: {joined}");
    }
    if prompt_yes_no(tty, "Configure guest user IDs?", false)? {
        let def = guests
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let raw = prompt_line(
            tty,
            "Comma-separated guest IDs (or 'clear' to remove all)",
            if def.is_empty() { None } else { Some(&def) },
        )?;
        if raw.eq_ignore_ascii_case("clear") {
            write_telegram_guests(&s.config_dir, &[])?;
        } else if !raw.trim().is_empty() {
            let mut parsed = Vec::new();
            for part in raw.split(|c: char| c == ',' || c.is_whitespace()) {
                if part.is_empty() || part == owner_id {
                    continue;
                }
                if let Ok(id) = part.parse::<i64>() {
                    parsed.push(id);
                } else {
                    eprintln!("  Skipping non-numeric guest ID '{part}'.");
                }
            }
            write_telegram_guests(&s.config_dir, &parsed)?;
        }
    }

    let check = if term::color_on(tty) { "✓" } else { "OK" };
    println!(
        "\n{} Telegram configured (owner ID: {owner_id}).",
        term::paint(tty, check, &["bold", "green"])
    );
    println!(
        "  Start the bot anytime with: {}\n",
        term::paint(tty, "chelus telegram", &["cyan"])
    );
    Ok(())
}

// ---- Web / Brave Search setup ----

pub fn setup_web(s: &Settings) -> Result<(), ConfigError> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err(ConfigError(
            "Web setup requires an interactive terminal.".to_string(),
        ));
    }
    let tty = term::stdout_is_tty();
    let brave_path = s.config_dir.join("brave.key");
    let has_brave = fs::read_to_string(&brave_path)
        .map(|t| !t.trim().is_empty())
        .unwrap_or(false);

    print_banner(
        tty,
        "Web Search & Fetch Setup",
        Some("DuckDuckGo works free (may rate-limit); Brave API key is optional."),
    );

    let enabled = prompt_yes_no(tty, "Enable web_fetch and web_search tools?", s.web)?;
    apply_validated_config_update(s, &[("web", toml::Value::Boolean(enabled))], &[])?;
    if enabled {
        println!(
            "  Brave Search key: {}",
            if has_brave {
                "configured"
            } else {
                "not set (using DuckDuckGo fallback)"
            }
        );
        println!("  1) Set / update Brave Search API key");
        println!("  2) Use DuckDuckGo only (clear Brave key)");
        println!("  3) Keep current search backend");
        let c = prompt_choice(tty, "Choose option", 3, if has_brave { 3 } else { 1 })?;
        if c == 1 {
            let key = prompt_secret(tty, "Brave Search API key")?;
            if !key.is_empty() {
                atomic_write_str(&brave_path, &format!("{key}\n"), 0o600, false)
                    .map_err(|e| ConfigError(format!("failed to save brave.key: {e}")))?;
                println!("  Saved Brave Search API key (0600).");
            } else {
                println!("  Empty key; left unchanged.");
            }
        } else if c == 2 {
            let _ = fs::remove_file(&brave_path);
            println!("  Cleared Brave Search key (using DuckDuckGo).");
        }
    }
    let check = if term::color_on(tty) { "✓" } else { "OK" };
    println!(
        "\n{} Web settings updated.\n",
        term::paint(tty, check, &["bold", "green"])
    );
    Ok(())
}

// ---- Features & paths setup ----

pub fn setup_features(s: &Settings) -> Result<(), ConfigError> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err(ConfigError(
            "Features setup requires an interactive terminal.".to_string(),
        ));
    }
    let tty = term::stdout_is_tty();
    print_banner(
        tty,
        "Features & Folders Setup",
        Some("Toggle built-in capabilities and paths."),
    );

    let workdir = prompt_line(tty, "Working directory (for file & shell tools)", Some(&s.workdir))?;
    let notes_on = prompt_yes_no(tty, "Enable Markdown notes vault?", s.notes)?;
    let notes_dir = if notes_on {
        prompt_line(
            tty,
            "Notes vault folder (blank = default ~/.local/share/chelus/notes)",
            if s.notes_dir.is_empty() {
                None
            } else {
                Some(&s.notes_dir)
            },
        )?
    } else {
        s.notes_dir.clone()
    };
    let mem_on = prompt_yes_no(tty, "Enable persistent memory (MEMORY.md / USER.md)?", s.memory)?;
    let sess_on = prompt_yes_no(tty, "Enable past-conversation search (FTS5)?", s.session_search)?;
    let web_on = prompt_yes_no(tty, "Enable web_fetch & web_search?", s.web)?;
    let ask_skills = prompt_yes_no(
        tty,
        "Require approval before Chelus creates/edits skills?",
        s.skill_approval == "ask",
    )?;
    let compaction_on = prompt_yes_no(tty, "Enable automatic history compaction?", s.compaction)?;
    let curator_on = prompt_yes_no(tty, "Enable weekly skill/notes curator (Telegram)?", s.curator)?;

    apply_validated_config_update(
        s,
        &[
            ("workdir", toml::Value::String(workdir)),
            ("notes", toml::Value::Boolean(notes_on)),
            ("notes_dir", toml::Value::String(notes_dir)),
            ("memory", toml::Value::Boolean(mem_on)),
            ("session_search", toml::Value::Boolean(sess_on)),
            ("web", toml::Value::Boolean(web_on)),
            (
                "skill_approval",
                toml::Value::String(if ask_skills { "ask" } else { "off" }.to_string()),
            ),
            ("compaction", toml::Value::Boolean(compaction_on)),
            ("curator", toml::Value::Boolean(curator_on)),
        ],
        &[],
    )?;
    let check = if term::color_on(tty) { "✓" } else { "OK" };
    println!(
        "\n{} Feature settings saved.\n",
        term::paint(tty, check, &["bold", "green"])
    );
    Ok(())
}

// ---- Integration env interactive setup ----

pub fn setup_env(s: &Settings) -> Result<(), ConfigError> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err(ConfigError(
            "Environment setup requires an interactive terminal.".to_string(),
        ));
    }
    let tty = term::stdout_is_tty();
    print_banner(
        tty,
        "Integration Environment Variables",
        Some(&format!(
            "Stored in {} (0600) for external CLIs/APIs.",
            env_path(&s.config_dir).display()
        )),
    );
    loop {
        let keys = env_list(&s.config_dir);
        println!(
            "  Configured keys: {}",
            if keys.is_empty() {
                "(none)".to_string()
            } else {
                keys.join(", ")
            }
        );
        println!("  1) Add or update a variable");
        println!("  2) Remove a variable");
        println!("  3) Done");
        let c = prompt_choice(tty, "Choose option", 3, if keys.is_empty() { 1 } else { 3 })?;
        if c == 3 {
            return Ok(());
        }
        if c == 1 {
            let k = prompt_line(tty, "Variable name (e.g. AGENTMAIL_API_KEY)", None)?;
            if k.is_empty() {
                continue;
            }
            let v = if is_sensitive_key(&k) {
                prompt_secret(tty, &format!("Value for {k} (hidden)"))?
            } else {
                prompt_line(tty, &format!("Value for {k}"), None)?
            };
            env_set(&s.config_dir, &k, &v)?;
            env::set_var(&k, &v);
            println!("  Saved {k}.");
        } else if c == 2 {
            let k = prompt_line(tty, "Variable name to remove", None)?;
            if !k.is_empty() && env_unset(&s.config_dir, &k)? {
                println!("  Removed {k}.");
            } else {
                println!("  '{k}' not found.");
            }
        }
    }
}

// ---- Starter skills installer ----

const STARTER_SKILLS_MARKER: &str = ".starters_seeded";

/// The list of starter skills this install was given, one a line. It lives outside `skills/`, so
/// a starter the owner deleted, or the whole folder, never comes back by itself.
pub fn starter_skills_marker(s: &Settings) -> PathBuf {
    s.data_dir.join(STARTER_SKILLS_MARKER)
}

fn starters_given(s: &Settings) -> Vec<String> {
    let text = fs::read_to_string(starter_skills_marker(s)).unwrap_or_default();
    let mut given: Vec<String> = text.lines().map(str::trim).filter(|l| l.contains('/')).map(str::to_string).collect();
    if given.is_empty() && !text.trim().is_empty() {
        given = FIRST_STARTERS.map(str::to_string).to_vec();
    }
    given
}

fn write_starters(s: &Settings, wanted: &[&str]) -> Result<(Vec<String>, Vec<String>), ConfigError> {
    let root = skills::root(s);
    let failed = |what: &Path, e: &dyn std::fmt::Display| ConfigError(format!("could not write {}: {e}", what.display()));
    fs::create_dir_all(&root).map_err(|e| failed(&root, &e))?;
    // A skill of the same name counts wherever it is: two would leave the model guessing.
    let have: Vec<String> = skills::discover(&root).into_iter().map(|k| k.name).collect();
    let (mut installed, mut skipped) = (Vec::new(), Vec::new());
    for rel in wanted {
        if root.join(rel).join("SKILL.md").exists() || have.iter().any(|h| h == short_name(rel)) {
            skipped.push(rel.to_string());
            continue;
        }
        for (path, body) in STARTER_FILES.iter().filter(|(p, _)| p.strip_prefix(rel).is_some_and(|r| r.starts_with('/'))) {
            let file = root.join(path);
            if let Some(dir) = file.parent() {
                fs::create_dir_all(dir).map_err(|e| failed(dir, &e))?;
            }
            atomic_write_str(&file, body, 0o644, false).map_err(|e| failed(&file, &e))?;
        }
        installed.push(rel.to_string());
    }
    let mut given = starters_given(s);
    given.extend(wanted.iter().filter(|w| !given.iter().any(|g| g == *w)).map(|w| w.to_string()).collect::<Vec<_>>());
    let marker = starter_skills_marker(s);
    atomic_write_str(&marker, &(given.join("\n") + "\n"), 0o644, false).map_err(|e| failed(&marker, &e))?;
    Ok((installed, skipped))
}

/// Installs every starter that isn't there, also ones the owner deleted: they asked for it.
pub fn install_starter_skills(s: &Settings) -> Result<(Vec<String>, Vec<String>), ConfigError> {
    write_starters(s, &starters().collect::<Vec<_>>())
}

/// Installs the starters this install was never given: all of them at first, and after an update
/// the new ones. Never overwrites a file. The local profile has no skills, so it gets none.
pub fn seed_starter_skills(s: &Settings) -> Result<Vec<String>, ConfigError> {
    if s.is_local() {
        return Ok(Vec::new());
    }
    let given = starters_given(s);
    let new: Vec<&str> = starters().filter(|n| !given.iter().any(|g| g == n)).collect();
    if new.is_empty() {
        return Ok(Vec::new());
    }
    Ok(write_starters(s, &new)?.0)
}

/// Best-effort one-time seeding for setup/runtime entry points.
/// Prints a brief line when `announce` is true and skills were installed;
/// warns plainly once on stderr if seeding fails without aborting the caller.
pub fn seed_starter_skills_once(s: &Settings, announce: bool) {
    match seed_starter_skills(s) {
        Ok(installed) if announce && !installed.is_empty() => {
            let noun = if installed.len() == 1 {
                "skill"
            } else {
                "skills"
            };
            println!(
                "Installed {} starter {noun}: {}\n",
                installed.len(),
                installed.join(", ")
            );
        }
        Ok(_) => {}
        Err(e) => {
            eprintln!("[skills] could not install starter skills: {e}");
        }
    }
}

// ---- Persona CLI ----

pub fn persona_path_for(s: &Settings) -> PathBuf {
    if s.is_local() {
        s.persona_local_path()
    } else {
        s.persona_path()
    }
}

pub fn persona_show(s: &Settings) -> String {
    let path = persona_path_for(s);
    if let Ok(text) = fs::read_to_string(&path) {
        return format!("# Custom persona ({})\n\n{text}", path.display());
    }
    let builtin = if s.is_local() {
        LOCAL_PERSONA
    } else {
        DEFAULT_PERSONA
    };
    format!(
        "# Built-in default persona (override at {})\n\n{builtin}",
        path.display()
    )
}

pub fn persona_reset(s: &Settings) -> Result<String, ConfigError> {
    let path = persona_path_for(s);
    if path.exists() {
        fs::remove_file(&path)
            .map_err(|e| ConfigError(format!("could not remove {}: {e}", path.display())))?;
        Ok(format!(
            "Removed custom persona {}; restored built-in default.",
            path.display()
        ))
    } else {
        Ok(format!(
            "Already using built-in default persona (no custom file at {}).",
            path.display()
        ))
    }
}

// ---- Background shell jobs CLI ----

pub fn jobs_cli(s: &Settings, action: &str, job_id: Option<&str>) -> Result<String, ConfigError> {
    match action {
        "list" => Ok(jobs::list(s)),
        "log" => {
            let id = job_id.ok_or_else(|| ConfigError("usage: chelus jobs log JOB_ID".into()))?;
            jobs::log(s, id).map_err(|e| ConfigError(e.0))
        }
        "kill" => {
            let id = job_id.ok_or_else(|| ConfigError("usage: chelus jobs kill JOB_ID".into()))?;
            jobs::kill(s, id).map_err(|e| ConfigError(e.0))
        }
        other => Err(ConfigError(format!("unknown jobs action '{other}'"))),
    }
}

// ---- Status / Doctor dashboard ----

pub(crate) fn which_exists(bin: &str) -> bool {
    let Some(path_var) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&path_var).any(|d| d.join(bin).is_file())
}

fn auth_status_line(s: &Settings) -> String {
    if s.is_codex() {
        if env::var("CHELUS_CODEX_ACCESS_TOKEN")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
        {
            return "ChatGPT/Codex (via CHELUS_CODEX_ACCESS_TOKEN env)".to_string();
        }
        return match codex_auth::load_tokens(s) {
            Ok(Some(tok)) => format!("ChatGPT/Codex (signed in; {})", codex_auth::token_summary(&tok)),
            Ok(None) => "ChatGPT/Codex (NOT SIGNED IN — run 'chelus setup' or 'chelus login')".to_string(),
            Err(_) => format!(
                "ChatGPT/Codex (INVALID auth file: {})",
                codex_auth::auth_path(s).display()
            ),
        };
    }
    if !s.api_key_env.is_empty()
        && env::var(&s.api_key_env)
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
    {
        return format!("API key from ${}", s.api_key_env);
    }
    let key_path = s.config_dir.join(&s.api_key_file);
    if fs::read_to_string(&key_path)
        .map(|t| !t.trim().is_empty())
        .unwrap_or(false)
    {
        return format!("API key from {}", s.api_key_file);
    }
    if s.is_local() {
        return "keyless local server".to_string();
    }
    "MISSING API key (run 'chelus setup')".to_string()
}

pub fn render_status(s: &Settings) -> String {
    let mut lines = vec![
        format!("Chelus {VERSION} (Rust) — Status"),
        String::new(),
        "Model & Auth:".to_string(),
        format!("  profile:    {}", s.profile),
        format!("  provider:   {} ({})", crate::providers::label(s), s.base_url),
        format!("  model:      {}", s.model),
        format!(
            "  reasoning:  {}",
            if s.thinking {
                s.reasoning_effort.as_str()
            } else {
                "off"
            }
        ),
        format!("  auth:       {}", auth_status_line(s)),
        String::new(),
        "Channels:".to_string(),
    ];

    let (tok_ok, id_ok) = telegram_is_configured(&s.config_dir);
    if tok_ok && id_ok {
        let owner = fs::read_to_string(s.config_dir.join("telegram_user_id"))
            .unwrap_or_default()
            .trim()
            .to_string();
        let guests = telegram_guests_list(&s.config_dir);
        lines.push(format!(
            "  telegram:   configured (owner {owner}, {} guest(s))",
            guests.len()
        ));
    } else {
        let mut missing = Vec::new();
        if !tok_ok {
            missing.push("bot token");
        }
        if !id_ok {
            missing.push("owner user ID");
        }
        lines.push(format!(
            "  telegram:   not configured (missing {} — run 'chelus setup telegram')",
            missing.join(", ")
        ));
    }

    lines.push(String::new());
    lines.push("Capabilities:".to_string());

    let has_brave = fs::read_to_string(s.config_dir.join("brave.key"))
        .map(|t| !t.trim().is_empty())
        .unwrap_or(false);
    if s.web && !s.is_local() {
        let backend = if has_brave {
            "Brave Search API (brave.key)"
        } else {
            "DuckDuckGo (free; add brave.key via 'chelus setup web')"
        };
        lines.push(format!("  web:        on — web_fetch + web_search via {backend}"));
    } else {
        lines.push(format!(
            "  web:        off ({})",
            if s.is_local() { "local profile" } else { "config" }
        ));
    }

    if s.memory && !s.is_local() {
        let mdir = memory::root(s);
        let m_len = fs::read_to_string(mdir.join("MEMORY.md"))
            .map(|t| t.chars().count())
            .unwrap_or(0);
        let u_len = fs::read_to_string(mdir.join("USER.md"))
            .map(|t| t.chars().count())
            .unwrap_or(0);
        lines.push(format!(
            "  memory:     on (MEMORY {m_len}/{} chars, USER {u_len}/{} chars)",
            s.memory_char_limit, s.user_char_limit
        ));
    } else {
        lines.push("  memory:     off".to_string());
    }

    lines.push(format!(
        "  search:     {}",
        if s.session_search && !s.is_local() {
            "on (bundled SQLite FTS5)"
        } else {
            "off"
        }
    ));

    if s.notes && !s.is_local() {
        let nroot = s.notes_root();
        let count = if nroot.is_dir() {
            WalkDir::new(&nroot)
                .into_iter()
                .filter_map(Result::ok)
                .filter(|e| {
                    e.file_type().is_file()
                        && e.path().extension().and_then(|x| x.to_str()) == Some("md")
                        && !e.path().components().any(|c| c.as_os_str() == ".trash")
                })
                .count()
        } else {
            0
        };
        lines.push(format!("  notes:      on ({count} note(s) in {})", nroot.display()));
    } else {
        lines.push("  notes:      off".to_string());
    }

    let installed_skills = if s.is_local() {
        Vec::new()
    } else {
        skills::discover(&skills::root(s))
    };
    let installed_names: std::collections::HashSet<&str> =
        installed_skills.iter().map(|k| k.name.as_str()).collect();
    let missing_starters = starters().filter(|rel| !installed_names.contains(short_name(rel))).count();
    let starter_hint = if missing_starters > 0 {
        format!("; {missing_starters} starter(s) available via 'chelus skills install-starters'")
    } else {
        String::new()
    };

    let (pending_count, cron_active, cron_total) = match Store::open(&s.db_path()) {
        Ok(st) => {
            let p = st.pending().len();
            let cj = st.cron_jobs();
            let act = cj.iter().filter(|j| j.state == "active").count();
            (p, act, cj.len())
        }
        Err(_) => (0, 0, 0),
    };
    lines.push(format!(
        "  skills:     {} installed, approval={}, {pending_count} pending{starter_hint}",
        installed_skills.len(),
        s.skill_approval
    ));
    lines.push(format!(
        "  cron:       {cron_active} active / {cron_total} total (runs while 'chelus telegram' is up)"
    ));
    let running_bg = jobs::all_jobs(s)
        .into_iter()
        .filter(|j| j.state == "running")
        .count();
    lines.push(format!("  shell_jobs: {running_bg} running"));
    lines.push(format!(
        "  compaction: {} (history_chars={})",
        if s.compaction { "on" } else { "off" },
        s.history_chars
    ));
    let bat = which_exists("termux-battery-status");
    let telem = Path::new(CPU_CACHE_PATH).is_file();
    lines.push(format!(
        "  telemetry:  termux-api={}, adb-cache={}",
        if bat { "yes" } else { "no" },
        if telem { "yes" } else { "no" }
    ));

    let env_keys = env_list(&s.config_dir);
    let env_detail = if env_keys.is_empty() {
        " (none — add with 'chelus env set KEY')".to_string()
    } else {
        format!(" ({})", env_keys.join(", "))
    };
    lines.push(format!("  env file:   {} key(s){env_detail}", env_keys.len()));

    let p_path = persona_path_for(s);
    lines.push(format!(
        "  persona:    {}",
        if p_path.is_file() {
            format!("custom ({})", p_path.display())
        } else {
            "built-in default".to_string()
        }
    ));

    lines.push(String::new());
    lines.push("Paths:".to_string());
    lines.push(format!("  workdir:    {}", s.workdir));
    lines.push(format!("  config_dir: {}", s.config_dir.display()));
    lines.push(format!("  data_dir:   {}", s.data_dir.display()));
    lines.push(format!("  cache_dir:  {}", s.cache_dir.display()));
    lines.join("\n")
}

// ---- Main Setup Hub ----

pub fn run_setup_hub(s: &Settings, section: Option<&str>) -> Result<(), ConfigError> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err(ConfigError(
            "Interactive setup requires a terminal (TTY). Use 'chelus config set ...' or 'chelus env set ...' non-interactively."
                .to_string(),
        ));
    }
    let sec = section.unwrap_or("").trim().to_ascii_lowercase();
    match sec.as_str() {
        "provider" | "model" | "auth" | "api" => {
            run_wizard(s)?;
            return Ok(());
        }
        "telegram" => return setup_telegram(s),
        "web" | "search" | "brave" => return setup_web(s),
        "features" | "paths" => return setup_features(s),
        "skills" => {
            let (installed, skipped) = install_starter_skills(s)?;
            if !installed.is_empty() {
                println!("Installed starter skills: {}", installed.join(", "));
            } else {
                println!("All starter skills are already installed.");
            }
            if !skipped.is_empty() {
                println!("Already present (kept untouched): {}", skipped.join(", "));
            }
            return Ok(());
        }
        "env" => return setup_env(s),
        _ => {}
    }

    let cfg_exists = s.config_dir.join("config.toml").exists();
    if !cfg_exists && sec != "menu" {
        run_wizard(s)?;
        println!("More setup: `chelus setup telegram`, `chelus setup web`, `chelus setup features`, or `chelus status`.");
        return Ok(());
    }

    let tty = term::stdout_is_tty();
    print_banner(
        tty,
        &format!("Chelus {VERSION} — Setup"),
        Some("Configure any built-in capability from the CLI."),
    );
    println!("  1) Provider, auth & model (ChatGPT/Codex, DeepSeek, OpenAI-compatible, Local)");
    println!("  2) Telegram bot (bot token, owner ID, guests)");
    println!("  3) Web search (Brave Search API key / DuckDuckGo)");
    println!("  4) Features & folders (workdir, notes vault, memory, approvals, compaction)");
    println!("  5) Starter skills (install built-in skills)");
    println!("  6) Integration env vars (~/.config/chelus/env)");
    println!("  7) Show current status");
    println!("  8) Exit\n");

    let c = prompt_choice(tty, "Choose section", 8, 1)?;
    match c {
        1 => {
            run_wizard(s)?;
            Ok(())
        }
        2 => setup_telegram(s),
        3 => setup_web(s),
        4 => setup_features(s),
        5 => run_setup_hub(s, Some("skills")),
        6 => setup_env(s),
        7 => {
            println!("\n{}\n", render_status(s));
            Ok(())
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn test_settings(dir: &Path) -> Settings {
        Settings {
            config_dir: dir.join("config"),
            data_dir: dir.join("data"),
            cache_dir: dir.join("cache"),
            workdir: dir.to_string_lossy().into_owned(),
            ..Settings::default()
        }
    }

    #[test]
    fn env_set_list_unset_never_leaks_values() {
        let tmp = TempDir::new().unwrap();
        let cfg = tmp.path().join("config");
        env_set(&cfg, "AGENTMAIL_API_KEY", "super-secret-val").unwrap();
        let keys = env_list(&cfg);
        assert_eq!(keys, vec!["AGENTMAIL_API_KEY".to_string()]);
        assert!(env_unset(&cfg, "AGENTMAIL_API_KEY").unwrap());
        assert!(env_list(&cfg).is_empty());
    }

    #[test]
    fn telegram_guests_add_list_remove() {
        let tmp = TempDir::new().unwrap();
        let cfg = tmp.path().join("config");
        assert_eq!(telegram_guests_add(&cfg, "222").unwrap(), vec![222]);
        assert_eq!(telegram_guests_add(&cfg, "111").unwrap(), vec![111, 222]);
        let (removed, rest) = telegram_guests_remove(&cfg, "111").unwrap();
        assert!(removed);
        assert_eq!(rest, vec![222]);
        assert!(telegram_guests_add(&cfg, "not-a-number").is_err());
    }

    #[test]
    fn install_starter_skills_preserves_custom_edits() {
        let tmp = TempDir::new().unwrap();
        let s = test_settings(tmp.path());
        let (inst, skip) = install_starter_skills(&s).unwrap();
        assert_eq!(inst.len(), starters().count());
        assert!(skip.is_empty());
        assert!(starter_skills_marker(&s).exists());
        let first_file = skills::root(&s).join(&inst[0]).join("SKILL.md");
        fs::write(&first_file, "custom edit\n").unwrap();
        let (inst2, skip2) = install_starter_skills(&s).unwrap();
        assert!(inst2.is_empty());
        assert_eq!(skip2.len(), inst.len());
        assert_eq!(fs::read_to_string(&first_file).unwrap(), "custom edit\n");

        // Manual install-starters ignores the marker to restore a deleted starter.
        fs::remove_dir_all(skills::root(&s).join(&inst[1])).unwrap();
        let (inst3, skip3) = install_starter_skills(&s).unwrap();
        assert_eq!(inst3, vec![inst[1].clone()]);
        assert_eq!(skip3.len(), inst.len() - 1);
        assert_eq!(fs::read_to_string(&first_file).unwrap(), "custom edit\n");
    }

    #[test]
    fn seed_starter_skills_installs_once_and_respects_deletes() {
        let tmp = TempDir::new().unwrap();
        let s = test_settings(tmp.path());
        let first = seed_starter_skills(&s).unwrap();
        assert_eq!(first.len(), starters().count());
        assert!(starter_skills_marker(&s).exists());
        assert_eq!(skills::discover(&skills::root(&s)).len(), starters().count());

        // Second run is a no-op.
        let second = seed_starter_skills(&s).unwrap();
        assert!(second.is_empty());

        // Deleting one starter must not resurrect it on later runs.
        let deleted_dir = skills::root(&s).join("research/arxiv");
        fs::remove_dir_all(&deleted_dir).unwrap();
        assert!(seed_starter_skills(&s).unwrap().is_empty());
        assert!(!deleted_dir.join("SKILL.md").exists());

        // Deleting the entire skills directory must not resurrect starters either.
        fs::remove_dir_all(skills::root(&s)).unwrap();
        assert!(seed_starter_skills(&s).unwrap().is_empty());
        assert!(!skills::root(&s).exists());
    }

    #[test]
    fn an_update_brings_only_the_starters_that_are_new() {
        let tmp = TempDir::new().unwrap();
        let s = test_settings(tmp.path());
        let root = skills::root(&s);
        // An older install: its marker says "1", the owner deleted one of the four starters and
        // has a skill of their own that shares its name with a newer starter.
        for rel in &FIRST_STARTERS[1..] {
            fs::create_dir_all(root.join(rel)).unwrap();
            fs::write(root.join(rel).join("SKILL.md"), "mine\n").unwrap();
        }
        let own = "---\nname: web-search\ndescription: Use when searching.\n---\nMine.\n";
        fs::create_dir_all(root.join("phone/web-search")).unwrap();
        fs::write(root.join("phone/web-search/SKILL.md"), own).unwrap();
        fs::write(starter_skills_marker(&s), "1\n").unwrap();

        let new = seed_starter_skills(&s).unwrap();
        assert_eq!(new.len(), starters().count() - FIRST_STARTERS.len() - 1);
        assert!(!root.join("research/arxiv").exists(), "deleted, so it stays deleted");
        assert_eq!(fs::read_to_string(root.join(FIRST_STARTERS[1]).join("SKILL.md")).unwrap(), "mine\n");
        assert!(!root.join("web/web-search").exists(), "one skill of that name is enough");
        assert!(root.join("device/device-check/references/android.md").exists());
        assert!(seed_starter_skills(&s).unwrap().is_empty());
        fs::remove_dir_all(root.join("knowledge/notes")).unwrap();
        assert!(seed_starter_skills(&s).unwrap().is_empty());
    }

    #[test]
    fn every_starter_is_a_sound_skill() {
        let tmp = TempDir::new().unwrap();
        let s = test_settings(tmp.path());
        install_starter_skills(&s).unwrap();
        let found = skills::discover(&skills::root(&s));
        assert_eq!(found.len(), starters().count());
        let mut names = std::collections::HashSet::new();
        for k in &found {
            assert!(names.insert(k.name.clone()), "{} twice", k.name);
            assert!(k.description.starts_with("Use when "), "{}", k.name);
            assert_eq!(k.dir.file_name().unwrap().to_str(), Some(k.name.as_str()));
            let text = fs::read_to_string(k.dir.join("SKILL.md")).unwrap();
            let (_, _, body) = skills::validate_skill_md(&text, true).unwrap_or_else(|e| panic!("{}: {e}", k.name));
            assert_eq!(skills::guard::lint(&k.description, &body), [], "{}", k.name);
            for part in ["## Procedure", "## Pitfalls", "## Verification"] {
                assert!(body.contains(part), "{} has no {part}", k.name);
            }
        }
        for (path, body) in STARTER_FILES {
            assert!(skills::guard::scan(body).is_empty(), "{path}: {:?}", skills::guard::scan(body));
            assert!(body.is_ascii(), "{path} has odd characters");
            // SKILL.md must lead to its other files, and only to files that ship.
            if let Some((skill, reference)) = path.split_once("/references/") {
                let main = STARTER_FILES.iter().find(|(p, _)| *p == format!("{skill}/SKILL.md")).unwrap();
                assert!(main.1.contains(&format!("references/{reference}")), "{path} is never mentioned");
            }
            for named in body.split("`references/").skip(1).filter_map(|r| r.split('`').next()) {
                let own = path.rsplit_once("/SKILL.md").map(|(dir, _)| format!("{dir}/references/{named}"));
                if let Some(own) = own {
                    assert!(STARTER_FILES.iter().any(|(p, _)| *p == own), "{path} names {named}, which doesn't ship");
                }
            }
        }
    }

    #[test]
    fn seed_starter_skills_preserves_custom_edits() {
        let tmp = TempDir::new().unwrap();
        let s = test_settings(tmp.path());
        let custom_dir = skills::root(&s).join("research/arxiv");
        fs::create_dir_all(&custom_dir).unwrap();
        let custom_file = custom_dir.join("SKILL.md");
        fs::write(&custom_file, "custom edit\n").unwrap();

        let installed = seed_starter_skills(&s).unwrap();
        assert_eq!(installed.len(), starters().count() - 1);
        assert!(!installed.iter().any(|k| k == "research/arxiv"));
        assert!(starter_skills_marker(&s).exists());
        assert_eq!(fs::read_to_string(&custom_file).unwrap(), "custom edit\n");

        assert!(seed_starter_skills(&s).unwrap().is_empty());
        assert_eq!(fs::read_to_string(&custom_file).unwrap(), "custom edit\n");
    }

    #[test]
    fn seed_starter_skills_skips_local_profile() {
        let tmp = TempDir::new().unwrap();
        let mut s = test_settings(tmp.path());
        s.profile = "local".to_string();
        assert!(seed_starter_skills(&s).unwrap().is_empty());
        assert!(!starter_skills_marker(&s).exists());
        assert!(!skills::root(&s).exists());

        // Switching to the full profile later seeds starters once.
        s.profile = "full".to_string();
        assert_eq!(seed_starter_skills(&s).unwrap().len(), starters().count());
        assert!(starter_skills_marker(&s).exists());
    }

    #[test]
    fn seed_starter_skills_failure_leaves_no_marker() {
        let tmp = TempDir::new().unwrap();
        let s = test_settings(tmp.path());
        // Place a regular file where data_dir should be so creating skills/ fails even as root.
        fs::write(&s.data_dir, "not a directory").unwrap();
        assert!(seed_starter_skills(&s).is_err());
        assert!(!starter_skills_marker(&s).exists());
    }

    #[test]
    fn status_renders_cleanly_without_secrets() {
        let tmp = TempDir::new().unwrap();
        let s = test_settings(tmp.path());
        fs::create_dir_all(&s.config_dir).unwrap();
        fs::write(s.config_dir.join("deepseek.key"), "sk-secret-deepseek\n").unwrap();
        fs::write(s.config_dir.join("telegram.token"), "999:AAVerySecretTg\n").unwrap();
        fs::write(s.config_dir.join("telegram_user_id"), "424242\n").unwrap();
        fs::write(s.config_dir.join("brave.key"), "BSA-SecretBrave\n").unwrap();
        env_set(&s.config_dir, "MY_INTEGRATION_KEY", "top-secret-env").unwrap();

        let text = render_status(&s);
        assert!(text.contains("Model & Auth:"));
        assert!(text.contains("Brave Search API"));
        assert!(text.contains("MY_INTEGRATION_KEY"));
        assert!(text.contains("owner 424242"));
        for secret in [
            "sk-secret-deepseek",
            "AAVerySecretTg",
            "BSA-SecretBrave",
            "top-secret-env",
        ] {
            assert!(!text.contains(secret), "status leaked secret {secret}");
        }
    }

    #[test]
    fn config_set_unset_and_rollback_on_invalid() {
        let tmp = TempDir::new().unwrap();
        let s = test_settings(tmp.path());
        let updated = config_set(&s, "web", "false").unwrap();
        assert!(!updated.web);
        assert_eq!(config_get(&updated, "web").unwrap(), "false");

        assert!(config_set(&updated, "provider", "banana").is_err());
        let raw = fs::read_to_string(s.config_dir.join("config.toml")).unwrap();
        assert!(!raw.contains("banana"));

        let reset = config_unset(&updated, "web").unwrap();
        assert!(reset.web);
    }
}
