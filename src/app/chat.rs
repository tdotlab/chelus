//! Conversations: turns as events, approvals, and the commands both halves of the app show.

use std::cell::RefCell;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use rusqlite::params;
use serde_json::{json, Value};

use super::approvals::{self, Row, OPEN_FOR_S};
use super::errors::{classify, AppError, Reply};
use super::{base, count, db_error, host, lock, maybe, params as need, session_of, view, Act, App, Turn};
use crate::agent::{Agent, AgentEvent, LEARN_STEPS};
use crate::approval::{ApprovalRequest, Choice};
use crate::config::{load_api_key, Settings};
use crate::cron;
use crate::guardrails::{canonical_args, sha256_hex};
use crate::learn;
use crate::provider::{ErrorKind, ProviderError};
use crate::review;
use crate::store::{now_secs, Store};
use crate::stream::pause_or_wake;

const IMAGE_MAX: u64 = 10 * 1024 * 1024;
const NEEDED_TO_CHAT: u64 = 8 * 1024 * 1024;
const FULL_MAX: usize = 64 * 1024;
const OUTPUT_KEPT: usize = 16 * 1024;
const COMMANDS_KEPT: i64 = 200;

const COMMANDS: &str = "CREATE TABLE IF NOT EXISTS app_commands (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    step TEXT NOT NULL,
    session_id INTEGER NOT NULL,
    job TEXT,
    command TEXT NOT NULL,
    folder TEXT NOT NULL,
    started REAL NOT NULL,
    ended REAL,
    exit_code INTEGER,
    status TEXT NOT NULL,
    output TEXT NOT NULL DEFAULT '',
    approval TEXT
)";

pub fn prepare(store: &Store) -> rusqlite::Result<()> {
    approvals::prepare(store)?;
    store.db.execute_batch(COMMANDS)?;
    store
        .db
        .execute("UPDATE app_commands SET status = 'unknown' WHERE status = 'running'", [])?;
    // The last app process is gone (we hold its lock), so a turn it left can't still be running.
    if let Some(old) = store.meta("app_pid") {
        store.db.execute(
            "UPDATE sessions SET lease_holder = NULL, lease_expires = 0 WHERE lease_holder LIKE ?",
            [format!("pid={old}:%")],
        )?;
    }
    store.set_meta("app_pid", &std::process::id().to_string())
}

pub fn open_approvals(store: &Store) -> Vec<Value> {
    approvals::in_state(store, "pending").iter().map(Row::view).collect()
}

/// Closes approvals that ran out while Chelus was away, and picks up turns whose step was allowed
/// but had not begun.
pub fn after_hello(app: &Arc<App>, store: &Store) -> Vec<Box<dyn FnOnce() + Send>> {
    let now = now_secs();
    let mut go: Vec<Box<dyn FnOnce() + Send>> = Vec::new();
    for r in approvals::in_state(store, "pending") {
        if r.expires <= now {
            approvals::close(store, &r.id, "expired");
        }
    }
    for r in approvals::in_state(store, "allowed") {
        if r.expires <= now {
            approvals::close(store, &r.id, "expired");
        } else if let Some(f) = resume(app, r) {
            go.push(f);
        }
    }
    go
}

fn closed_event(app: &App, r: &Row, state: &str, choice: &str) {
    app.event(
        "approval.closed",
        json!({ "id": r.id, "turn": r.turn_id(), "step": r.step_id(),
            "outcome": approvals::outcome_of(state), "choice": choice }),
    );
}

// ---- Telling the app what a turn does ----

struct Running {
    row: i64,
    output: String,
}

/// Turns agent events into protocol events, for a conversation or for a scheduled job.
pub struct Narrator<'a> {
    app: &'a App,
    store: &'a Store,
    session: i64,
    turn: i64,
    folder: String,
    host: String,
    job: Option<String>,
    /// The step the model asked for last: number, tool, arguments.
    asked: (usize, String, Value),
    allowed: Option<Value>,
    command: Option<Running>,
    /// The step that is running now. An approval asked inside it leaves its end to it.
    inside: Option<usize>,
    steps: usize,
}

impl<'a> Narrator<'a> {
    pub fn new(app: &'a App, store: &'a Store, s: &Settings, session: i64, turn: i64, job: Option<String>) -> Self {
        Self {
            app,
            store,
            session,
            turn,
            folder: s.workdir.clone(),
            host: host(s),
            job,
            asked: (0, String::new(), Value::Null),
            allowed: None,
            command: None,
            inside: None,
            steps: 0,
        }
    }

    fn turn_id(&self) -> String {
        format!("{}.{}", self.session, self.turn)
    }

    fn step_id(&self, n: usize) -> String {
        format!("{}.{n}", self.turn_id())
    }

