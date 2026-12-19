use sha2::{Digest, Sha256};

use crate::config::Settings;
use crate::notes;
use crate::skills;
use crate::store::{now_secs, Store};

pub const INTERVAL_S: f64 = 7.0 * 86_400.0;
pub const MIN_IDLE_S: f64 = 2.0 * 3600.0;
pub const STALE_AFTER_S: f64 = 14.0 * 86_400.0;
pub const ARCHIVE_AFTER_S: f64 = 30.0 * 86_400.0;

#[derive(Debug, Clone)]
pub struct CuratorReport {
    pub has_work: bool,
    pub text: String,
}

/// Check if weekly curation is due using wall-clock idle time (survives Android Doze!).
pub fn maybe_run(s: &Settings, store: &Store, idle_s: f64, now: f64) -> Option<CuratorReport> {
    if !s.curator || s.is_local() {
        return None;
    }
    let Some(last_str) = store.meta("curator_last") else {
        let _ = store.set_meta("curator_last", &now.to_string());
        return None;
    };
    let last = last_str.parse::<f64>().unwrap_or(now);
    if now - last < INTERVAL_S || idle_s < MIN_IDLE_S {
        return None;
    }
    Some(run(s, store, now, false))
}

/// Run skill archival and optional notes lint check.
/// Audit fixes: per-skill error isolation, deterministic sorted lint digest, sets `curator_last`
/// AFTER work finishes, and returns structured `has_work` instead of substring matching.
pub fn run(s: &Settings, store: &Store, now: f64, always: bool) -> CuratorReport {
    let base = skills::root(s);
    let mut stale = Vec::new();
    let mut archived = Vec::new();
    let mut errors = Vec::new();

    for row in store.usage_rows() {
        if row.created_by.as_deref() != Some("agent") || row.pinned != 0 || row.state == "archived" {
            continue;
        }
        let last_act = [row.created, row.last_used, row.last_viewed, row.last_patched]
            .into_iter()
            .flatten()
            .fold(f64::MIN, f64::max);
        let last_act = if last_act == f64::MIN { now } else { last_act };
        let idle = now - last_act;
        if idle > ARCHIVE_AFTER_S {
            match skills::find(&base, &row.name) {
                Ok(None) => {
                    let _ = store.set_usage_state(&row.name, Some("archived"), None, Some(Some(now)), None);
                }
                Ok(Some(sk)) => match skills::archive(&base, &sk) {
                    Ok(dest) => {
                        let dest_s = dest.to_string_lossy().into_owned();
                        let _ = store.add_revision(&sk.name, &sk.category, "curator", "delete", None, Some(&dest_s));
                        let _ = store.set_usage_state(&sk.name, Some("archived"), None, Some(Some(now)), None);
                        archived.push(sk.name);
                    }
                    Err(e) => errors.push(format!("{}: {e}", row.name)),
                },
                Err(e) => errors.push(format!("{}: {e}", row.name)),
            }
        } else if idle > STALE_AFTER_S && row.state != "stale" {
            let _ = store.set_usage_state(&row.name, Some("stale"), None, None, None);
            stale.push(row.name);
        }
    }

    let mut skill_parts = Vec::new();
    if !stale.is_empty() {
        skill_parts.push(format!("marked stale: {}", stale.join(", ")));
    }
    if !archived.is_empty() {
        skill_parts.push(format!("archived unused: {}", archived.join(", ")));
    }
    if !errors.is_empty() {
        skill_parts.push(format!("errors: {}", errors.join("; ")));
    }
    let skill_report = if skill_parts.is_empty() {
        "Skill curator: nothing to do.".to_string()
    } else {
        format!("Skill curator: {}.", skill_parts.join("; "))
    };

    let check = notes_check(s, store, always);
    let _ = store.set_meta("curator_last", &now.to_string());

    let has_work = !skill_parts.is_empty() || check.is_some();
    let text = match check {
        None => skill_report,
        Some(c) if !always && skill_parts.is_empty() => c,
        Some(c) => format!("{skill_report}\n{c}"),
    };
    CuratorReport { has_work, text }
}

fn notes_check(s: &Settings, store: &Store, always: bool) -> Option<String> {
    if !s.notes {
        return None;
    }
    let found = match notes::lint(s) {
        Ok(f) => f,
        Err(e) => return Some(format!("Notes check failed: {e}")),
    };
    let joined = found.join("\n");
    let mut h = Sha256::new();
    h.update(joined.as_bytes());
    let key = hex::encode(h.finalize())[..16].to_string();
    let prev = store.meta("notes_lint");
    let _ = store.set_meta("notes_lint", &key);
    let same = prev.as_deref() == Some(key.as_str());
    if !always && (same || found.is_empty()) {
        return None;
    }
    if found.is_empty() {
        Some("Notes check: nothing to report.".to_string())
    } else {
        Some(format!(
            "Notes check:\n{}",
            found.into_iter().map(|l| format!("- {l}")).collect::<Vec<_>>().join("\n")
        ))
    }
}

pub fn run_now(s: &Settings, store: &Store) -> String {
    run(s, store, now_secs(), true).text
}
