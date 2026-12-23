use std::collections::{HashMap, HashSet};
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use chrono::Local;
use serde_json::{json, Value};

use crate::approval::{ApprovalRequest, Choice};
use crate::compaction;
use crate::config::Settings;
use crate::guardrails::{canonical_args, Guard};
use crate::memory;
use crate::notes;
use crate::personas::{DEFAULT_PERSONA, LOCAL_PERSONA};
use crate::provider::{jittered_backoff, ErrorKind, ProviderClient, ProviderError, LONG_WAIT_S};
use crate::repetition::is_repetition_dominated;
use crate::skills;
use crate::spill;
use crate::stream::{stopped, Delta, Live};
use crate::store::{history_chars, now_secs, recent_window, Store, LEASE_TTL_S};
use crate::tools::{self, ToolCtx};

pub const LEARN_STEPS: usize = 16;
pub const TRUNCATED_TOOL_RETRIES: usize = 4;
pub const MAX_CONTINUATIONS: usize = 4;

const LADDER_BASE_S: f64 = 15.0;
const LADDER_CAP_S: f64 = 60.0;
const LADDER_JITTER: f64 = 0.2;
const LADDER_RETRY_AFTER_CAP_S: f64 = 120.0;

const CONTINUE_NUDGE: &str = "[System: Your previous response was truncated by the output length limit. Continue exactly where you left off. Do not restart or repeat prior text. Finish the answer directly.]";
const EMPTY_AFTER_TOOLS_NUDGE: &str = "You just executed tool calls but returned an empty response. Please process the tool results above and continue with the task.";
const SUMMARY_REQUEST: &str = "You've reached the maximum number of tool-calling iterations allowed. Please provide a final response summarizing what you've found and accomplished so far, without calling any more tools.";
const TRUNCATED_FINAL: &str = "The model's reply was cut off before it finished (it hit its output length limit), so I didn't run the incomplete action. Send `continue`, ask for the work in smaller steps, or raise max_tokens in config.toml.";
const REPETITION_FINAL: &str = "The model's reply got stuck repeating itself, so I dropped it. Send `continue` to try again, or rephrase the request.";
const CEILING_NO_TEXT: &str = "The model hit its output length limit on every continuation attempt without producing any text. Raise max_tokens in config.toml, or ask for less at once.";
const EMPTY_SUMMARY: &str = "I reached the step limit and couldn't generate a summary.";
const CRASH_RESULT: &str = "no result recorded: Chelus stopped in the middle of this turn, so this call may or may not have run. Check before relying on it.";
const MAY_HAVE_RUN: &str = ". Some actions may already have run; check their effects before resending";

/// Set once when Chelus runs inside its Android app.
pub static IN_APP: AtomicBool = AtomicBool::new(false);

pub fn load_persona(s: &Settings) -> String {
    let path = if s.is_local() {
        s.persona_local_path()
    } else {
        s.persona_path()
    };
    // Audit fix: fall back to built-in persona if override file is empty/whitespace.
    if let Ok(text) = fs::read_to_string(&path) {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if s.is_local() {
        LOCAL_PERSONA.trim().to_string()
    } else {
        DEFAULT_PERSONA.trim().to_string()
    }
}

pub fn disabled_tools(s: &Settings, store: &Store, extra: &[String]) -> Vec<String> {
    if s.is_local() {
        return tools::all_tool_specs()
            .iter()
            .filter(|t| !tools::LOCAL_TOOLS.contains(&t.name))
            .map(|t| t.name.to_string())
            .collect();
    }
    let mut off: Vec<String> = extra.to_vec();
    if !s.memory {
        off.push("memory".to_string());
    }
    if !s.session_search || !store.fts {
        off.push("session_search".to_string());
    }
    if !s.web {
        off.push("web_fetch".to_string());
        off.push("web_search".to_string());
    }
    if !s.notes {
        for n in notes::TOOL_NAMES {
            off.push((*n).to_string());
        }
    }
    off
}

pub fn system_prompt(
    s: &Settings,
    guest: bool,
    skills_index: Option<&str>,
    memory_snapshot: Option<&str>,
    search: bool,
    notes_shape: Option<&str>,
) -> String {
    if s.is_local() {
        return local_prompt(s, guest);
    }
    let names = tools::available(guest, &[]);
    let risky: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| tools::find_spec(n).is_some_and(|sp| sp.risky))
        .collect();
    let arch = std::env::consts::ARCH;
    let place = if IN_APP.load(Ordering::Relaxed) {
        "live in the Chelus app on an Android phone, on a small Linux base where pkg and apt work"
    } else {
        "run inside Termux on a small Android phone"
    };
    let mut prompt = format!(
        "{}\n\n## Where you are\n\
         You {place} ({arch}, Chelus Rust {}). \
         Your tools act on this phone. Working directory: {}. \
         Each user message ends with the local time it was sent.\n\
         The owner must approve {} before they run; a denial is final for that call, so don't retry it. \
         Fill in `purpose` plainly: the owner decides from it on a small screen. \
         You get at most {} model steps per message. Tool output is cut off after {} characters{}. \
         Keep replies short: the owner may be reading on a phone.",
        load_persona(s),
        crate::config::VERSION,
        s.workdir,
        risky.join(", "),
        s.max_iterations,
        s.tool_output_chars,
        if guest {
            ""
        } else {
            "; the footer of long output says how to read the rest with read_file"
        }
    );
    if guest {
        prompt.push_str("\n\nYou are talking with a guest the owner invited, not the owner. Risky tools are off for guests, and you have no skills or memory in this conversation.");
        return prompt;
    }
    if let Some(si) = skills_index {
        prompt.push_str("\n\n");
        prompt.push_str(&skills::prompt_section(si));
    }
    let recall = memory::prompt_section(
        if s.memory { memory_snapshot } else { None },
        search,
        s.notes,
    );
    if !recall.is_empty() {
        prompt.push_str("\n\n");
        prompt.push_str(&recall);
    }
    let kept = notes::prompt_section(if s.notes { notes_shape } else { None });
    if !kept.is_empty() {
        prompt.push_str("\n\n");
        prompt.push_str(&kept);
    }
    prompt
}

pub fn local_prompt(s: &Settings, guest: bool) -> String {
    let mut prompt = load_persona(s);
    if guest {
        prompt.push_str("\nYou are talking with a guest the owner invited, not the owner. Risky tools are off for guests.");
    } else {
        prompt.push_str("\nThe owner approves write_file and run_shell before they run. If the owner says no, do not try again.");
    }
    prompt
}

pub fn conversation_prompt(s: &Settings, store: &Store, session_id: i64) -> String {
    let si = store.session_str(session_id, "skills_index").unwrap_or_default();
    let ms = store.session_str(session_id, "memory_snapshot").unwrap_or_default();
    let ns = store.session_str(session_id, "notes_shape").unwrap_or_default();
    let has_search = s.session_search && store.fts;
    system_prompt(s, false, Some(&si), Some(&ms), has_search, Some(&ns))
}