    pub fn on(&mut self, ev: AgentEvent<'_>) {
        let turn = self.turn_id();
        let chat = self.job.is_none();
        match ev {
            AgentEvent::Text { part, text } if chat => {
                self.app.event("reply.delta", json!({ "turn": turn, "part": part, "text": text }));
            }
            AgentEvent::Thinking { part, text } if chat => {
                self.app.event("thinking.delta", json!({ "turn": turn, "part": part, "text": text }));
            }
            AgentEvent::Reset { part } if chat => {
                self.app.event("reply.reset", json!({ "turn": turn, "part": part }));
            }
            AgentEvent::PartEnd { part, last } if chat => {
                self.app.event("part.end", json!({ "turn": turn, "part": part, "final": last }));
            }
            AgentEvent::Waiting { attempt, of, secs, error } if chat => {
                self.app.event(
                    "turn.waiting",
                    json!({ "turn": turn, "retry_at": now_secs() + secs, "attempt": attempt, "of": of,
                        "error": AppError::from_provider(error, &self.host).json() }),
                );
            }
            AgentEvent::Proposed { step, tool, args } => {
                self.asked = (step, tool.to_string(), args.clone());
                self.allowed = None;
            }
            AgentEvent::StepStart { step, tool, args } => self.step_start(step, tool, args),
            AgentEvent::StepOutput { step, text } => {
                self.app
                    .event("step.output", json!({ "step": self.step_id(step), "text": text }));
                if let Some(c) = self.command.as_mut() {
                    c.output.push_str(text);
                    if c.output.len() > 2 * OUTPUT_KEPT {
                        keep_tail(&mut c.output);
                    }
                }
            }
            AgentEvent::StepEnd { step, tool, out, failed, seconds } => {
                self.step_end(step, tool, out, failed, seconds);
            }
            _ => {}
        }
    }

    fn step_start(&mut self, step: usize, tool: &str, args: &Value) {
        self.steps += 1;
        self.inside = Some(step);
        let at = now_secs();
        let id = self.step_id(step);
        let mut v = json!({
            "turn": self.turn_id(), "session": self.session, "step": id, "tool": tool,
            "title": view::title(tool, args), "by": if self.job.is_some() { "job" } else { "chelus" },
            "folder": self.folder, "at": at,
        });
        if let Some(j) = &self.job {
            v["job"] = json!(j);
        }
        let allowed = self.allowed.take();
        if let Some(a) = &allowed {
            v["approval"] = a.clone();
        }
        if tool == "run_shell" {
            let command = args.get("command").and_then(Value::as_str).unwrap_or("");
            v["command"] = json!(command);
            let done = self.store.db.execute(
                "INSERT INTO app_commands (step, session_id, job, command, folder, started, status, approval)
                 VALUES (?, ?, ?, ?, ?, ?, 'running', ?)",
                params![id, self.session, self.job, command, self.folder, at, allowed.map(|a| a.to_string())],
            );
            if done.is_ok() {
                let row = self.store.db.last_insert_rowid();
                let _ = self
                    .store
                    .db
                    .execute("DELETE FROM app_commands WHERE id <= ?", [row - COMMANDS_KEPT]);
                self.command = Some(Running { row, output: String::new() });
            }
        }
        self.app.event("step.start", v);
    }

    /// A step that was asked about and never ran.
    fn step_refused(&self, state: &str) {
        let (step, tool, args) = &self.asked;
        if self.inside == Some(*step) {
            return;
        }
        let (status, summary) = match state {
            "denied" => ("denied", "You said no"),
            "expired" => ("denied", "Nobody answered in time"),
            _ => ("stopped", "Stopped"),
        };
        self.app.event(
            "step.end",
            json!({ "turn": self.turn_id(), "session": self.session, "step": self.step_id(*step), "tool": tool,
                "title": view::title(tool, args), "status": status, "summary": summary }),
        );
    }

    fn step_end(&mut self, step: usize, tool: &str, out: &str, failed: bool, seconds: f64) {
        self.inside = None;
        let status = if out.starts_with("denied:") {
            "denied"
        } else if out.starts_with(&format!("error: {}", crate::tools::STOPPED)) {
            "stopped"
        } else if failed {
            "failed"
        } else {
            "done"
        };
        let mut v = json!({
            "turn": self.turn_id(), "session": self.session, "step": self.step_id(step), "status": status,
            "summary": view::summary(tool, out), "seconds": (seconds * 100.0).round() / 100.0,
        });
        let code = if tool == "run_shell" { view::exit_code(out) } else { None };
        if let Some(c) = code {
            v["exit_code"] = json!(c);
        }
        if status == "failed" {
            // A command's own words decide nothing here unless Chelus itself gave up on it.
            let ours = tool != "run_shell" || out.starts_with("error:") || out.contains("No space left on device");
            if let Some(kind) = classify(out).filter(|_| ours) {
                v["error_type"] = json!(kind);
            }
        }
        if let Some(mut c) = self.command.take() {
            keep_tail(&mut c.output);
            // On screen it passes by; what stays in the database has its secrets masked.
            c.output = crate::compaction::redact(&c.output, true);
            let _ = self.store.db.execute(
                "UPDATE app_commands SET ended = ?, exit_code = ?, status = ?, output = ? WHERE id = ?",
                params![now_secs(), code, status, c.output, c.row],
            );
        }
        self.app.event("step.end", v);
        if out.starts_with("started background job") {
            self.app.jobs.nudge();
        }
    }

