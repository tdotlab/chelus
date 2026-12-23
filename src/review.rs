use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{json, Value};

use crate::agent::conversation_prompt;
use crate::approval::Choice;
use crate::config::Settings;
use crate::guardrails::Guard;
use crate::memory;
use crate::provider::ProviderClient;
use crate::skills::tools::PENDING_CAP;
use crate::store::{recent_window, Store};
use crate::stream::Live;
use crate::tools::{self, ToolCtx};

pub const MAX_STEPS: usize = 16;

#[derive(Debug, Default, Clone)]
pub struct ReviewResult {
    pub saved: Vec<String>,
    pub remembered: Vec<String>,
    pub noted: Vec<String>,
    pub staged: Vec<String>,
    pub skipped: String,
    pub kinds: Vec<&'static str>,
}

impl ReviewResult {
    pub fn has_news(&self) -> bool {
        !self.saved.is_empty()
            || !self.remembered.is_empty()
            || !self.noted.is_empty()
            || !self.staged.is_empty()
            || !self.skipped.is_empty()
    }

    pub fn summary(&self) -> String {
        if !self.skipped.is_empty() && self.saved.is_empty() && self.remembered.is_empty() && self.noted.is_empty() && self.staged.is_empty() {
            return format!("Background review skipped: {}", self.skipped);
        }
        let mut parts = Vec::new();
        if !self.saved.is_empty() {
            parts.push(format!("skills updated ({})", self.saved.len()));
        }
        if !self.remembered.is_empty() {
            parts.push(format!("remembered ({})", self.remembered.len()));
        }
        if !self.noted.is_empty() {
            parts.push(format!("notes ({})", self.noted.len()));
        }
        if !self.staged.is_empty() {
            parts.push(format!("{} waiting for approval (/pending)", self.staged.len()));
        }
        if !self.skipped.is_empty() {
            parts.push(format!("note: {}", self.skipped));
        }
        if parts.is_empty() {
            "Background review: nothing to save.".to_string()
        } else {
            format!("Background review: {}.", parts.join(", "))
        }
    }
}

pub fn run(
    s: &Settings,
    api_key: &str,
    store: &Store,
    client: &ProviderClient,
    session_id: i64,
    guest: bool,
    want_skills: bool,
    want_memory: bool,
) -> ReviewResult {
    run_until(s, api_key, store, client, session_id, guest, want_skills, want_memory, None)
}

