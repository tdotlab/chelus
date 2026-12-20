use std::collections::HashSet;
use std::fs;
use std::path::Path;

use serde_json::{json, Value};
use similar::{ChangeTag, TextDiff};

use crate::config::Settings;
use crate::fs_util::{atomic_write_bytes, read_file_bounded};
use crate::tools::{resolve_path, ToolCtx, ToolError};

pub const MAX_BYTES: usize = 2 * 1024 * 1024;
pub const CARD_DIFF_CHARS: usize = 2500;
pub const MISSES_BEFORE_HINT: usize = 3;

#[derive(Debug, Clone)]
pub struct MatchResult {
    pub after: String,
    pub count: usize,
    pub strategy: &'static str,
}

#[derive(Debug)]
pub enum FindError {
    AlreadyDone,
    Message(String),
}

fn normalize_quotes_dashes(line: &str) -> String {
    let translated: String = line
        .chars()
        .map(|c| match c {
            '‘' | '’' => '\'',
            '“' | '”' => '"',
            '–' | '—' | '−' => '-',
            '\u{00a0}' => ' ',
            _ => c,
        })
        .collect();
    translated.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn collapse_inner_ws(line: &str) -> String {
    let lead_len = line.len() - line.trim_start().len();
    let indent = &line[..lead_len];
    let rest = line[lead_len..].split_whitespace().collect::<Vec<_>>().join(" ");
    format!("{indent}{rest}")
}

fn collapse_all_ws(line: &str) -> String {
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn line_strategy(line: &str, mode: usize) -> String {
    match mode {
        0 => line.trim_end().to_string(),
        1 => collapse_inner_ws(line),
        2 => collapse_all_ws(line),
        _ => normalize_quotes_dashes(line),
    }
}

fn strategy_name(mode: usize) -> &'static str {
    match mode {
        0 => "trailing whitespace ignored",
        1 => "whitespace runs ignored",
        2 => "indentation ignored",
        _ => "quotes and dashes normalized",
    }
}

fn unescape_simple(s: &str) -> String {
    s.replace("\\n", "\n").replace("\\t", "\t")
}

fn leading_ws(s: &str) -> &str {
    let idx = s
        .find(|c: char| !c.is_whitespace())
        .unwrap_or(s.len());
    &s[..idx]
}

fn reindent(matched_first: &str, old_first: &str, new_text: &str) -> String {
    let have = leading_ws(matched_first);
    let gave = leading_ws(old_first);
    if have == gave {
        return new_text.to_string();
    }
    let mut out = Vec::new();
    for line in new_text.split('\n') {
        if let Some(add) = have.strip_prefix(gave) {
            if line.is_empty() {
                out.push(String::new());
            } else {
                out.push(format!("{add}{line}"));
            }
        } else if let Some(drop_p) = gave.strip_prefix(have) {
            out.push(line.strip_prefix(drop_p).unwrap_or(line).to_string());
        } else {
            out.push(line.to_string());
        }
    }
    out.join("\n")
}

fn exact_hits(text: &str, needle: &str) -> Vec<(usize, usize)> {
    if needle.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    let mut pos = 0;
    while let Some(rel) = text[pos..].find(needle) {
        let start = pos + rel;
        let end = start + needle.len();
        hits.push((start, end));
        pos = end;
    }
    hits
}

fn by_lines(text: &str, needle: &str, mode: usize) -> Vec<(usize, usize, String)> {
    let tlines: Vec<&str> = text.split('\n').collect();
    let nlines: Vec<&str> = needle.split('\n').collect();
    if nlines.is_empty() || nlines.iter().all(|l| l.trim().is_empty()) {
        return Vec::new();
    }
    let tnorm: Vec<String> = tlines.iter().map(|l| line_strategy(l, mode)).collect();
    let nnorm: Vec<String> = nlines.iter().map(|l| line_strategy(l, mode)).collect();
    if nnorm.len() > tnorm.len() {
        return Vec::new();
    }
    // Precompute byte offsets for each line start (without trailing '\n').
    let mut starts = Vec::with_capacity(tlines.len());
    let mut off = 0usize;
    for l in &tlines {
        starts.push(off);
        off += l.len() + 1;
    }
    let mut hits = Vec::new();
    let mut i = 0;
    while i + nnorm.len() <= tnorm.len() {
        if tnorm[i..i + nnorm.len()] == nnorm[..] {
            let s_byte = starts[i];
            let last_idx = i + nnorm.len() - 1;
            let e_byte = starts[last_idx] + tlines[last_idx].len();
            hits.push((s_byte, e_byte, tlines[i].to_string()));
            i += nnorm.len();
        } else {
            i += 1;
        }
    }
    hits
}

fn apply_spans(text: &str, spans: &[(usize, usize)], replacement: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for &(s, e) in spans {
        out.push_str(&text[last..s]);
        out.push_str(replacement);
        last = e;
    }
    out.push_str(&text[last..]);
    out
}

fn line_number_at(text: &str, byte_idx: usize) -> usize {
    text.as_bytes()[..byte_idx.min(text.len())]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
        + 1
}

/// Matching ladder shared by `edit_file` and `note_edit`.
pub fn find(
    text: &str,
    old_raw: &str,
    new_raw: &str,
    replace_all: bool,
) -> Result<MatchResult, FindError> {
    let old = old_raw.replace("\r\n", "\n");
    let new = new_raw.replace("\r\n", "\n");
    if old.is_empty() {
        return Err(FindError::Message(
            "old_string must not be empty".to_string(),
        ));
    }
    if old == new {
        return Err(FindError::Message(
            "old_string and new_string are identical; nothing to change".to_string(),
        ));
    }

    let mut candidates: Vec<(String, String, &'static str)> = vec![(old.clone(), new.clone(), "")];
    if !old.contains('\n') && (old.contains("\\n") || old.contains("\\t")) {
        candidates.push((
            unescape_simple(&old),
            unescape_simple(&new),
            "escaped newlines read as newlines",
        ));
    }
    let old_trimmed = old.trim_matches('\n');
    if old_trimmed != old && !old_trimmed.is_empty() {
        candidates.push((
            old_trimmed.to_string(),
            new.trim_matches('\n').to_string(),
            "blank lines at the ends ignored",
        ));
    }

    // 1. Exact matches across candidates.
    for (cand_old, cand_new, note) in &candidates {
        let hits = exact_hits(text, cand_old);
        if !hits.is_empty() {
            if hits.len() > 1 && !replace_all {
                let lines = hits
                    .iter()
                    .take(10)
                    .map(|&(s, _)| line_number_at(text, s).to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(FindError::Message(format!(
                    "old_string matched {} places (lines {lines}); include more context or set replace_all=true",
                    hits.len()
                )));
            }
            let after = apply_spans(text, &hits, cand_new);
            if after == text {
                return Err(FindError::Message("edit produced no change".to_string()));
            }
            return Ok(MatchResult {
                after,
                count: hits.len(),
                strategy: note,
            });
        }
    }

    // 2. Line-based normalizing strategies.
    for mode in 0..4 {
        for (cand_old, cand_new, _) in &candidates {
            let hits = by_lines(text, cand_old, mode);
            if !hits.is_empty() {
                if hits.len() > 1 && !replace_all {
                    let lines = hits
                        .iter()
                        .take(10)
                        .map(|(s, _, _)| line_number_at(text, *s).to_string())
                        .collect::<Vec<_>>()
                        .join(", ");
                    return Err(FindError::Message(format!(
                        "old_string matched {} places (lines {lines}); include more context or set replace_all=true",
                        hits.len()
                    )));
                }
                let spans: Vec<(usize, usize)> = hits.iter().map(|(s, e, _)| (*s, *e)).collect();
                let mut replacement = cand_new.clone();
                if mode >= 2 {
                    let old_first = cand_old.split('\n').next().unwrap_or("");
                    replacement = reindent(&hits[0].2, old_first, &replacement);
                }
                let after = apply_spans(text, &spans, &replacement);
                if after == text {
                    return Err(FindError::Message("edit produced no change".to_string()));
                }
                return Ok(MatchResult {
                    after,
                    count: hits.len(),
                    strategy: strategy_name(mode),
                });
            }
        }
    }

    // Audit fix: only report AlreadyDone for non-trivial replacements (multi-line or >= 20 chars)
    // to prevent silently dropping edits when a tiny token like "Done" or "return True" exists.
    let new_trim = new.trim();
    if (new_trim.contains('\n') || new_trim.chars().count() >= 20)
        && (text.contains(&new) || !by_lines(text, &new, 0).is_empty())
    {
        return Err(FindError::AlreadyDone);
    }

    let first_non_blank = old.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let hint = closest_lines(text, first_non_blank);
    Err(FindError::Message(format!(
        "old_string was not found{hint}"
    )))
}

fn token_overlap(a: &str, b: &str) -> f64 {
    let wa: HashSet<String> = a
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if wa.is_empty() {
        return 0.0;
    }
    let wb: HashSet<String> = b
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let hit = wa.intersection(&wb).count();
    hit as f64 / wa.len().max(wb.len()) as f64
}

fn closest_lines(text: &str, needle: &str) -> String {
    let n = needle.trim();
    if n.is_empty() {
        return String::new();
    }
    let mut scored: Vec<(f64, usize, String)> = Vec::new();
    for (idx, line) in text.lines().enumerate().take(20_000) {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let s = if t.contains(n) || n.contains(t) {
            0.75
        } else {
            token_overlap(n, t)
        };
        if s >= 0.45 {
            let clip: String = line.chars().take(160).collect();
            scored.push((s, idx + 1, clip));
        }
    }
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    scored.truncate(3);
    if scored.is_empty() {
        return String::new();
    }
    let items = scored
        .into_iter()
        .map(|(_, ln, s)| format!("  line {ln}: {s}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!("\nClosest lines:\n{items}")
}

pub fn unified_diff(filename: &str, before: &str, after: &str, context: usize) -> String {
    let diff = TextDiff::from_lines(before, after);
    let mut out = format!("--- a/{filename}\n+++ b/{filename}\n");
    for group in diff.grouped_ops(context) {
        let first = &group[0];
        let last = &group[group.len() - 1];
        let old_start = first.old_range().start + 1;
        let old_len = last.old_range().end - first.old_range().start;
        let new_start = first.new_range().start + 1;
        let new_len = last.new_range().end - first.new_range().start;
        out.push_str(&format!("@@ -{old_start},{old_len} +{new_start},{new_len} @@\n"));
        for op in group {
            for change in diff.iter_changes(&op) {
                let sign = match change.tag() {
                    ChangeTag::Delete => '-',
                    ChangeTag::Insert => '+',
                    ChangeTag::Equal => ' ',
                };
                out.push(sign);
                out.push_str(change.value());
                if !change.value().ends_with('\n') {
                    out.push('\n');
                }
            }
        }
    }
    out
}

pub fn card_diff(diff: &str) -> String {
    if diff.chars().count() <= CARD_DIFF_CHARS {
        return diff.trim_end().to_string();
    }
    let head: String = diff.chars().take(CARD_DIFF_CHARS).collect();
    let cut = match head.rfind('\n') {
        Some(pos) => &head[..pos],
        None => head.as_str(),
    };
    let shown_lines = cut.bytes().filter(|&b| b == b'\n').count() + 1;
    let total_lines = diff.trim_end().bytes().filter(|&b| b == b'\n').count() + 1;
    let rest = total_lines.saturating_sub(shown_lines);
    if rest > 0 {
        format!("{cut}\n... ({rest} more diff lines)")
    } else {
        format!("{cut}\n... (line truncated)")
    }
}

pub struct EditPlan {
    pub path: std::path::PathBuf,
    pub bom: bool,
    pub crlf: bool,
    pub after: String,
    pub count: usize,
    pub strategy: &'static str,
    pub diff: String,
}

pub fn read_text_meta(path: &Path) -> Result<(String, bool, bool), ToolError> {
    // Audit fix: bounded read prevents OOM on >2 MiB files.
    let raw = read_file_bounded(path, MAX_BYTES)
        .map_err(|e| ToolError(format!("cannot read {}: {e}", path.display())))?;
    let probe = &raw[..raw.len().min(8192)];
    if probe.contains(&0) {
        return Err(ToolError(format!("{} looks like a binary file", path.display())));
    }
    let (bom, body) = if raw.starts_with(&[0xef, 0xbb, 0xbf]) {
        (true, &raw[3..])
    } else {
        (false, raw.as_slice())
    };
    let text = std::str::from_utf8(body)
        .map_err(|_| ToolError(format!("{} is not valid UTF-8 text", path.display())))?;
    let crlf_count = text.matches("\r\n").count();
    let lf_count = text.bytes().filter(|&b| b == b'\n').count();
    // Preserve CRLF only if the file actually uses CRLF line endings cleanly.
    let crlf = crlf_count > 0 && crlf_count * 2 >= lf_count;
    let norm = text.replace("\r\n", "\n");
    Ok((norm, bom, crlf))
}

fn plan_edit(s: &Settings, args: &Value, guest: bool) -> Result<Result<EditPlan, String>, ToolError> {
    let raw_path = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError("path must be a string".to_string()))?;
    let old_s = args
        .get("old_string")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError("old_string must be a string".to_string()))?;
    let new_s = args
        .get("new_string")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError("new_string must be a string".to_string()))?;
    let replace_all = args
        .get("replace_all")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let path = resolve_path(s, raw_path, guest)?;
    let (text, bom, crlf) = read_text_meta(&path)?;
    match find(&text, old_s, new_s, replace_all) {
        Ok(m) => {
            let fname = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "file".to_string());
            let diff = unified_diff(&fname, &text, &m.after, 2);
            Ok(Ok(EditPlan {
                path,
                bom,
                crlf,
                after: m.after,
                count: m.count,
                strategy: m.strategy,
                diff,
            }))
        }
        Err(FindError::AlreadyDone) => Ok(Err(format!(
            "no change: new_string is already in {}, so this edit looks already applied",
            path.display()
        ))),
        Err(FindError::Message(msg)) => Err(ToolError(format!("in {}: {msg}", path.display()))),
    }
}

pub fn prepare(
    s: &Settings,
    args: &mut Value,
    ctx: &mut ToolCtx<'_>,
) -> Result<Option<String>, ToolError> {
    let raw_path = args
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    match plan_edit(s, args, ctx.guest) {
        Ok(Ok(plan)) => {
            if let Some(obj) = args.as_object_mut() {
                obj.insert(
                    "path".to_string(),
                    Value::String(plan.path.to_string_lossy().into_owned()),
                );
                obj.insert("_diff".to_string(), Value::String(plan.diff));
                let note = if plan.strategy.is_empty() {
                    String::new()
                } else {
                    format!("Matched with {}; check the diff.", plan.strategy)
                };
                obj.insert("_note".to_string(), Value::String(note));
            }
            Ok(None)
        }
        Ok(Err(done)) => Ok(Some(done)),
        Err(e) => {
            let count = {
                let c = ctx.edit_misses.entry(raw_path).or_insert(0);
                *c += 1;
                *c
            };
            if count >= MISSES_BEFORE_HINT {
                Err(ToolError(format!(
                    "{}\n[hint: this edit missed {count} times; re-read the file with read_file first]",
                    e.0
                )))
            } else {
                Err(e)
            }
        }
    }
}

pub fn handle(s: &Settings, args: &Value, ctx: &mut ToolCtx<'_>) -> Result<String, ToolError> {
    let plan = match plan_edit(s, args, ctx.guest)? {
        Ok(p) => p,
        Err(done) => return Ok(done),
    };
    if let Some(expected_diff) = args.get("_diff").and_then(Value::as_str) {
        if plan.diff != expected_diff {
            return Err(ToolError(format!(
                "{} changed while waiting for approval; nothing was written. Try again.",
                plan.path.display()
            )));
        }
    }
    let mut encoded = if plan.crlf {
        plan.after.replace('\n', "\r\n")
    } else {
        plan.after.clone()
    };
    let mut bytes = Vec::with_capacity(encoded.len() + 3);
    if plan.bom {
        bytes.extend_from_slice(&[0xef, 0xbb, 0xbf]);
    }
    bytes.append(unsafe { encoded.as_mut_vec() });
    atomic_write_bytes(&plan.path, &bytes, 0o644, true)
        .map_err(|e| ToolError(format!("cannot write {}: {e}", plan.path.display())))?;
    ctx.edit_misses.remove(&plan.path.to_string_lossy().into_owned());
    let plural = if plan.count == 1 { "" } else { "s" };
    let note = if plan.strategy.is_empty() {
        String::new()
    } else {
        format!(" ({})", plan.strategy)
    };
    Ok(format!(
        "edited {}: {} replacement{plural}{note}\n{}",
        plan.path.display(),
        plan.count,
        plan.diff.trim_end()
    ))
}

/// Hint recommending `edit_file` when `write_file` overwrites a large file with >= 90% overlap.
/// Audit fix: bounded file read prevents OOM on huge files.
pub fn write_hint(path: &Path, new_content: &str) -> String {
    let Ok(meta) = fs::metadata(path) else {
        return String::new();
    };
    if !meta.is_file() || meta.len() < 3000 || meta.len() > MAX_BYTES as u64 {
        return String::new();
    }
    let Ok(before) = fs::read_to_string(path) else {
        return String::new();
    };
    let b_lines: HashSet<&str> = before.lines().collect();
    if b_lines.is_empty() {
        return String::new();
    }
    let a_lines: HashSet<&str> = new_content.lines().collect();
    let shared = b_lines.intersection(&a_lines).count();
    let overlap = shared as f64 / b_lines.len().max(1) as f64;
    if overlap >= 0.9 {
        let _ = json!(null);
        "\n[tip: most of this file was unchanged; edit_file is smaller and safer for targeted edits]".to_string()
    } else {
        String::new()
    }
}
