//! What Chelus keeps for its owner: memory, notes, skills, and changes it suggests.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{json, Value};

use super::errors::{AppError, Reply};
use super::{count, maybe, params, view, App, Act};
use crate::approval::{ApprovalRequest, Choice};
use crate::config::Settings;
use crate::memory;
use crate::notes;
use crate::skills;
use crate::store::Store;
use crate::tools::{ToolCtx, ToolError};

pub fn handle(app: &Arc<App>, method: &str, p: Value) -> Act {
    let known = [
        "memory.list", "memory.add", "memory.edit", "memory.delete", "note.list", "note.read", "note.save",
        "note.delete", "skill.list", "skill.read", "skill.save", "skill.delete", "skill.undo", "change.list",
        "change.answer",
    ];
    if !known.contains(&method) {
        return super::unknown(method);
    }
    let app = Arc::clone(app);
    let method = method.to_string();
    // Notes are indexed as they are read, which can take a moment, so none of this holds up the rest.
    Act::Later(Box::new(move || {
        let s = app.settings();
        match method.split('.').next().unwrap_or("") {
            "memory" => memories(&s, &method, &p),
            "note" => note(&app, &s, &method, &p),
            "skill" => skill(&app, &s, &method, &p),
            _ => change(&app, &s, &method, &p),
        }
    }))
}

pub fn count_notes(s: &Settings) -> usize {
    walkdir::WalkDir::new(s.notes_root())
        .max_depth(notes::MAX_DEPTH + 1)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file() && e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("md")))
        .count()
}

fn wrong(e: impl std::fmt::Display) -> AppError {
    let text = e.to_string();
    let missing = ["no note", "not found", "no skill", "does not exist", "no pending", "nothing to undo", "unknown skill"];
    let kind = if missing.iter().any(|m| text.to_ascii_lowercase().contains(m)) { "not_found" } else { "bad_request" };
    AppError::from_text(&text, kind)
}

fn gone() -> AppError {
    AppError::new("changed", "That has changed since you opened it. Look again first.")
}