    fn notice(&self, kind: &str, text: &str) {
        self.app
            .event("notice", json!({ "turn": self.turn_id(), "session": self.session, "kind": kind, "text": text }));
    }
}

fn keep_tail(s: &mut String) {
    if s.len() > OUTPUT_KEPT {
        let mut cut = s.len() - OUTPUT_KEPT;
        while !s.is_char_boundary(cut) {
            cut += 1;
        }
        s.drain(..cut);
    }
}

// ---- Asking ----

fn card(req: &ApprovalRequest, tool: &str, args: &Value) -> Value {
    let text = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or("");
    let command = if tool == "run_shell" { text("command") } else { "" };
    let mut v = json!({
        "tool": tool, "title": req.title, "detail": req.detail, "reason": req.purpose,
        "choices": req.choices.iter()
            .map(|c| json!({ "id": c.as_str(), "label": req.label(*c) })).collect::<Vec<_>>(),
        "hidden_characters": view::has_hidden(&req.title) || view::has_hidden(&req.detail) || view::has_hidden(command),
    });
    if !command.is_empty() {
        v["command"] = json!(command);
    }
    let whole = match tool {
        "write_file" => text("content"),
        "edit_file" => text("_diff"),
        _ => "",
    };
    if !whole.is_empty() && !req.detail.contains(whole) {
        v["full"] = json!(view::clip(whole, FULL_MAX));
        if view::has_hidden(whole) {
            v["hidden_characters"] = json!(true);
        }
    }
    v
}

/// What an approval is for, down to the last character.
fn fingerprint(req: &ApprovalRequest, tool: &str, args: &Value, folder: &str) -> String {
    let facts = json!([tool, req.title, req.detail, folder, canonical_args(args)]);
    sha256_hex(&facts.to_string())
}

fn ask(app: &App, n: &RefCell<Narrator<'_>>, cancel: &AtomicBool, before: &RefCell<Option<Row>>, req: ApprovalRequest) -> Choice {
    let (store, row) = {
        let n = n.borrow();
        let (step, tool, args) = &n.asked;
        let print = fingerprint(&req, tool, args, &n.folder);
        // After a restart the answer may already be there, for this very step and nothing else.
        if let Some(r) = before.borrow_mut().take_if(|r| r.step == *step as i64 && r.print == print) {
            if r.state == "denied" {
                n.step_refused("denied");
                return Choice::Deny;
            }
            if approvals::spend(n.store, &r.id) {
                let choice = Choice::from_answer(&r.choice);
                drop(n);
                return choice;
            }
        }
        let now = now_secs();
        let id = format!("a_{}", hex::encode(rand::random::<[u8; 12]>()));
        let row = Row {
            id,
            session: n.session,
            turn: n.turn,
            step: *step as i64,
            card: card(&req, tool, args),
            print,
            folder: n.folder.clone(),
            asked: now,
            expires: now + OPEN_FOR_S,
            state: "pending".to_string(),
            choice: String::new(),
        };
        (n.store, row)
    };
    if let Err(e) = approvals::add(store, &row) {
        n.borrow().notice("error", &format!("An approval could not be saved, so the step was not run: {e}"));
        return Choice::Deny;
    }
    app.event("approval.asked", json!({ "approval": row.view() }));
    app.asking.fetch_add(1, Ordering::SeqCst);
    let stopped = || cancel.load(Ordering::Relaxed) && !app.quitting();
    let (state, choice) = app.bell.wait(store, &row.id, &stopped, &|| app.quitting());
    app.asking.fetch_sub(1, Ordering::SeqCst);
    closed_event(app, &row, &state, if state == "allowed" || state == "denied" { choice.as_str() } else { "" });
    if choice == Choice::Deny {
        n.borrow().step_refused(&state);
    }
    choice
}

// ---- Turns ----

struct Message {
    text: String,
    api_text: Option<String>,
    steps: Option<usize>,
    image: Option<String>,
}

enum Work {
    Say(Message),
    Resume(Row),
}