pub fn stamp_user_message(text: &str, api_text: Option<&str>) -> Value {
    let sent = Local::now().format("%Y-%m-%d %H:%M %Z").to_string();
    let body = api_text.unwrap_or(text);
    json!({
        "role": "user",
        "content": text,
        "api_content": format!("{body}\n\n[sent {sent}]"),
    })
}

fn clip(text: &str, limit: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= limit {
        text.to_string()
    } else {
        format!(
            "{}\n... [cut off: {} more characters]",
            chars[..limit].iter().collect::<String>(),
            chars.len() - limit
        )
    }
}

fn join_parts(parts: &[String]) -> String {
    let mut joined = String::new();
    for part in parts {
        if !joined.is_empty()
            && !part.is_empty()
            && !joined.chars().last().is_some_and(char::is_whitespace)
            && !part.chars().next().is_some_and(char::is_whitespace)
        {
            joined.push('\n');
        }
        joined.push_str(part);
    }
    joined
}

fn tool_row(call: &Value, content: &str) -> Value {
    let id = call.get("id").and_then(Value::as_str).unwrap_or("");
    json!({ "role": "tool", "tool_call_id": id, "content": content })
}

fn unanswered_calls(rows: &[Value]) -> Vec<Value> {
    let Some(idx) = rows.iter().rposition(|m| {
        m.get("role").and_then(Value::as_str) == Some("assistant")
            && m.get("tool_calls")
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty())
    }) else {
        return Vec::new();
    };
    let answered: HashSet<&str> = rows[idx + 1..]
        .iter()
        .filter(|m| m.get("role").and_then(Value::as_str) == Some("tool"))
        .filter_map(|m| m.get("tool_call_id").and_then(Value::as_str))
        .collect();
    rows[idx]
        .get("tool_calls")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter(|c| !answered.contains(c.get("id").and_then(Value::as_str).unwrap_or("")))
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