/// Runs a tool's own code for a change the owner makes by hand. Its checks still apply; its question
/// doesn't, because the owner is the one asking.
fn by_hand(
    store: &Store,
    run: impl FnOnce(&mut ToolCtx<'_>) -> Result<String, ToolError>,
) -> Result<String, AppError> {
    let mut ctx = ToolCtx {
        store,
        session_id: 0,
        guest: false,
        actor: "owner",
        viewed: &mut HashSet::new(),
        staged: &mut Vec::new(),
        memory_failures: &mut 0,
        memory_notes: &mut Vec::new(),
        note_changes: &mut Vec::new(),
        edit_misses: &mut HashMap::new(),
        live_history: &[],
        approve: &mut |_: ApprovalRequest| Choice::Once,
        on_event: &mut |_: &str, _: &str| {},
    };
    let out = run(&mut ctx).map_err(|e| wrong(e.0))?;
    if out.starts_with("denied:") {
        return Err(AppError::bad(out));
    }
    Ok(out)
}

fn memories(s: &Settings, method: &str, p: &Value) -> Reply {
    if method != "memory.list" {
        let target = params(p, "target")?;
        if !matches!(target, "memory" | "user") {
            return Err(AppError::bad("target must be memory or user"));
        }
        let (id, text) = match method {
            "memory.add" => (None, Some(params(p, "text")?)),
            "memory.edit" => (Some(params(p, "id")?), Some(params(p, "text")?)),
            _ => (Some(params(p, "id")?), None),
        };
        if !memory::owner_change(s, target, id, text).map_err(wrong)? {
            return Err(gone());
        }
    }
    let list = |target: &str| -> Reply {
        let (used, limit, entries) = memory::usage(s, target).map_err(wrong)?;
        let entries: Vec<Value> =
            entries.iter().map(|e| json!({ "id": memory::entry_id(e), "text": e })).collect();
        Ok(json!({ "used": used, "limit": limit, "entries": entries }))
    };
    Ok(json!({ "memory": list("memory")?, "user": list("user")? }))
}

fn note(app: &App, s: &Settings, method: &str, p: &Value) -> Reply {
    match method {
        "note.list" => {
            let query = maybe(p, "query").unwrap_or("");
            let limit = count(p, "limit", 100, 1000) as usize;
            let (total, rows) = notes::owner_list(s, query, limit).map_err(wrong)?;
            let rows: Vec<Value> = rows
                .into_iter()
                .map(|(name, updated, snippet)| {
                    let mut v = json!({ "name": name, "updated": updated });
                    if let Some(sn) = snippet {
                        v["snippet"] = json!(view::one_line(&sn.replace('\n', " ")));
                    }
                    v
                })
                .collect();
            Ok(json!({ "notes": rows, "total": total }))
        }
        "note.read" => {
            let (name, text, rev) = notes::owner_read(s, params(p, "name")?).map_err(wrong)?;
            Ok(json!({ "name": name, "text": text, "rev": rev }))
        }
        "note.save" => {
            let name = params(p, "name")?;
            let text = p.get("text").and_then(Value::as_str).ok_or_else(|| AppError::bad("text is missing"))?;
            let (name, rev) = notes::owner_save(s, name, text, maybe(p, "rev")).map_err(wrong)?.ok_or_else(gone)?;
            Ok(json!({ "name": name, "rev": rev }))
        }
        _ => {
            let name = params(p, "name")?;
            let store = app.store()?;
            let args = json!({ "name": name });
            by_hand(&store, |ctx| notes::handle_trash(s, &args, ctx))?;
            Ok(json!({ "name": name }))
        }
    }
}

fn skill(app: &App, s: &Settings, method: &str, p: &Value) -> Reply {
    let base = skills::root(s);
    if method == "skill.list" {
        let store = app.store()?;
        let pinned: HashSet<String> =
            store.usage_rows().into_iter().filter(|r| r.pinned != 0).map(|r| r.name).collect();
        let list: Vec<Value> = skills::discover(&base)
            .into_iter()
            .map(|k| {
                json!({ "name": k.name, "category": k.category, "description": k.description,
                    "pinned": pinned.contains(&k.name) })
            })
            .collect();
        return Ok(json!({ "skills": list }));
    }
    let name = params(p, "name")?;
    match method {
        "skill.read" => {
            let k = skills::require(&base, name).map_err(wrong)?;
            let text = skills::read_skill_file(&k.path).map_err(wrong)?;
            Ok(json!({ "name": k.name, "text": text, "files": skills::support_files(&k) }))
        }
        "skill.save" => {
            let text = params(p, "text")?;
            let store = app.store()?;
            let exists = skills::find(&base, name).map_err(wrong)?.is_some();
            let action = if exists { "patch" } else { "create" };
            let args = json!({ "action": action, "name": name, "content": text });
            let message = by_hand(&store, |ctx| skills::tools::handle_manage(s, &args, ctx))?;
            Ok(json!({ "name": name, "message": message }))
        }
        "skill.delete" => {
            let store = app.store()?;
            let args = json!({ "action": "delete", "name": name });
            let message = by_hand(&store, |ctx| skills::tools::handle_manage(s, &args, ctx))?;
            Ok(json!({ "name": name, "message": message }))
        }
        _ => {
            let store = app.store()?;
            let message = skills::tools::undo(s, &store, name).map_err(wrong)?;
            Ok(json!({ "name": name, "message": message }))
        }
    }
}

fn change(app: &App, s: &Settings, method: &str, p: &Value) -> Reply {
    let store = app.store()?;
    if method == "change.list" {
        let list: Vec<Value> = store
            .pending()
            .iter()
            .map(|r| {
                let about = match r.origin.as_str() {
                    memory::ORIGIN => "memory",
                    notes::ORIGIN => "note",
                    _ => "skill",
                };
                json!({ "id": r.id, "about": about, "title": r.gist, "at": r.ts,
                    "detail": skills::tools::pending_card(r, s) })
            })
            .collect();
        return Ok(json!({ "changes": list }));
    }
    let id = params(p, "id")?;
    let accept = p.get("accept").and_then(Value::as_bool).ok_or_else(|| AppError::bad("accept must be true or false"))?;
    let message = if accept {
        skills::tools::apply_pending(s, &store, id)
    } else {
        skills::tools::reject_pending(&store, id)
    }
    .map_err(wrong)?;
    Ok(json!({ "message": message }))
}