/// Marks a conversation as working. Nothing else may start a turn there until it ends.
fn claim(app: &App, session: i64, number: i64) -> Result<Arc<AtomicBool>, AppError> {
    let mut turns = lock(&app.turns);
    if app.quitting() {
        return Err(AppError::new("stopped", "Chelus is closing."));
    }
    if turns.contains_key(&session) {
        return Err(AppError::new("busy", "That conversation is already working."));
    }
    let cancel = Arc::new(AtomicBool::new(false));
    turns.insert(session, Turn { cancel: Arc::clone(&cancel), number });
    Ok(cancel)
}

fn spawn(app: &Arc<App>, session: i64, number: i64, cancel: Arc<AtomicBool>, folder: String, work: Work) -> Box<dyn FnOnce() + Send> {
    let app = Arc::clone(app);
    Box::new(move || {
        let a = Arc::clone(&app);
        let id = format!("{session}.{number}");
        let own = id.clone();
        let started = std::thread::Builder::new()
            .name("turn".to_string())
            .spawn(move || run_turn(&a, session, number, &cancel, folder, work));
        if let Err(e) = started {
            lock(&app.turns).remove(&session);
            let e = AppError::new("internal", format!("cannot start a thread: {e}"));
            app.event("turn.failed", json!({ "turn": own, "session": session, "error": e.json() }));
        }
    })
}

/// A turn that waits in the database, as something to start.
fn resume(app: &Arc<App>, r: Row) -> Option<Box<dyn FnOnce() + Send>> {
    let cancel = claim(app, r.session, r.turn).ok()?;
    let folder = r.folder.clone();
    Some(spawn(app, r.session, r.turn, cancel, folder, Work::Resume(r)))
}

fn run_turn(app: &Arc<App>, session: i64, number: i64, cancel: &Arc<AtomicBool>, folder: String, work: Work) {
    let mut s = (*app.settings()).clone();
    s.workdir = folder;
    let turn = format!("{session}.{number}");
    let mut start = json!({ "turn": turn, "session": session });
    if matches!(work, Work::Resume(_)) {
        start["resumed"] = json!(true);
    }
    app.event("turn.start", start);
    // However this ends, the conversation is free again before the app hears about it.
    let end = |name: &str, mut v: Value| {
        lock(&app.turns).remove(&session);
        app.turn_ended.notify_all();
        v["turn"] = json!(turn);
        v["session"] = json!(session);
        app.event(name, v);
    };
    let store = match app.store() {
        Ok(st) => st,
        Err(e) => return end("turn.failed", json!({ "error": e.json() })),
    };
    let key = match load_api_key(&s) {
        Ok(k) => k,
        Err(e) => {
            return end("turn.failed", json!({ "error": AppError::from_text(&e.0, "signed_out").json() }));
        }
    };
    hush_review(app, session);
    let client = app.client();
    let narrator = RefCell::new(Narrator::new(app, &store, &s, session, number, None));
    let before = RefCell::new(match &work {
        Work::Resume(r) => Some(r.clone()),
        Work::Say(_) => None,
    });
    let mut approve = |req: ApprovalRequest| {
        let choice = ask(app, &narrator, cancel, &before, req);
        if choice != Choice::Deny {
            narrator.borrow_mut().allowed = Some(json!({ "choice": choice.as_str(), "at": now_secs() }));
        }
        choice
    };
    let mut on_event = |kind: &str, text: &str| {
        if matches!(kind, "notice" | "guard") {
            narrator.borrow().notice(kind, text);
        }
    };
    let mut recover = |secs: f64, _: usize, _: usize, _: &str| pause_or_wake(cancel, secs);
    let mut observer = |ev: AgentEvent<'_>| narrator.borrow_mut().on(ev);
    let mut agent = Agent::new(&s, &key, &store, &client, session, &mut approve, &mut on_event);
    agent.cancel_flag = Some(Arc::clone(cancel));
    agent.autorecover = Some(&mut recover);
    agent.observer = Some(&mut observer);
    let (res, notes) = match work {
        Work::Resume(_) => (agent.resume_turn(), 0),
        Work::Say(m) => {
            let (n, note) = cron::peek_notes(&store);
            let api = match (m.api_text, note.is_empty()) {
                (a, true) => a,
                (Some(a), false) => Some(format!("{note}\n\n{a}")),
                (None, false) => Some(format!("{note}\n\n{}", m.text)),
            };
            (agent.run_turn(&m.text, api.as_deref(), m.steps, m.image), n)
        }
    };
    let (skills_due, memory_due) = (agent.review_due, agent.memory_review_due);
    let changes: Vec<String> = agent.memory_notes.iter().chain(&agent.note_changes).cloned().collect();
    let (tin, tout, cached) = agent.tokens;
    drop(agent);
    let steps = narrator.borrow().steps;
    if let Some(r) = before.borrow_mut().take() {
        // The answer no longer fitted what would have run, or the turn was already over.
        approvals::close(&store, &r.id, "stopped");
    }
    let tokens = json!({ "in": tin, "out": tout, "cached": cached });
    match res {
        Ok(reply) => {
            cron::consume_notes(&store, notes);
            let review = (skills_due || memory_due) && !app.quitting();
            let flag = Arc::new(AtomicBool::new(false));
            if review {
                lock(&app.reviews).insert(session, Arc::clone(&flag));
            }
            end("turn.done", json!({ "reply": reply, "steps": steps, "tokens": tokens, "changes": changes }));
            if review {
                let rr = review::run_until(&s, &key, &store, &client, session, false, skills_due, memory_due, Some(&flag));
                let mut reviews = lock(&app.reviews);
                if reviews.get(&session).is_some_and(|f| Arc::ptr_eq(f, &flag)) {
                    reviews.remove(&session);
                }
                drop(reviews);
                app.turn_ended.notify_all();
                if rr.has_news() && !app.quitting() {
                    let text = rr.summary().replace(" (/pending)", "");
                    app.event("notice", json!({ "session": session, "kind": "review", "text": text }));
                }
            }
        }
        Err(e) if e.kind == ErrorKind::Stopped || cancel.load(Ordering::Relaxed) => {
            end("turn.stopped", json!({ "steps": steps, "tokens": tokens }));
        }
        Err(e) => {
            end("turn.failed", json!({ "error": failure(&e, &s).json(), "steps": steps, "tokens": tokens }));
        }
    }
}