pub fn dedupe_calls(calls: &[Value]) -> Vec<Value> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for call in calls {
        let fn_obj = call.get("function");
        let name = fn_obj
            .and_then(|f| f.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let raw = fn_obj
            .and_then(|f| f.get("arguments"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let key = serde_json::from_str::<Value>(if raw.is_empty() { "{}" } else { raw })
            .map(|v| canonical_args(&v))
            .unwrap_or_else(|_| raw.to_string());
        if seen.insert((name.to_string(), key)) {
            out.push(call.clone());
        }
    }
    out
}

pub fn dispatch_tool(s: &Settings, name: &str, args: &Value, ctx: &mut ToolCtx<'_>) -> (String, bool) {
    let res = match name {
        "list_dir" => tools::handle_list_dir(s, args, ctx),
        "read_file" => tools::handle_read_file(s, args, ctx),
        "write_file" => tools::handle_write_file(s, args, ctx),
        "edit_file" => tools::edit::handle(s, args, ctx),
        "search_files" => tools::search::handle(s, args, ctx),
        "run_shell" => tools::handle_run_shell(s, args, ctx),
        "shell_jobs" => tools::handle_shell_jobs(s, args, ctx),
        "battery_status" => tools::handle_battery_status(s),
        "web_fetch" => tools::web::handle_fetch(s, args, ctx),
        "web_search" => tools::web::handle_search(s, args, ctx),
        "skills_list" => skills::tools::handle_list(s, args, ctx),
        "skill_view" => skills::tools::handle_view(s, args, ctx),
        "skill_manage" => skills::tools::handle_manage(s, args, ctx),
        "memory" => memory::handle(s, args, ctx),
        "session_search" => crate::session_search::handle(args, ctx),
        "notes_search" => notes::handle_search(s, args, ctx),
        "note_read" => notes::handle_read(s, args, ctx),
        "note_write" => notes::handle_write(s, args, ctx),
        "note_edit" => notes::handle_edit(s, args, ctx),
        "note_move" => notes::handle_move(s, args, ctx),
        "note_trash" => notes::handle_trash(s, args, ctx),
        "cron" => crate::cron::tool::handle(s, args, ctx),
        _ => Err(tools::ToolError(format!("no tool named '{name}'"))),
    };
    if name == "run_shell" {
        return shell_result(res);
    }
    match res {
        Ok(out) => {
            let failed = out.starts_with("denied:");
            (out, failed)
        }
        Err(e) => (format!("error: {}", e.0), true),
    }
}

fn shell_result(res: Result<String, tools::ToolError>) -> (String, bool) {
    match res {
        Ok(out) => {
            let failed = !out.starts_with("exit code 0") && !out.starts_with("started background job");
            (out, failed)
        }
        Err(e) => (format!("error: {}", e.0), true),
    }
}

/// What a turn is doing, for a front end that shows it live. Steps and parts count from 1 within
/// the turn.
pub enum AgentEvent<'a> {
    Text { part: usize, text: &'a str },
    Thinking { part: usize, text: &'a str },
    /// The text of this part is starting over.
    Reset { part: usize },
    PartEnd { part: usize, last: bool },
    /// The model asked for this; it may still need a yes.
    Proposed { step: usize, tool: &'a str, args: &'a Value },
    /// It is running now.
    StepStart { step: usize, tool: &'a str, args: &'a Value },
    StepOutput { step: usize, text: &'a str },
    StepEnd { step: usize, tool: &'a str, out: &'a str, failed: bool, seconds: f64 },
    /// The model can't be reached; trying again after `secs`.
    Waiting { attempt: usize, of: usize, secs: f64, error: &'a ProviderError },
}

/// Joins characters that were cut in half between two reads.
#[derive(Default)]
pub(crate) struct Utf8Joiner {
    rest: Vec<u8>,
}

impl Utf8Joiner {
    pub(crate) fn feed(&mut self, bytes: &[u8]) -> String {
        self.rest.extend_from_slice(bytes);
        let mut out = String::new();
        loop {
            match std::str::from_utf8(&self.rest) {
                Ok(s) => {
                    out.push_str(s);
                    self.rest.clear();
                    return out;
                }
                Err(e) => {
                    let good = e.valid_up_to();
                    out.push_str(&String::from_utf8_lossy(&self.rest[..good]));
                    match e.error_len() {
                        Some(n) => {
                            out.push('\u{fffd}');
                            self.rest.drain(..good + n);
                        }
                        None => {
                            self.rest.drain(..good);
                            return out;
                        }
                    }
                }
            }
        }
    }
}

pub struct Agent<'a> {
    pub s: &'a Settings,
    pub api_key: &'a str,
    pub store: &'a Store,
    pub client: &'a ProviderClient,
    pub session_id: i64,
    pub approve: &'a mut dyn FnMut(ApprovalRequest) -> Choice,
    pub on_event: &'a mut dyn FnMut(&str, &str),
    pub autorecover: Option<&'a mut dyn FnMut(f64, usize, usize, &str) -> bool>,
    pub cancel_flag: Option<Arc<AtomicBool>>,
    /// Set together with `cancel_flag` to stream the turn and stop it at any moment.
    pub observer: Option<&'a mut dyn FnMut(AgentEvent<'_>)>,
    /// Tokens this turn used: in, out, and how many of the first came from the cache.
    pub tokens: (i64, i64, i64),
    pub hard_stop: bool,
    pub guest: bool,
    pub actor: String,
    pub reusable_approvals: bool,
    pub disabled_extra: Vec<String>,
    pub tool_names: Vec<&'static str>,
    pub system: String,
    pub tools_ok: Vec<String>,
    pub tools_started: Vec<String>,
    pub viewed: HashSet<(String, String)>,
    pub staged: Vec<String>,
    pub review_due: bool,
    pub memory_review_due: bool,
    pub memory_failures: usize,
    pub memory_notes: Vec<String>,
    pub note_changes: Vec<String>,
    pub edit_misses: HashMap<String, usize>,
    step_limit: usize,
    turn_no: Option<i64>,
    lease: Option<String>,
    recoveries: usize,
    compacted: bool,
    image_data_url: Option<String>,
    image_api_content: Option<String>,
    part: usize,
    step: usize,
    unsaid: String,
}

impl<'a> Agent<'a> {
    pub fn new(
        s: &'a Settings,
        api_key: &'a str,
        store: &'a Store,
        client: &'a ProviderClient,
        session_id: i64,
        approve: &'a mut dyn FnMut(ApprovalRequest) -> Choice,
        on_event: &'a mut dyn FnMut(&str, &str),
    ) -> Self {
        let disabled = disabled_tools(s, store, &[]);
        let tool_names = tools::available(false, &disabled);
        Self {
            s,
            api_key,
            store,
            client,
            session_id,
            approve,
            on_event,
            autorecover: None,
            cancel_flag: None,
            observer: None,
            tokens: (0, 0, 0),
            hard_stop: false,
            guest: false,
            actor: "foreground".to_string(),
            reusable_approvals: true,
            disabled_extra: Vec::new(),
            tool_names,
            system: system_prompt(s, false, Some(""), None, false, None),
            tools_ok: Vec::new(),
            tools_started: Vec::new(),
            viewed: HashSet::new(),
            staged: Vec::new(),
            review_due: false,
            memory_review_due: false,
            memory_failures: 0,
            memory_notes: Vec::new(),
            note_changes: Vec::new(),
            edit_misses: HashMap::new(),
            step_limit: s.max_iterations.max(1) as usize,
            turn_no: None,
            lease: None,
            recoveries: 0,
            compacted: false,
            image_data_url: None,
            image_api_content: None,
            part: 0,
            step: 0,
            unsaid: String::new(),
        }
    }

    pub fn refresh_tools(&mut self) {
        let disabled = disabled_tools(self.s, self.store, &self.disabled_extra);
        self.tool_names = tools::available(self.guest, &disabled);
    }

    fn reviews_enabled(&self) -> bool {
        !self.guest
            && self.actor == "foreground"
            && self.s.review_interval > 0
            && !self.s.is_local()
    }

    fn is_cancelled(&self) -> bool {
        self.cancel_flag
            .as_ref()
            .is_some_and(|f| f.load(Ordering::Relaxed))
    }

    fn observe(&mut self, ev: AgentEvent<'_>) {
        if let Some(o) = self.observer.as_mut() {
            o(ev);
        }
    }

    fn begin(&mut self, step_limit: Option<usize>) -> Result<String, ProviderError> {
        self.refresh_tools();
        self.tools_ok.clear();
        self.tools_started.clear();
        self.turn_no = None;
        self.recoveries = 0;
        self.review_due = false;
        self.memory_review_due = false;
        self.memory_failures = 0;
        self.memory_notes.clear();
        self.note_changes.clear();
        self.image_data_url = None;
        self.image_api_content = None;
        self.tokens = (0, 0, 0);
        self.part = 0;
        self.step = 0;
        self.unsaid.clear();
        self.step_limit = step_limit
            .unwrap_or(0)
            .max(self.s.max_iterations.max(1) as usize);

        let holder = format!("pid={}:{:06x}", std::process::id(), rand::random::<u32>() & 0xffffff);
        self.store
            .acquire_lease(self.session_id, &holder, LEASE_TTL_S)
            .map_err(|e| ProviderError::permanent(e.0).of(ErrorKind::Busy))?;
        self.lease = Some(holder.clone());
        Ok(holder)
    }

    fn finish(
        &mut self,
        result: Result<String, ProviderError>,
        turn: &mut Vec<Value>,
        user_msg: &Value,
        holder: &str,
    ) -> Result<String, ProviderError> {
        if let Err(ref e) = result {
            let why = if self.is_cancelled() {
                "cancelled by the owner (Ctrl-C)".to_string()
            } else {
                format!("failed: {}", e.message)
            };
            self.close_turn(turn, user_msg, &why);
        }
        self.image_data_url = None;
        self.image_api_content = None;
        self.lease = None;
        self.store.release_lease(self.session_id, holder);
        result
    }

    /// Picks up a turn that ended while a step still waited for the owner: runs the calls that
    /// have no result yet, then carries on. Errors if the conversation has moved on since.
    pub fn resume_turn(&mut self) -> Result<String, ProviderError> {
        let holder = self.begin(None)?;
        let rows = self.store.messages(self.session_id).unwrap_or_default();
        let start = rows
            .iter()
            .rposition(|m| m.get("role").and_then(Value::as_str) == Some("user"));
        let waiting = start.map(|i| unanswered_calls(&rows[i..])).unwrap_or_default();
        let last_role = rows.last().and_then(|m| m.get("role")).and_then(Value::as_str);
        let open = matches!(last_role, Some("tool"))
            || rows.last().is_some_and(|m| m.get("tool_calls").is_some());
        let (Some(start), false, true) = (start, waiting.is_empty(), open) else {
            self.lease = None;
            self.store.release_lease(self.session_id, &holder);
            return Err(ProviderError::permanent("that turn is already over"));
        };
        let history = rows[..start].to_vec();
        let mut turn = rows[start..].to_vec();
        let mut user_msg = turn[0].clone();
        self.turn_no = Some(self.store.last_turn(self.session_id).unwrap_or(0));
        self.step = turn
            .iter()
            .filter_map(|m| m.get("tool_calls").and_then(Value::as_array))
            .map(Vec::len)
            .sum::<usize>()
            - waiting.len();
        let result = (|| {
            self.prepare_prompt(&mut user_msg, false);
            turn[0] = user_msg.clone();
            let reply = self.run_loop(&history, &mut turn, waiting)?;
            self.check_review_due();
            self.check_memory_review_due();
            Ok(reply)
        })();
        self.finish(result, &mut turn, &user_msg, &holder)
    }

    pub fn run_turn(
        &mut self,
        user_text: &str,
        api_text: Option<&str>,
        step_limit: Option<usize>,
        image_data_url: Option<String>,
    ) -> Result<String, ProviderError> {
        let mut user_msg = stamp_user_message(user_text, api_text);
        let holder = self.begin(step_limit)?;

        let mut turn: Vec<Value> = Vec::new();
        let result = (|| -> Result<String, ProviderError> {
            let raw_hist = self
                .store
                .messages(self.session_id)
                .map_err(|e| ProviderError::permanent(format!("database error: {e}")))?;
            let hist = self.close_open_turn(raw_hist);
            self.compacted = false;
            let hist = self.maybe_compact(hist, &user_msg);
            self.prepare_prompt(&mut user_msg, self.compacted);
            if let Some(url) = image_data_url {
                self.image_data_url = Some(url);
                self.image_api_content = user_msg
                    .get("api_content")
                    .and_then(Value::as_str)
                    .map(str::to_string);
            }
            self.turn_no = Some(self.store.last_turn(self.session_id).unwrap_or(0) + 1);
            self.add_row(&mut turn, user_msg.clone());
            let reply = self.run_loop(&hist, &mut turn, Vec::new())?;
            self.check_review_due();
            self.check_memory_review_due();
            Ok(reply)
        })();

        self.finish(result, &mut turn, &user_msg, &holder)
    }

    fn add_row(&mut self, turn: &mut Vec<Value>, row: Value) {
        let is_scaffold = row.get("_scaffold").and_then(Value::as_bool).unwrap_or(false);
        turn.push(row.clone());
        if !is_scaffold {
            if let Some(tno) = self.turn_no {
                let _ = self.store.append(self.session_id, tno, &[row]);
            }
        }
    }

    fn close_turn(&mut self, turn: &mut Vec<Value>, user_msg: &Value, why: &str) {
        if self.turn_no.is_none() {
            self.turn_no = Some(self.store.last_turn(self.session_id).unwrap_or(0) + 1);
        }
        let saved: Vec<Value> = turn
            .iter()
            .filter(|m| !m.get("_scaffold").and_then(Value::as_bool).unwrap_or(false))
            .cloned()
            .collect();
        if saved.is_empty() {
            self.add_row(turn, user_msg.clone());
        }
        for call in unanswered_calls(&saved) {
            self.add_row(
                turn,
                tool_row(&call, &format!("not run: the turn ended first ({why})")),
            );
        }
        let mut note = format!("[this turn {why}");
        if !self.tools_started.is_empty() {
            note.push_str(&format!(
                "; tools that already ran: {}{MAY_HAVE_RUN}",
                self.tools_started.join(", ")
            ));
        }
        note.push(']');
        // Keep what the owner already saw of a reply that was being written.
        let unsaid = std::mem::take(&mut self.unsaid);
        if !unsaid.trim().is_empty() {
            note = format!("{}\n\n{note}", unsaid.trim_end());
        }
        self.add_row(turn, json!({ "role": "assistant", "content": note }));
    }

    fn close_open_turn(&mut self, history: Vec<Value>) -> Vec<Value> {
        let Some(last) = history.last() else {
            return history;
        };
        let is_clean = last.get("role").and_then(Value::as_str) == Some("assistant")
            && !last
                .get("tool_calls")
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty());
        if is_clean {
            return history;
        }
        let start = history
            .iter()
            .rposition(|m| m.get("role").and_then(Value::as_str) == Some("user"))
            .unwrap_or(0);
        let open_rows = &history[start..];
        let mut fix: Vec<Value> = unanswered_calls(open_rows)
            .iter()
            .map(|c| tool_row(c, CRASH_RESULT))
            .collect();
        let called = open_rows.iter().any(|m| {
            m.get("tool_calls")
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty())
        });
        let note = format!(
            "[this turn was interrupted: Chelus stopped before it finished{}]",
            if called { MAY_HAVE_RUN } else { "" }
        );
        fix.push(json!({ "role": "assistant", "content": note }));
        let tno = self.store.last_turn(self.session_id).unwrap_or(0);
        let _ = self.store.append(self.session_id, tno, &fix);
        (self.on_event)("notice", "closed a turn an earlier run left unfinished");
        let mut out = history;
        out.extend(fix);
        out
    }

    fn prepare_prompt(&mut self, user_msg: &mut Value, refresh: bool) {
        if self.guest || self.s.is_local() {
            self.system = system_prompt(self.s, self.guest, None, None, false, None);
            return;
        }
        let current = skills::discover(&skills::root(self.s));
        let frozen = match self.store.session_str(self.session_id, "skills_index") {
            Some(s) if !refresh => s,
            _ => {
                let idx = skills::index_text(&current);
                let _ = self.store.set_session_str(self.session_id, "skills_index", &idx);
                let _ = self.store.set_session_str(self.session_id, "skills_noted", "");
                idx
            }
        };
        let snap = if self.s.memory {
            match self.store.session_str(self.session_id, "memory_snapshot") {
                Some(s) if !refresh => s,
                _ => {
                    let s_txt = memory::snapshot(self.s);
                    let _ = self
                        .store
                        .set_session_str(self.session_id, "memory_snapshot", &s_txt);
                    s_txt
                }
            }
        } else {
            String::new()
        };
        let shape = if self.s.notes {
            match self.store.session_str(self.session_id, "notes_shape") {
                Some(s) if !refresh => s,
                _ => {
                    let sh = notes::shape(self.s);
                    let _ = self.store.set_session_str(self.session_id, "notes_shape", &sh);
                    sh
                }
            }
        } else {
            String::new()
        };
        let has_search = self.tool_names.contains(&"session_search");
        self.system = system_prompt(
            self.s,
            false,
            Some(&frozen),
            Some(&snap),
            has_search,
            Some(&shape),
        );
        let note = skills::change_note(&frozen, &skills::index_map(&current));
        let noted = self
            .store
            .session_str(self.session_id, "skills_noted")
            .unwrap_or_default();
        if note != noted {
            let _ = self.store.set_session_str(self.session_id, "skills_noted", &note);
            let append_note = if note.is_empty() {
                "[System: the skill list in your instructions is accurate again; ignore earlier skill-change notes.]"
            } else {
                &note
            };
            if let Some(obj) = user_msg.as_object_mut() {
                let prev = obj
                    .get("api_content")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                obj.insert(
                    "api_content".to_string(),
                    Value::String(format!("{prev}\n\n{append_note}")),
                );
            }
        }
    }

    fn maybe_compact(&mut self, history: Vec<Value>, user_msg: &Value) -> Vec<Value> {
        if !self.s.compaction {
            return history;
        }
        let max_c = self.s.history_chars.max(1) as usize;
        let Some((head_end, tail_start)) = compaction::plan(&history, max_c, crate::store::row_chars(user_msg)) else {
            return history;
        };
        if now_secs() < self.store.compact_retry_at(self.session_id) {
            return history;
        }
        let middle = &history[head_end..tail_start];
        let budget = compaction::summary_budget_tokens(middle, max_c);
        let prev = compaction::previous_summary(middle);
        let prompt = compaction::build_prompt(
            &compaction::serialize(middle, &history),
            budget,
            prev.as_deref(),
            &compaction::today(),
        );
        (self.on_event)(
            "notice",
            &format!("summarizing {} older messages to keep the history in budget", middle.len()),
        );
        let mut text = match self.summarize(&prompt) {
            Ok(t) => t,
            Err(e) => return self.compaction_failed(history, &e.message),
        };
        if text.chars().count() > compaction::summary_cap_chars(budget) {
            (self.on_event)("notice", "summary over budget; condensing it");
            match self.summarize(&compaction::condense_prompt(&text, budget)) {
                Ok(t) => text = t,
                Err(e) => return self.compaction_failed(history, &e.message),
            }
        }
        if text.is_empty() {
            return self.compaction_failed(history, "the summary came back empty or cut off");
        }
        if text.chars().count() > compaction::summary_cap_chars(budget) {
            return self.compaction_failed(history, "the summary is still too long after condensing");
        }
        let clean_sum = compaction::add_pruned_skills(
            &compaction::redact(&text, false),
            middle,
            &history[tail_start..],
        );
        let new_hist = compaction::assemble(&history, head_end, tail_start, &clean_sum);
        if history_chars(&new_hist) >= history_chars(&history) {
            return self.compaction_failed(history, "the summary would not have made the history smaller");
        }
        if self.store.replace_active(self.session_id, &new_hist).is_ok() {
            self.compacted = true;
            (self.on_event)(
                "notice",
                &format!(
                    "history summarized: {} -> {} chars",
                    history_chars(&history),
                    history_chars(&new_hist)
                ),
            );
            new_hist
        } else {
            history
        }
    }

    fn summarize(&mut self, prompt: &str) -> Result<String, ProviderError> {
        let msgs = [json!({ "role": "user", "content": prompt })];
        let msg = self.request(&msgs, &[], Some(self.s.max_tokens_limit), false)?;
        if let Some(u) = msg.get("_usage") {
            if u.is_object() {
                self.log_usage(u);
            }
        }
        if msg.get("_finish_reason").and_then(Value::as_str) == Some("length") {
            return Ok(String::new());
        }
        Ok(msg
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string())
    }

    fn compaction_failed(&mut self, history: Vec<Value>, why: &str) -> Vec<Value> {
        let _ = self
            .store
            .set_compact_retry_at(self.session_id, now_secs() + compaction::FAILURE_COOLDOWN_S);
        (self.on_event)(
            "notice",
            &format!(
                "couldn't summarize older history ({why}); trying again in {:.0}s",
                compaction::FAILURE_COOLDOWN_S
            ),
        );
        history
    }

    fn check_review_due(&mut self) {
        if !self.reviews_enabled() {
            return;
        }
        let steps = self.store.session_i64(self.session_id, "review_steps");
        if steps >= self.s.review_interval {
            let _ = self.store.set_session_i64(self.session_id, "review_steps", 0);
            self.review_due = true;
        }
    }

    fn check_memory_review_due(&mut self) {
        if self.guest
            || self.actor != "foreground"
            || !self.s.memory
            || self.s.memory_review_interval <= 0
            || self.s.is_local()
        {
            return;
        }
        let mut turns = if self.tools_ok.iter().any(|t| t == "memory") {
            0
        } else {
            self.store.session_i64(self.session_id, "memory_turns") + 1
        };
        if turns >= self.s.memory_review_interval {
            turns = 0;
            self.memory_review_due = true;
        }
        let _ = self.store.set_session_i64(self.session_id, "memory_turns", turns);
    }

    fn count_review_step(&self, skill_managed_ok: bool) {
        if !self.reviews_enabled() {
            return;
        }
        // Audit fix: only reset review_steps when skill_manage actually succeeded!
        if skill_managed_ok {
            let _ = self.store.set_session_i64(self.session_id, "review_steps", 0);
        } else {
            let steps = self.store.session_i64(self.session_id, "review_steps");
            let _ = self.store.set_session_i64(self.session_id, "review_steps", steps + 1);
        }
    }

    /// One model call. With `show`, a front end that watches gets the reply as it is written.
    fn request(
        &mut self,
        msgs: &[Value],
        schemas: &[Value],
        max_tokens: Option<i64>,
        show: bool,
    ) -> Result<Value, ProviderError> {
        let on_event = &mut self.on_event;
        let mut on_retry = |attempt: usize, max_r: usize, wait: f64, err: &str| {
            let kind = if wait >= LONG_WAIT_S { "wait" } else { "retry" };
            on_event(kind, &format!("attempt {attempt}/{max_r} failed: {err}; retrying in {wait:.0}s"));
        };
        let (Some(observer), Some(cancel)) = (self.observer.as_mut(), self.cancel_flag.clone()) else {
            let (client, set, key) = (self.client, self.s, self.api_key);
            // Nobody watches the reply being written, but a stop still ends it at once.
            if let Some(cancel) = self.cancel_flag.as_deref().filter(|_| crate::wires::of(set).is_some()) {
                let mut quiet = Live { cancel, on_delta: &mut |_| {}, on_wait: &mut |_, _, _, _| {} };
                return client.chat_with(set, key, msgs, schemas, max_tokens, &mut on_retry, Some(&mut quiet));
            }
            return client.chat(set, key, msgs, schemas, max_tokens, &mut on_retry);
        };
        let observer = std::cell::RefCell::new(observer);
        let part = self.part;
        let unsaid = &mut self.unsaid;
        let mut on_delta = |d: Delta<'_>| {
            if !show {
                return;
            }
            let ev = match d {
                Delta::Text(text) => {
                    unsaid.push_str(text);
                    AgentEvent::Text { part, text }
                }
                Delta::Thinking(text) => AgentEvent::Thinking { part, text },
                Delta::Reset => {
                    // A stop keeps what was said; a new try starts clean.
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    unsaid.clear();
                    AgentEvent::Reset { part }
                }
            };
            (observer.borrow_mut())(ev);
        };
        let mut on_wait = |attempt: usize, of: usize, secs: f64, error: &ProviderError| {
            (observer.borrow_mut())(AgentEvent::Waiting { attempt, of, secs, error });
        };
        let mut live = Live { cancel: &cancel, on_delta: &mut on_delta, on_wait: &mut on_wait };
        self.client.chat_with(self.s, self.api_key, msgs, schemas, max_tokens, &mut on_retry, Some(&mut live))
    }

    fn run_loop(
        &mut self,
        history: &[Value],
        turn: &mut Vec<Value>,
        waiting: Vec<Value>,
    ) -> Result<String, ProviderError> {
        let schemas = tools::schemas(&self.tool_names, self.s.is_local());
        let mut guard = Guard::new(self.hard_stop);
        if !waiting.is_empty() {
            self.answer_calls(waiting, history, turn, &mut guard);
        }
        let mut parts: Vec<String> = Vec::new();
        let mut cap: Option<i64> = None;
        let mut trunc_retries = 0usize;
        let mut continuations = 0usize;
        let mut empty_nudged = false;

        for _ in 0..self.step_limit {
            if self.is_cancelled() {
                return Err(stopped());
            }
            let mut combined = Vec::with_capacity(history.len() + turn.len());
            combined.extend_from_slice(history);
            combined.extend_from_slice(turn);

            let mut msg = self.call_model(&combined, &schemas, cap)?;
            let finish = msg
                .as_object_mut()
                .and_then(|o| o.remove("_finish_reason"))
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            let calls = msg
                .get("tool_calls")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            self.unsaid.clear();
            let part = self.part;
            self.observe(AgentEvent::PartEnd { part, last: calls.is_empty() && finish != "length" });

            if !calls.is_empty() && finish == "length" {
                let bigger = self.boosted_cap(trunc_retries + 1);
                if trunc_retries < TRUNCATED_TOOL_RETRIES && bigger > cap.unwrap_or(self.s.max_tokens) {
                    trunc_retries += 1;
                    cap = Some(bigger);
                    (self.on_event)(
                        "notice",
                        &format!("tool call cut off by max_tokens; retrying with max_tokens={bigger}"),
                    );
                    continue;
                }
                return Ok(self.end_turn(turn, TRUNCATED_FINAL));
            }
            if !calls.is_empty() {
                cap = None;
                trunc_retries = 0;
                let (halt, skill_ok) = self.tool_round(msg, history, turn, &mut guard);
                self.count_review_step(skill_ok);
                if let Some(h) = halt {
                    let final_txt = format!(
                        "I stopped because I kept running {} {} times without making progress. Tell me how you'd like to proceed, or send `continue` and I'll try a different approach.",
                        h.tool, h.count
                    );
                    return Ok(self.end_turn(turn, &final_txt));
                }
                continue;
            }

            let content = msg
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if finish == "length" {
                if is_repetition_dominated(&content) {
                    return Ok(self.end_turn(turn, REPETITION_FINAL));
                }
                if content.trim().is_empty() {
                    // It thought until the room was used up: the same again needs more of it.
                    let bigger = self.boosted_cap(continuations + 1);
                    if bigger > cap.unwrap_or(self.s.max_tokens) {
                        cap = Some(bigger);
                    }
                } else {
                    let mut sc = msg.clone();
                    if let Some(o) = sc.as_object_mut() {
                        o.insert("_scaffold".to_string(), Value::Bool(true));
                    }
                    turn.push(sc);
                    parts.push(content);
                }
                continuations += 1;
                if continuations < MAX_CONTINUATIONS {
                    (self.on_event)(
                        "notice",
                        &format!("reply cut off by max_tokens; asking it to continue ({continuations}/3)"),
                    );
                    turn.push(json!({ "role": "user", "content": CONTINUE_NUDGE, "_scaffold": true }));
                    continue;
                }
                let final_txt = if !parts.is_empty() {
                    format!("{}\n[reply cut off: still hitting max_tokens]", join_parts(&parts))
                } else {
                    CEILING_NO_TEXT.to_string()
                };
                return Ok(self.end_turn(turn, &final_txt));
            }

            if content.trim().is_empty() {
                let recent_tool = turn
                    .iter()
                    .rev()
                    .take(5)
                    .any(|m| m.get("role").and_then(Value::as_str) == Some("tool"));
                if !empty_nudged && recent_tool {
                    empty_nudged = true;
                    (self.on_event)("notice", "empty reply after tool results; nudging once");
                    turn.push(json!({ "role": "assistant", "content": "(empty)", "_scaffold": true }));
                    turn.push(json!({ "role": "user", "content": EMPTY_AFTER_TOOLS_NUDGE, "_scaffold": true }));
                    continue;
                }
                if parts.is_empty() {
                    return Ok(self.end_turn(
                        turn,
                        &format!("{} returned an empty reply. Send `continue` to try again.", self.s.model),
                    ));
                }
            }
            let mut all_parts = parts;
            all_parts.push(content);
            let joined = join_parts(&all_parts);
            if let Some(o) = msg.as_object_mut() {
                o.insert("content".to_string(), Value::String(joined.clone()));
            }
            self.add_row(turn, msg);
            return Ok(joined);
        }

        if self.observer.is_some() && self.is_cancelled() {
            return Err(stopped());
        }
        Ok(self.grace_call(history, turn, &schemas))
    }

    fn end_turn(&mut self, turn: &mut Vec<Value>, text: &str) -> String {
        self.add_row(turn, json!({ "role": "assistant", "content": text }));
        text.to_string()
    }

    fn grace_call(&mut self, history: &[Value], turn: &mut Vec<Value>, schemas: &[Value]) -> String {
        (self.on_event)(
            "notice",
            &format!("hit the limit of {} model steps; asking for a summary", self.step_limit),
        );
        self.add_row(turn, json!({ "role": "user", "content": SUMMARY_REQUEST }));
        let mut text = String::new();
        for _ in 0..2 {
            let mut combined = Vec::with_capacity(history.len() + turn.len());
            combined.extend_from_slice(history);
            combined.extend_from_slice(turn);
            match self.call_model(&combined, schemas, None) {
                Ok(msg) => {
                    text = msg
                        .get("content")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if !text.is_empty() {
                        break;
                    }
                }
                Err(_) => {
                    let msg = format!(
                        "I ran out of steps for this turn ({} model steps) before finishing, and couldn't produce a summary. Send `continue` to keep going, or raise max_iterations in config.toml.",
                        self.step_limit
                    );
                    return self.end_turn(turn, &msg);
                }
            }
        }
        let final_txt = if text.is_empty() { EMPTY_SUMMARY } else { &text };
        self.end_turn(turn, final_txt)
    }

    fn call_model(
        &mut self,
        msgs: &[Value],
        schemas: &[Value],
        max_tokens: Option<i64>,
    ) -> Result<Value, ProviderError> {
        let mut win: Vec<Value> = recent_window(msgs, self.s.history_chars.max(1) as usize).to_vec();
        if let (Some(ref url), Some(ref api_c)) = (&self.image_data_url, &self.image_api_content) {
            let mut found = false;
            for row in win.iter_mut().rev() {
                if row.get("role").and_then(Value::as_str) == Some("user")
                    && row.get("api_content").and_then(Value::as_str) == Some(api_c.as_str())
                {
                    if let Some(o) = row.as_object_mut() {
                        o.insert(
                            "api_content".to_string(),
                            json!([
                                { "type": "text", "text": api_c },
                                { "type": "image_url", "image_url": { "url": url } }
                            ]),
                        );
                    }
                    found = true;
                    break;
                }
            }
            if !found {
                return Err(ProviderError::permanent("Photo message is missing from model context"));
            }
        }
        let mut payload_msgs = Vec::with_capacity(win.len() + 1);
        payload_msgs.push(json!({ "role": "system", "content": self.system }));
        payload_msgs.extend(win);

        self.part += 1;
        loop {
            if let Some(ref holder) = self.lease {
                let _ = self.store.renew_lease(self.session_id, holder, LEASE_TTL_S);
            }
            if self.is_cancelled() {
                return Err(stopped());
            }
            let res = self.request(&payload_msgs, schemas, max_tokens, true);
            match res {
                Ok(mut msg) => {
                    if let Some(ref holder) = self.lease {
                        let _ = self.store.renew_lease(self.session_id, holder, LEASE_TTL_S);
                    }
                    if let Some(usage) = msg.as_object_mut().and_then(|o| o.remove("_usage")) {
                        if usage.is_object() {
                            self.log_usage(&usage);
                        }
                    }
                    return Ok(msg);
                }
                Err(e) => {
                    let total = self.s.autorecover_cycles.max(0) as usize;
                    if self.autorecover.is_none() || !e.transient || total == 0 {
                        return Err(e);
                    }
                    if self.recoveries >= total {
                        return Err(ProviderError::permanent(format!(
                            "{}; automatic recovery gave up after {total} cycles",
                            e.message
                        ))
                        .of(e.kind));
                    }
                    self.recoveries += 1;
                    let wait = match e.retry_after {
                        Some(ra) => ra.min(LADDER_RETRY_AFTER_CAP_S),
                        None => jittered_backoff(self.recoveries, LADDER_BASE_S, LADDER_CAP_S, LADDER_JITTER),
                    };
                    (self.on_event)(
                        "notice",
                        &format!(
                            "provider unavailable; recovery cycle {}/{total} in {wait:.0}s",
                            self.recoveries
                        ),
                    );
                    let attempt = self.recoveries;
                    self.observe(AgentEvent::Waiting { attempt, of: total, secs: wait, error: &e });
                    let keep_going = (self.autorecover.as_mut().unwrap())(
                        wait,
                        self.recoveries,
                        total,
                        &e.message,
                    );
                    if !keep_going {
                        return Err(ProviderError::permanent(format!(
                            "{}; automatic retry cancelled with /stop",
                            e.message
                        )));
                    }
                }
            }
        }
    }

    fn boosted_cap(&self, n: usize) -> i64 {
        let base = self.s.max_tokens.max(1);
        let pow = 2i64.saturating_pow(n.min(10) as u32);
        base.saturating_mul(pow)
            .min(32_768.max(base.saturating_mul(2)))
            .min(self.s.max_tokens_limit.max(base))
    }

    fn log_usage(&mut self, usage: &Value) {
        let _ = self.store.log_usage(self.session_id, usage);
        let prompt = usage.get("prompt_tokens").and_then(Value::as_i64).unwrap_or(0);
        let comp = usage.get("completion_tokens").and_then(Value::as_i64).unwrap_or(0);
        let hit = usage.get("prompt_cache_hit_tokens").and_then(Value::as_i64);
        self.tokens.0 += prompt;
        self.tokens.1 += comp;
        self.tokens.2 += hit.unwrap_or(0);
        let line = match hit {
            Some(h) => format!("{prompt} in ({h} cached), {comp} out"),
            None => format!("{prompt} in, {comp} out"),
        };
        (self.on_event)("usage", &line);
    }

    fn tool_round(
        &mut self,
        mut msg: Value,
        history: &[Value],
        turn: &mut Vec<Value>,
        guard: &mut Guard,
    ) -> (Option<crate::guardrails::Decision>, bool) {
        let raw_calls = msg
            .get("tool_calls")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let calls = dedupe_calls(&raw_calls);
        if let Some(o) = msg.as_object_mut() {
            o.insert("tool_calls".to_string(), Value::Array(calls.clone()));
        }
        self.add_row(turn, msg);
        let skill_managed_ok = self.answer_calls(calls, history, turn, guard);
        (guard.halt.clone(), skill_managed_ok)
    }

    /// Runs tool calls in order and records each result. Returns whether a skill was changed.
    fn answer_calls(
        &mut self,
        calls: Vec<Value>,
        history: &[Value],
        turn: &mut Vec<Value>,
        guard: &mut Guard,
    ) -> bool {
        let mut skill_managed_ok = false;
        for call in calls {
            self.step += 1;
            if self.observer.is_some() && self.is_cancelled() {
                // The turn ends at the next check, which records the calls that never ran.
                break;
            }
            if guard.halt.is_some() {
                self.add_row(
                    turn,
                    tool_row(&call, "not run: the turn was stopped by the tool-loop guard"),
                );
                continue;
            }
            let (result, is_skill_ok) = self.run_single_tool(&call, history, turn, guard);
            if is_skill_ok {
                skill_managed_ok = true;
            }
            self.add_row(turn, tool_row(&call, &result));
            if let Some(ref holder) = self.lease {
                let _ = self.store.renew_lease(self.session_id, holder, LEASE_TTL_S);
            }
        }
        skill_managed_ok
    }

    fn run_single_tool(
        &mut self,
        call: &Value,
        history: &[Value],
        turn: &[Value],
        guard: &mut Guard,
    ) -> (String, bool) {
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

        // Audit fix H8: never leak owner-only tool names in unknown-tool error!
        if !self.tool_names.contains(&name) {
            return (
                format!(
                    "error: no tool named '{name}'. Available tools: {}",
                    self.tool_names.join(", ")
                ),
                false,
            );
        }
        let trimmed = raw_args.trim();
        let to_parse = if trimmed.is_empty() { "{}" } else { trimmed };
        let parsed: Value = match serde_json::from_str(to_parse) {
            Ok(Value::Object(map)) => {
                // Strip model-supplied `_`-prefixed internal keys.
                let clean: serde_json::Map<String, Value> = map
                    .into_iter()
                    .filter(|(k, _)| !k.starts_with('_'))
                    .collect();
                Value::Object(clean)
            }
            Ok(_) => {
                return (
                    format!("error: bad arguments for {name}: arguments must be a JSON object"),
                    false,
                );
            }
            Err(e) => {
                if !trimmed.ends_with('}') {
                    return (
                        format!("error: the arguments for {name} were cut off before the end (incomplete JSON). Write less in one call; for example, split a large file into several writes."),
                        false,
                    );
                }
                return (format!("error: bad arguments for {name}: {e}"), false);
            }
        };

        let pre = guard.before_call(name, &parsed);
        if !pre.allows_execution() {
            (self.on_event)("guard", &pre.message);
            return (format!("blocked: {}", pre.message), false);
        }

        let (out, failed) = self.execute_tool(name, parsed.clone(), history, turn);
        let halt_before = guard.halt.clone();
        let decision = guard.after_call(name, &parsed, &out, failed);
        let (notice, mut stub) = guard.observe_call(name, &parsed, &out, cid, failed);
        if name == "skill_view" && !failed && self.actor != "review" {
            let mut combined = Vec::with_capacity(history.len() + turn.len());
            combined.extend_from_slice(history);
            combined.extend_from_slice(turn);
            let win = recent_window(&combined, self.s.history_chars.max(1) as usize);
            if win.iter().any(|m| {
                m.get("role").and_then(Value::as_str) == Some("tool")
                    && m.get("content").and_then(Value::as_str) == Some(out.as_str())
            }) {
                stub = "[skill_view: unchanged since it was loaded earlier in this conversation; use that copy, it is still in your context]".to_string();
            }
        }
        let mut content = if !stub.is_empty() {
            stub
        } else {
            self.fit_output(name, &out)
        };
        if matches!(decision.action, "warn" | "halt") {
            content.push_str(&decision.guidance());
            (self.on_event)("guard", &decision.message);
        }
        if decision.action != "halt" && halt_before.is_none() {
            if let Some(ref h) = guard.halt {
                if matches!(h.code, "identical_call_streak_halt" | "identical_cycle_halt") {
                    content.push_str(&h.guidance());
                    (self.on_event)("guard", &h.message);
                }
            }
        }
        if !notice.is_empty() {
            content.push_str("\n\n");
            content.push_str(&notice);
        }
        let skill_ok = name == "skill_manage" && !failed && !out.starts_with("denied:");
        (content, skill_ok)
    }

    fn execute_tool(
        &mut self,
        name: &str,
        mut args: Value,
        history: &[Value],
        turn: &[Value],
    ) -> (String, bool) {
        let Some(spec) = tools::find_spec(name) else {
            return (format!("error: unknown tool '{name}'"), true);
        };
        if self.guest && spec.risky {
            return ("denied: risky tools are for the owner only".to_string(), true);
        }

        let mut combined = Vec::with_capacity(history.len() + turn.len());
        combined.extend_from_slice(history);
        combined.extend_from_slice(turn);

        // `edit_file` prepare stage runs BEFORE approval prompt.
        if name == "edit_file" {
            let mut ctx = ToolCtx {
                store: self.store,
                session_id: self.session_id,
                guest: self.guest,
                actor: &self.actor,
                viewed: &mut self.viewed,
                staged: &mut self.staged,
                memory_failures: &mut self.memory_failures,
                memory_notes: &mut self.memory_notes,
                note_changes: &mut self.note_changes,
                edit_misses: &mut self.edit_misses,
                live_history: &combined,
                approve: self.approve,
                on_event: self.on_event,
            };
            match tools::edit::prepare(self.s, &mut args, &mut ctx) {
                Ok(Some(done)) => return (done, false),
                Ok(None) => {}
                Err(e) => return (format!("error: {}", e.0), true),
            }
        }

        let reusable = self.reusable_approvals
            && matches!(self.actor.as_str(), "foreground" | "cron")
            && matches!(name, "run_shell" | "write_file" | "edit_file");
        let key = if reusable {
            match tools::action_key(self.s, name, &mut args) {
                Ok(k) => k,
                Err(e) => return (format!("error: {}", e.0), true),
            }
        } else {
            String::new()
        };
        let req = tools::describe_call(name, &args, self.s, reusable);
        let summary = req.summary.clone();
        let step = self.step;
        self.observe(AgentEvent::Proposed { step, tool: name, args: &args });

        if spec.risky {
            let choice = if reusable && self.store.tool_granted(&key, self.session_id) {
                Choice::Once
            } else {
                if let Some(ref holder) = self.lease {
                    let _ = self.store.renew_lease(self.session_id, holder, LEASE_TTL_S);
                }
                let c = req.clone().validate_choice((self.approve)(req));
                if let Some(ref holder) = self.lease {
                    let _ = self.store.renew_lease(self.session_id, holder, LEASE_TTL_S);
                }
                c
            };
            match choice {
                Choice::Session if reusable => {
                    let _ = self
                        .store
                        .grant_tool("*", self.session_id, "ordinary tools");
                }
                Choice::Always if reusable => {
                    let _ = self.store.grant_tool(&key, 0, name);
                }
                Choice::Deny => {
                    (self.on_event)("denied", &summary);
                    return ("denied: the owner did not approve this action".to_string(), true);
                }
                _ => {}
            }
        }

        (self.on_event)("tool", &summary);
        self.tools_started.push(name.to_string());
        self.observe(AgentEvent::StepStart { step, tool: name, args: &args });
        let began = std::time::Instant::now();
        let (out, failed) = if let (true, Some(observer), Some(cancel)) =
            (name == "run_shell", self.observer.as_mut(), self.cancel_flag.clone())
        {
            let mut joiner = Utf8Joiner::default();
            let mut on_output = |bytes: &[u8]| {
                let text = joiner.feed(bytes);
                if !text.is_empty() {
                    observer(AgentEvent::StepOutput { step, text: &text });
                }
            };
            let mut watch = tools::Watch { cancel: &cancel, on_output: &mut on_output };
            shell_result(tools::run_shell(self.s, &args, self.guest, Some(&mut watch)))
        } else {
            let mut ctx = ToolCtx {
                store: self.store,
                session_id: self.session_id,
                guest: self.guest,
                actor: &self.actor,
                viewed: &mut self.viewed,
                staged: &mut self.staged,
                memory_failures: &mut self.memory_failures,
                memory_notes: &mut self.memory_notes,
                note_changes: &mut self.note_changes,
                edit_misses: &mut self.edit_misses,
                live_history: &combined,
                approve: self.approve,
                on_event: self.on_event,
            };
            dispatch_tool(self.s, name, &args, &mut ctx)
        };
        if !out.starts_with("denied:") {
            self.tools_ok.push(name.to_string());
        }
        let seconds = began.elapsed().as_secs_f64();
        self.observe(AgentEvent::StepEnd { step, tool: name, out: &out, failed, seconds });
        let first: String = out
            .lines()
            .next()
            .unwrap_or("(empty)")
            .chars()
            .take(120)
            .collect();
        (self.on_event)("result", &first);
        if out.trim().contains('\n') {
            (self.on_event)("output", &out);
        }
        (out, failed)
    }

    fn fit_output(&self, name: &str, out: &str) -> String {
        let Some(spec) = tools::find_spec(name) else {
            return clip(out, self.s.tool_output_chars.max(1) as usize);
        };
        let limit = spec
            .max_output
            .unwrap_or(self.s.tool_output_chars.max(1) as usize);
        let redact = matches!(name, "run_shell" | "shell_jobs");
        if self.guest || !spec.spill {
            if redact {
                return clip(&compaction::redact(out, true), limit);
            }
            return clip(out, limit);
        }
        spill::fit(self.s, name, out, limit, redact, "output")
    }
}
