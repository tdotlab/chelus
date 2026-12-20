use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::Local;
use rand::RngCore;

use crate::compaction;
use crate::config::Settings;
use crate::fs_util::ensure_dir_0700;

pub const KEEP_SECS: u64 = 86_400;
pub const MAX_SAVED_CHARS: usize = 2_000_000;
pub const MAX_FILES: usize = 100;
pub const MAX_TOTAL_BYTES: u64 = 50 * 1024 * 1024;
pub const HEAD_SHARE: f64 = 0.75;

pub fn spill_dir(s: &Settings) -> PathBuf {
    s.cache_dir.join("spill")
}

fn safe_label(label: &str) -> String {
    let out: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(30)
        .collect();
    if out.is_empty() {
        "output".to_string()
    } else {
        out
    }
}

pub fn shown_path(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if let Some(h) = home {
        if let Ok(rel) = path.strip_prefix(&h) {
            return format!("~/{}", rel.to_string_lossy().replace('\\', "/"));
        }
    }
    path.to_string_lossy().into_owned()
}

pub fn prune(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    let mut kept: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
        let age = now.duration_since(mtime).unwrap_or_default().as_secs();
        if age > KEEP_SECS {
            let _ = fs::remove_file(&path);
        } else {
            kept.push((mtime, meta.len(), path));
        }
    }
    // Audit fix: enforce file count and total byte caps so runaway tool loops cannot fill disk.
    kept.sort_by_key(|(mtime, _, _)| *mtime);
    let mut total_bytes: u64 = kept.iter().map(|(_, sz, _)| *sz).sum();
    let mut count = kept.len();
    for (_, sz, path) in kept {
        if count <= MAX_FILES && total_bytes <= MAX_TOTAL_BYTES {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            count = count.saturating_sub(1);
            total_bytes = total_bytes.saturating_sub(sz);
        }
    }
}

pub fn save(s: &Settings, label: &str, text: &str, redact: bool) -> Result<PathBuf, std::io::Error> {
    let dir = spill_dir(s);
    ensure_dir_0700(&dir)?;
    prune(&dir);
    let content = if redact {
        compaction::redact(text, true)
    } else {
        text.to_string()
    };
    let char_count = content.chars().count();
    let final_text = if char_count > MAX_SAVED_CHARS {
        let head: String = content.chars().take(MAX_SAVED_CHARS).collect();
        format!("{head}\n[saved copy stopped after {MAX_SAVED_CHARS} characters]\n")
    } else {
        content
    };
    let stamp = Local::now().format("%Y%m%d-%H%M%S");
    let mut rand_bytes = [0u8; 3];
    rand::thread_rng().fill_bytes(&mut rand_bytes);
    let name = format!("{}-{stamp}-{}.txt", safe_label(label), hex::encode(rand_bytes));
    let path = dir.join(name);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    file.write_all(final_text.as_bytes())?;
    let _ = file.sync_all();
    Ok(path)
}

fn window(text: &str, limit: usize) -> (String, String) {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let head_budget = ((limit as f64) * HEAD_SHARE) as usize;
    let tail_budget = limit.saturating_sub(head_budget);
    let mut head: String = chars[..head_budget.min(n)].iter().collect();
    if let Some(pos) = head.rfind('\n') {
        if pos > head.len() / 2 {
            head.truncate(pos + 1);
        }
    }
    let mut tail = if tail_budget > 0 && n > tail_budget {
        chars[n - tail_budget..].iter().collect::<String>()
    } else {
        String::new()
    };
    if let Some(pos) = tail.find('\n') {
        if pos < tail.len() / 2 {
            tail = tail[pos + 1..].to_string();
        }
    }
    (head, tail)
}

/// Fit tool output within `limit` chars.
/// Audit fix H1: when `redact=true`, redact BEFORE slicing AND even when `text.len() <= limit`,
/// so secrets in `run_shell`/`shell_jobs` never reach the cloud LLM unredacted.
pub fn fit(
    s: &Settings,
    label: &str,
    raw_text: &str,
    limit: usize,
    redact: bool,
    what: &str,
) -> String {
    let text = if redact {
        compaction::redact(raw_text, true)
    } else {
        raw_text.to_string()
    };
    let total_chars = text.chars().count();
    if total_chars <= limit {
        return text;
    }
    let (head, tail) = window(&text, limit);
    match save(s, label, &text, false) {
        Ok(path) => {
            let head_chars = head.chars().count();
            let tail_chars = tail.chars().count();
            let hidden = total_chars.saturating_sub(head_chars + tail_chars);
            let first = head.bytes().filter(|&b| b == b'\n').count() + 1;
            let total_lines = text.bytes().filter(|&b| b == b'\n').count() + 1;
            let tail_lines = tail.bytes().filter(|&b| b == b'\n').count();
            let last = total_lines.saturating_sub(tail_lines);
            let end_line = first.max(last.saturating_sub(1));
            let where_shown = shown_path(&path);
            let footer = format!(
                "\n... [{hidden} characters of {what} not shown here (lines {first} to about {end_line}). \
                 The full {what} ({total_chars} characters) is saved: read_file path={where_shown} offset={first}]\n"
            );
            format!("{head}{footer}{tail}")
        }
        Err(_) => {
            let cut: String = text.chars().take(limit).collect();
            format!(
                "{cut}\n... [cut off: {} more characters; the full text could not be saved]",
                total_chars - limit
            )
        }
    }
}