fn failure(e: &ProviderError, s: &Settings) -> AppError {
    AppError::from_provider(e, &host(s))
}

/// Ends a background review of this conversation, so that the owner's next message goes first.
fn hush_review(app: &App, session: i64) {
    let until = Instant::now() + Duration::from_secs(10);
    let mut turns = lock(&app.turns);
    loop {
        match lock(&app.reviews).get(&session) {
            Some(flag) => flag.store(true, Ordering::Relaxed),
            None => return,
        }
        if Instant::now() > until {
            return;
        }
        turns = app
            .turn_ended
            .wait_timeout(turns, Duration::from_millis(100))
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0;
    }
}

// ---- Requests ----

pub fn handle(app: &Arc<App>, store: &Store, method: &str, p: Value) -> Act {
    let res = match method {
        "chat.send" => return send(app, store, &p).unwrap_or_else(|e| Act::Now(Err(e))),
        "approval.answer" => return answer(app, store, &p).unwrap_or_else(|e| Act::Now(Err(e))),
        "chat.list" => list(store, &p),
        "chat.new" => new(store).map(|id| json!({ "session": id })),
        "chat.open" => open(app, store, &p),
        "chat.rename" => rename(store, &p),
        "chat.delete" => delete(app, store, &p),
        "chat.stop" => stop(app, &p),
        "approval.list" => Ok(json!({ "approvals": open_approvals(store) })),
        "grant.list" => Ok(grants(store)),
        "grant.revoke" => match p.get("id").and_then(Value::as_str) {
            Some(id) if revoke(store, id) => Ok(grants(store)),
            _ => Err(AppError::not_found("That permission isn't there any more.")),
        },
        "grant.clear" => {
            store.revoke_tool(None);
            store
                .db
                .execute("DELETE FROM skill_grants", [])
                .map(|_| grants(store))
                .map_err(db_error)
        }
        "shell.folder" => need(&p, "path").and_then(|f| app.set_folder(f)),
        "shell.history" => Ok(history(store, count(&p, "limit", 50, COMMANDS_KEPT))),
        _ => return super::unknown(method),
    };
    Act::Now(res)
}

/// A new conversation. One that the app made and never used is as good as new.
fn new(store: &Store) -> Result<i64, AppError> {
    let unused = store
        .meta("app_unused_session")
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|id| store.session_exists(*id) && store.last_turn(*id).is_ok_and(|t| t == 0));
    if let Some(id) = unused {
        return Ok(id);
    }
    let id = store.new_session().map_err(db_error)?;
    let _ = store.set_meta("app_unused_session", &id.to_string());
    Ok(id)
}