/// Like `run`, but gives up at once when `cancel` is set, so a new message never waits for a review.
#[allow(clippy::too_many_arguments)]
pub fn run_until(
    s: &Settings,
    api_key: &str,
    store: &Store,
    client: &ProviderClient,
    session_id: i64,
    guest: bool,
    want_skills: bool,
    want_memory: bool,
    cancel: Option<&AtomicBool>,
) -> ReviewResult {
    let mut res = ReviewResult::default();
    // Audit fix: skip on guest or local profile.
    if guest {
        res.skipped = "guest conversation".to_string();
        return res;
    }
    if s.is_local() {
        res.skipped = "local profile".to_string();
        return res;
    }
    let waiting = store.pending().len();
    let mut do_skills = want_skills && s.review_interval > 0;
    let do_memory = want_memory && s.memory && s.memory_review_interval > 0;
    if do_skills && waiting >= PENDING_CAP {
        do_skills = false;
        res.skipped = format!("{waiting} earlier changes still wait for your approval (/pending)");
        if !do_memory {
            return res;
        }
    }
    if !do_skills && !do_memory {
        return res;
    }
    if do_skills {
        res.kinds.push("skills");
    }
    if do_memory {
        res.kinds.push("memory");
    }

    let holder = format!("pid={}:rev{:x}", std::process::id(), rand::random::<u16>());
    if let Err(busy) = store.acquire_lease(session_id, &holder, crate::store::LEASE_TTL_S) {
        res.skipped = busy.0;
        return res;
    }
    let history = store.messages(session_id).unwrap_or_default();
    let mut allowed: Vec<&'static str> = Vec::new();
    if do_skills {
        allowed.extend(["skills_list", "skill_view", "skill_manage", "read_file", "list_dir"]);
    }
    if do_memory {
        allowed.push("memory");
        if s.notes {
            allowed.extend(["notes_search", "note_read", "note_write", "note_edit"]);
        }
    }

    let mut prompt = if do_skills && do_memory {
        "Background review pass (do not reply to the user). Review the conversation above for reusable task procedures (skills) and durable facts about the owner and the device (memory/notes). Put procedures in skills, facts in memory/notes — never both. Save only genuinely reusable, non-secret lessons. If nothing is worth saving, reply 'nothing to save'.".to_string()
    } else if do_skills {
        "Background skill review pass (do not reply to the user). Review the conversation above for reusable procedures worth saving or patching in skills. You must skill_view an existing skill before patching it. If nothing is worth saving, reply 'nothing to save'.".to_string()
    } else {
        "Background memory review pass (do not reply to the user). Review the conversation above for durable facts about the owner or the device worth saving to memory or notes. Never save secrets. If nothing is worth saving, reply 'nothing to save'.".to_string()
    };
    if do_memory {
        let cur_mem = memory::owner_view(s);
        let stripped = cur_mem.split("\n\nFiles:").next().unwrap_or(&cur_mem);
        prompt.push_str(&format!("\n\nCurrent memory stores:\n{stripped}"));
    }

    let sys = conversation_prompt(s, store, session_id);
    let mut disabled = Vec::new();
    if !s.memory {
        disabled.push("memory".to_string());
    }
    if !s.session_search || !store.fts {
        disabled.push("session_search".to_string());
    }
    if !s.web {
        disabled.push("web_fetch".to_string());
        disabled.push("web_search".to_string());
    }
    if !s.notes {
        for n in crate::notes::TOOL_NAMES {
            disabled.push((*n).to_string());
        }
    }
    let tool_names = tools::available(false, &disabled);
    let schemas = tools::schemas(&tool_names, false);

    let mut turn: Vec<Value> = vec![json!({ "role": "user", "content": prompt })];
    let mut guard = Guard::new(true);
    let mut viewed = HashSet::new();
    let mut staged = Vec::new();
    let mut mem_fail = 0usize;
    let mut mem_notes = Vec::new();
    let mut note_changes = Vec::new();
    let mut edit_misses = HashMap::new();

    for _ in 0..MAX_STEPS {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            break;
        }
        if store.renew_lease(session_id, &holder, crate::store::LEASE_TTL_S).is_err() {
            break;
        }
        let mut combined = history.clone();
        combined.extend(turn.iter().cloned());
        let win = recent_window(&combined, s.history_chars.max(1) as usize);
        let mut msgs = Vec::with_capacity(win.len() + 1);
        msgs.push(json!({ "role": "system", "content": sys }));
        msgs.extend(win.iter().cloned());

        let mut quiet = |_: usize, _: usize, _: f64, _: &str| {};
        let answer = match cancel {
            None => client.chat(s, api_key, &msgs, &schemas, None, &mut quiet),
            Some(cancel) => {
                let mut live = Live { cancel, on_delta: &mut |_| {}, on_wait: &mut |_, _, _, _| {} };
                client.chat_with(s, api_key, &msgs, &schemas, None, &mut quiet, Some(&mut live))
            }
        };
        let msg = match answer {
            Ok(m) => m,
            Err(_) => break,
        };
        if let Some(usage) = msg.get("_usage") {
            if usage.is_object() {
                let _ = store.log_usage(session_id, usage);
            }
        }
        let finish = msg.get("_finish_reason").and_then(Value::as_str).unwrap_or("");
        let calls = msg
            .get("tool_calls")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if calls.is_empty() || (finish == "length" && !calls.is_empty()) {
            break;
        }
        let deduped = crate::agent::dedupe_calls(&calls);
        let mut assistant_row = msg.clone();
        if let Some(o) = assistant_row.as_object_mut() {
            o.remove("_finish_reason");
            o.remove("_usage");
            o.insert("tool_calls".to_string(), Value::Array(deduped.clone()));
        }
        turn.push(assistant_row);

        for call in deduped {
            let cid = call.get("id").and_then(Value::as_str).unwrap_or("");
            let fn_obj = call.get("function");
            let name = fn_obj
                .and_then(|f| f.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let raw_args = fn_obj
                .and_then(|f| f.get("arguments"))
                .and_then(Value::as_str)
                .unwrap_or("{}");
            if guard.halt.is_some() {
                turn.push(json!({ "role": "tool", "tool_call_id": cid, "content": "not run: guard halted review" }));
                continue;
            }
            if !allowed.contains(&name) {
                turn.push(json!({
                    "role": "tool",
                    "tool_call_id": cid,
                    "content": format!("denied: this review may only use {}", allowed.join(", "))
                }));
                continue;
            }
            let Ok(args) = serde_json::from_str::<Value>(raw_args) else {
                turn.push(json!({ "role": "tool", "tool_call_id": cid, "content": "error: bad JSON arguments" }));
                continue;
            };
            let pre = guard.before_call(name, &args);
            if !pre.allows_execution() {
                turn.push(json!({ "role": "tool", "tool_call_id": cid, "content": format!("blocked: {}", pre.message) }));
                continue;
            }
            let mut approve_deny = |_req: crate::approval::ApprovalRequest| Choice::Deny;
            let mut on_evt = |_k: &str, _v: &str| {};
            let mut ctx = ToolCtx {
                store,
                session_id,
                guest: false,
                actor: "review",
                viewed: &mut viewed,
                staged: &mut staged,
                memory_failures: &mut mem_fail,
                memory_notes: &mut mem_notes,
                note_changes: &mut note_changes,
                edit_misses: &mut edit_misses,
                live_history: &combined,
                approve: &mut approve_deny,
                on_event: &mut on_evt,
            };
            let (out, failed) = crate::agent::dispatch_tool(s, name, &args, &mut ctx);
            if name == "skill_manage" && !failed && !out.starts_with("staged") && !out.starts_with("denied:") {
                res.saved.push(out.lines().next().unwrap_or("").to_string());
            }
            let _ = guard.after_call(name, &args, &out, failed);
            let _ = guard.observe_call(name, &args, &out, cid, failed);
            turn.push(json!({ "role": "tool", "tool_call_id": cid, "content": out }));
        }
        if guard.halt.is_some() {
            break;
        }
    }

    store.release_lease(session_id, &holder);
    res.remembered = mem_notes;
    res.noted = note_changes;
    res.staged = staged;
    res
}