/// The conversation to show first: the owner's latest, or a new one.
pub fn first_session(store: &Store) -> Option<i64> {
    store
        .db
        .query_row(
            "SELECT id FROM sessions WHERE origin = '' AND guest = 0 ORDER BY updated DESC, id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .ok()
        .or_else(|| new(store).ok())
}

/// A conversation of the owner's. Guests on Telegram have their own, which stay theirs.
fn own_session(store: &Store, id: i64) -> Result<crate::store::SessionInfo, AppError> {
    store
        .session_info(id)
        .filter(|i| !i.guest)
        .ok_or_else(|| AppError::not_found("That conversation doesn't exist."))
}

fn list(store: &Store, p: &Value) -> Reply {
    let limit = count(p, "limit", 50, 500);
    let query = maybe(p, "query").unwrap_or("");
    let like = format!("%{}%", query.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
    // Where the words were said, best match first; the title alone needs no excerpt.
    let mut said: std::collections::HashMap<i64, String> = std::collections::HashMap::new();
    if !query.is_empty() && store.fts {
        let words: Vec<String> = query
            .split_whitespace()
            .map(|w| format!("\"{}\"*", w.replace('"', "\"\"")))
            .collect();
        if let Ok(mut st) = store.db.prepare(
            "SELECT m.session_id, snippet(messages_fts, 0, '', '', '...', 12)
             FROM messages_fts JOIN messages m ON m.id = messages_fts.rowid
             WHERE messages_fts MATCH ? ORDER BY messages_fts.rank LIMIT 1000",
        ) {
            if let Ok(rows) = st.query_map([words.join(" ")], |r| Ok((r.get(0)?, r.get(1)?))) {
                for (id, text) in rows.filter_map(Result::ok) {
                    said.entry(id).or_insert(text);
                }
            }
        }
    }
    let hits = json!(said.keys().collect::<Vec<_>>()).to_string();
    let mut st = store
        .db
        .prepare(
            "SELECT s.id, s.title, s.updated, s.origin,
                    (SELECT COUNT(*) FROM messages m WHERE m.session_id = s.id AND m.copied = 0) AS n
             FROM sessions s
             WHERE s.guest = 0 AND n > 0
               AND (?1 = '' OR s.title LIKE ?2 ESCAPE '\\' OR s.id IN (SELECT value FROM json_each(?3)))
             ORDER BY s.updated DESC, s.id DESC LIMIT ?4",
        )
        .map_err(db_error)?;
    let rows = st
        .query_map(params![query, like, hits, limit], |r| {
            let id: i64 = r.get(0)?;
            let mut v = json!({
                "id": id, "title": r.get::<_, String>(1)?, "updated": r.get::<_, f64>(2)?,
                "origin": r.get::<_, String>(3)?, "messages": r.get::<_, i64>(4)?,
            });
            if let Some(text) = said.get(&id) {
                v["snippet"] = json!(view::one_line(&text.replace('\n', " ")));
            }
            Ok(v)
        })
        .map_err(db_error)?
        .filter_map(Result::ok)
        .collect::<Vec<_>>();
    Ok(json!({ "sessions": rows }))
}

fn open(app: &App, store: &Store, p: &Value) -> Reply {
    let id = session_of(p)?;
    let info = own_session(store, id)?;
    let turns = count(p, "limit", 30, 500) as usize;
    let before = p.get("before").and_then(Value::as_i64).or_else(|| {
        maybe(p, "before").and_then(|t| t.rsplit('.').next()?.parse().ok())
    });
    let (mut items, more) = view::items(store, id, turns, before);
    let running = lock(&app.turns).get(&id).map(|t| format!("{id}.{}", t.number));
    let waiting: Vec<String> = approvals::in_state(store, "pending").iter().map(Row::step_id).collect();
    for i in items.iter_mut().filter(|i| i["status"] == "open") {
        i["status"] = json!(if waiting.iter().any(|w| i["step"] == **w) {
            "waiting"
        } else if running.as_ref().is_some_and(|r| i["turn"] == **r) {
            "running"
        } else {
            "not_run"
        });
    }
    let answers: std::collections::HashMap<String, String> = ["used", "denied"]
        .iter()
        .flat_map(|st| approvals::in_state(store, st))
        .filter(|r| r.session == id)
        .map(|r| (r.step_id(), r.choice))
        .collect();
    for i in items.iter_mut().filter(|i| i["kind"] == "step") {
        if let Some(choice) = i["step"].as_str().and_then(|s| answers.get(s)) {
            i["approval"] = json!({ "choice": choice });
        }
    }
    Ok(json!({
        "session": id, "title": info.title, "summarized": store.archived_count(id) > 0,
        "running": running, "items": items, "more": more,
    }))
}

fn rename(store: &Store, p: &Value) -> Reply {
    let id = session_of(p)?;
    own_session(store, id)?;
    let title = view::clip(&view::one_line(need(p, "title")?), 120);
    store
        .db
        .execute("UPDATE sessions SET title = ? WHERE id = ?", params![title, id])
        .map_err(db_error)?;
    Ok(json!({ "session": id, "title": title }))
}

fn delete(app: &App, store: &Store, p: &Value) -> Reply {
    let id = session_of(p)?;
    own_session(store, id)?;
    let turns = lock(&app.turns);
    if turns.contains_key(&id) {
        return Err(AppError::new("busy", "Stop that conversation before deleting it."));
    }
    for r in approvals::in_state(store, "pending").iter().filter(|r| r.session == id) {
        if approvals::close(store, &r.id, "stopped") {
            closed_event(app, r, "stopped", "");
        }
    }
    if let Some(f) = lock(&app.reviews).get(&id) {
        f.store(true, Ordering::Relaxed);
    }
    for table in ["app_approvals", "app_commands"] {
        let _ = store.db.execute(&format!("DELETE FROM {table} WHERE session_id = ?"), [id]);
    }
    store.delete_session(id).map_err(db_error)?;
    Ok(json!({ "session": id }))
}

fn stop(app: &App, p: &Value) -> Reply {
    let id = session_of(p)?;
    let stopping = lock(&app.turns).get(&id).map(|t| t.cancel.store(true, Ordering::Relaxed)).is_some();
    app.bell.ring();
    Ok(json!({ "stopping": stopping }))
}

fn send(app: &Arc<App>, store: &Store, p: &Value) -> Result<Act, AppError> {
    let session = session_of(p)?;
    own_session(store, session)?;
    let s = app.settings();
    load_api_key(&s).map_err(|e| AppError::from_text(&e.0, "signed_out"))?;
    if let Some((free, _)) = base::space(&s.data_dir) {
        if free < NEEDED_TO_CHAT {
            return Err(AppError::new("phone_full", "This device is out of space, so nothing could be saved.")
                .with("needed", json!(NEEDED_TO_CHAT))
                .with("free", json!(free)));
        }
    }
    let image = match p.get("image").filter(|v| !v.is_null()) {
        Some(i) => Some(read_image(Path::new(need(i, "path")?))?),
        None => None,
    };
    let text = match maybe(p, "text") {
        Some(t) => t.trim().to_string(),
        None if image.is_some() => "Look at this picture.".to_string(),
        None => return Err(AppError::bad("text is missing")),
    };
    let mut api_text = None;
    let mut steps = None;
    if let Some(rest) = text.strip_prefix("/learn").filter(|r| r.is_empty() || r.starts_with(char::is_whitespace)) {
        if s.is_local() {
            return Err(AppError::new("unsupported", learn::LOCAL_REFUSAL));
        }
        api_text = Some(learn::build_prompt(&s, rest.trim()));
        steps = Some(LEARN_STEPS);
    }
    if let Some(t) = p.get("terminal").filter(|v| !v.is_null()) {
        let screen = t.get("text").and_then(Value::as_str).unwrap_or("");
        let folder = lock(&app.folder).clone();
        let folder = t.get("folder").and_then(Value::as_str).unwrap_or(&folder);
        let said = api_text.as_deref().unwrap_or(&text);
        api_text = Some(format!("{}\n\n{said}", view::screen_block(screen, folder)));
    }
    let number = store.last_turn(session).map_err(db_error)? + 1;
    let cancel = claim(app, session, number)?;
    // The owner moved on, so a step that still waited for a yes from before a restart won't run.
    for r in approvals::in_state(store, "pending").iter().filter(|r| r.session == session) {
        if approvals::close(store, &r.id, "stopped") {
            closed_event(app, r, "stopped", "");
        }
    }
    let folder = lock(&app.folder).clone();
    let work = Work::Say(Message { text, api_text, steps, image });
    Ok(Act::Then(
        json!({ "turn": format!("{session}.{number}"), "session": session }),
        spawn(app, session, number, cancel, folder, work),
    ))
}

fn read_image(path: &Path) -> Result<String, AppError> {
    let gone = |e: std::io::Error| AppError::not_found(format!("cannot open the picture: {e}"));
    let f = std::fs::File::open(path).map_err(gone)?;
    if !f.metadata().map_err(gone)?.is_file() {
        return Err(AppError::bad("The picture isn't a file."));
    }
    let mut raw = Vec::new();
    f.take(IMAGE_MAX + 1).read_to_end(&mut raw).map_err(gone)?;
    if raw.len() as u64 > IMAGE_MAX {
        return Err(AppError::bad("The picture is larger than 10 MiB."));
    }
    let mime = match raw.as_slice() {
        [0xff, 0xd8, 0xff, ..] => "image/jpeg",
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
        _ => return Err(AppError::bad("The picture must be a JPEG, PNG, WebP or GIF.")),
    };
    let mut url = format!("data:{mime};base64,");
    base64::engine::general_purpose::STANDARD.encode_string(&raw, &mut url);
    Ok(url)
}

fn answer(app: &Arc<App>, store: &Store, p: &Value) -> Result<Act, AppError> {
    let id = need(p, "id")?;
    let choice = match need(p, "choice")? {
        "once" => Choice::Once,
        "session" => Choice::Session,
        "always" => Choice::Always,
        "deny" => Choice::Deny,
        _ => return Err(AppError::bad("choice must be once, session, always or deny")),
    };
    let row = approvals::get(store, id).ok_or_else(|| AppError::not_found("There is no such approval."))?;
    let late = |state: &str| match state {
        "expired" => AppError::new("expired", "That question ran out before it was answered."),
        _ => AppError::new("already_answered", "That question was already answered.")
            .with("outcome", json!(approvals::outcome_of(state))),
    };
    if row.state != "pending" {
        return Err(late(&row.state));
    }
    if !row.offers(choice) {
        return Err(AppError::bad("That choice wasn't offered."));
    }
    if !approvals::settle(store, id, choice) {
        let state = approvals::get(store, id).map_or_else(|| "stopped".to_string(), |r| r.state);
        return Err(late(if state == "pending" { "expired" } else { &state }));
    }
    let row = approvals::get(store, id).unwrap_or(row);
    let told = json!({ "outcome": approvals::outcome_of(&row.state), "turn": row.turn_id() });
    // A turn of this process waits on the bell. One from before a restart has to be picked up.
    let live = lock(&app.turns).get(&row.session).is_some_and(|t| t.number == row.turn);
    if live {
        app.bell.ring();
        return Ok(Act::Now(Ok(told)));
    }
    let a = Arc::clone(app);
    let closing = row.clone();
    let go = resume(app, row);
    Ok(Act::Then(
        told,
        Box::new(move || {
            closed_event(&a, &closing, &closing.state, &closing.choice);
            if let Some(go) = go {
                go();
            }
        }),
    ))
}

fn grants(store: &Store) -> Value {
    let mut out: Vec<Value> = store
        .tool_grants()
        .into_iter()
        .map(|g| {
            let (scope, what) = if g.action_key == "*" {
                ("session", "Risky tools in this conversation".to_string())
            } else {
                ("always", view::title(&g.tool, &Value::Null))
            };
            json!({ "id": format!("t{}", g.id), "scope": scope, "tool": g.tool, "text": what,
                "session": if g.session_id == 0 { Value::Null } else { json!(g.session_id) } })
        })
        .collect();
    if let Ok(mut st) = store.db.prepare("SELECT skill, session_id FROM skill_grants ORDER BY skill, session_id") {
        if let Ok(rows) = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))) {
            out.extend(rows.filter_map(Result::ok).map(|(skill, sid)| {
                let text = if skill == "*" {
                    "Skill changes in this conversation".to_string()
                } else {
                    format!("Changes to the skill {skill}")
                };
                json!({ "id": format!("s{sid}:{skill}"), "scope": if sid == 0 { "always" } else { "session" },
                    "tool": "skill_manage", "text": text, "session": if sid == 0 { Value::Null } else { json!(sid) } })
            }));
        }
    }
    json!({ "grants": out })
}

fn revoke(store: &Store, id: &str) -> bool {
    if let Some(n) = id.strip_prefix('t').and_then(|n| n.parse::<i64>().ok()) {
        return store.revoke_tool(Some(n)) > 0;
    }
    let Some((sid, skill)) = id.strip_prefix('s').and_then(|r| r.split_once(':')) else {
        return false;
    };
    store
        .db
        .execute("DELETE FROM skill_grants WHERE skill = ? AND session_id = ?", params![skill, sid.parse::<i64>().unwrap_or(-1)])
        .is_ok_and(|n| n > 0)
}

fn history(store: &Store, limit: i64) -> Value {
    let mut out: Vec<Value> = Vec::new();
    if let Ok(mut st) = store.db.prepare(
        "SELECT step, session_id, job, command, folder, started, ended, exit_code, status, output, approval
         FROM app_commands ORDER BY id DESC LIMIT ?",
    ) {
        if let Ok(rows) = st.query_map([limit], |r| {
            let job: Option<String> = r.get(2)?;
            let mut v = json!({
                "step": r.get::<_, String>(0)?, "session": r.get::<_, i64>(1)?,
                "by": if job.is_some() { "job" } else { "chelus" },
                "command": r.get::<_, String>(3)?, "folder": r.get::<_, String>(4)?,
                "started": r.get::<_, f64>(5)?, "ended": r.get::<_, Option<f64>>(6)?,
                "exit_code": r.get::<_, Option<i64>>(7)?, "status": r.get::<_, String>(8)?,
                "output": r.get::<_, String>(9)?,
            });
            if let Some(j) = job {
                v["job"] = json!(j);
            }
            if let Some(a) = r.get::<_, Option<String>>(10)?.and_then(|a| serde_json::from_str::<Value>(&a).ok()) {
                v["approval"] = a;
            }
            Ok(v)
        }) {
            out = rows.filter_map(Result::ok).collect();
        }
    }
    out.reverse();
    json!({ "commands": out })
}
