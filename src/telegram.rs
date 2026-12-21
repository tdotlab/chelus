use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io::Read;
use std::time::{Duration, Instant};

use base64::Engine;
use chrono::Local;
use rand::RngCore;
use serde_json::{json, Value};

use crate::agent::{Agent, LEARN_STEPS};
use crate::approval::{self, ApprovalRequest, Choice};
use crate::config::{load_api_key, ConfigError, Settings};
use crate::cron;
use crate::curator;
use crate::learn;
use crate::memory;
use crate::notes;
use crate::provider::ProviderClient;
use crate::review;
use crate::skills;
use crate::stats::{RuntimeStats, StatsPreferences};
use crate::store::{now_secs, Store};
use crate::tools::jobs;

pub const API: &str = "https://api.telegram.org";
pub const MAX_TEXT: usize = 4000;
pub const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_API_BYTES: usize = 2 * 1024 * 1024;
pub const JOB_CHECK_SECONDS: u64 = 15;
pub const POLL_SECONDS: u64 = 50;
pub const APPROVAL_SECONDS: u64 = 180;
pub const CARD_DETAIL: usize = 2500;
const MAX_QUEUED: usize = 100;

const HELP: &str = "Chelus, on the phone.\n\
Just talk to me. Commands:\n\
/new  start a fresh conversation\n\
/learn [what]  turn something into a skill (empty: what we just did)\n\
/skills  list skills and waiting changes\n\
/approvals [revoke ID|clear]  ordinary tool grants\n\
/pending  show skill changes waiting for your OK\n\
/undo <skill>  undo the last change to a skill\n\
/memory  what I remember about you and this phone\n\
/memory forget user|memory N  delete entry N\n\
/notes  the notes folder: recent notes, broken links (/notes check: a full check)\n\
/note NAME  show one note\n\
/cron  scheduled jobs; /cron pause|resume|run|remove JOB\n\
/stop  cancel an automatic retry while the model is down\n\
/stats [on|off|info]  toggle/set runtime footer, or show telemetry\n\
/stats add|remove mem cpu bat swap up disk  select fields for this chat\n\
/stats reset  restore default mem/cpu/bat and enable footer\n\
/help  this message";

const GUEST_HELP: &str = "Chelus, on the phone.\n\
Just talk to me. Commands:\n\
/new  start a fresh conversation\n\
/stats [on|off|info]  toggle/set runtime footer, or show telemetry\n\
/stats add|remove mem cpu bat swap up disk  select fields for this chat\n\
/stats reset  restore default mem/cpu/bat and enable footer\n\
/help  this message";

const OWNER_ONLY: &[&str] = &[
    "/learn", "/skills", "/pending", "/undo", "/memory", "/notes", "/note", "/approvals", "/cron",
];

const MENU: &[(&str, &str, bool)] = &[
    ("new", "Start a fresh conversation", false),
    ("learn", "Turn something into a skill (empty: what we just did)", true),
    ("skills", "List skills and changes waiting for your OK", true),
    ("pending", "Show skill changes waiting for your OK", true),
    ("undo", "Undo the last change to a skill: /undo <skill>", true),
    ("memory", "What I remember about you and this phone", true),
    ("notes", "The notes folder: recent notes and broken links", true),
    ("note", "Show one note: /note NAME", true),
    ("cron", "Scheduled jobs: /cron pause|resume|run|remove JOB", true),
    ("approvals", "Ordinary tool grants: /approvals revoke ID|clear", true),
    ("stats", "Runtime footer: /stats on|off|info|add|remove|reset", false),
    ("stop", "Cancel an automatic retry while the model is down", false),
    ("help", "All commands and how to use them", false),
];

fn code_to_choice(code: &str) -> Option<Choice> {
    match code {
        "ok" => Some(Choice::Once),
        "se" => Some(Choice::Session),
        "al" => Some(Choice::Always),
        "no" => Some(Choice::Deny),
        _ => None,
    }
}

fn choice_to_code(c: Choice) -> &'static str {
    match c {
        Choice::Once => "ok",
        Choice::Session => "se",
        Choice::Always => "al",
        Choice::Deny => "no",
    }
}

#[derive(Debug, Clone)]
pub struct TelegramError(pub String);

impl std::fmt::Display for TelegramError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for TelegramError {}

pub fn load_telegram_config(s: &Settings) -> Result<(String, i64), ConfigError> {
    let token_path = s.config_dir.join("telegram.token");
    let id_path = s.config_dir.join("telegram_user_id");
    let token = fs::read_to_string(&token_path)
        .map_err(|_| ConfigError(format!("no Telegram bot token. Run `chelus setup telegram` (or put it in {}, chmod 600).", token_path.display())))?
        .trim()
        .to_string();
    let raw_id = fs::read_to_string(&id_path)
        .map_err(|_| ConfigError(format!("no owner user ID. Run `chelus setup telegram` (or put your numeric Telegram user ID in {}).", id_path.display())))?
        .trim()
        .to_string();
    if token.is_empty() || !token.contains(':') {
        return Err(ConfigError(format!("{} doesn't look like a bot token", token_path.display())));
    }
    if raw_id.is_empty() || !raw_id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ConfigError(format!("{} must contain only your numeric Telegram user ID", id_path.display())));
    }
    let owner: i64 = raw_id
        .parse()
        .map_err(|_| ConfigError(format!("invalid owner ID in {}", id_path.display())))?;
    Ok((token, owner))
}

pub fn load_guests(s: &Settings, owner: i64) -> Result<HashSet<i64>, ConfigError> {
    let path = s.config_dir.join("telegram_guests");
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashSet::new()),
        Err(e) => return Err(ConfigError(format!("could not read {}: {e}", path.display()))),
    };
    let mut out = HashSet::new();
    for (idx, line) in text.lines().enumerate() {
        let entry = line.split('#').next().unwrap_or("").trim();
        if entry.is_empty() {
            continue;
        }
        if !entry.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ConfigError(format!(
                "{} line {}: expected a numeric Telegram user ID, got {entry:?}",
                path.display(),
                idx + 1
            )));
        }
        if let Ok(id) = entry.parse::<i64>() {
            if id != owner {
                out.insert(id);
            }
        }
    }
    Ok(out)
}

/// Persistent HTTP/1.1 keep-alive Telegram client. Token is scrubbed from all error messages.
pub struct Bot {
    token: String,
    api: String,
    pad_s: f64,
    agent: ureq::Agent,
}

impl Bot {
    pub fn new(token: String, api: impl Into<String>, pad_s: f64) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(20))
            .build();
        Self {
            token,
            api: api.into(),
            pad_s,
            agent,
        }
    }

    pub fn call(&self, method: &str, params: &Value, wait_s: f64) -> Result<Value, TelegramError> {
        let url = format!("{}/bot{}/{method}", self.api.trim_end_matches('/'), self.token);
        let body = serde_json::to_string(params).unwrap_or_else(|_| "{}".to_string());
        let timeout = Duration::from_secs_f64((wait_s + self.pad_s).max(5.0));
        let resp = self
            .agent
            .post(&url)
            .set("Content-Type", "application/json")
            .timeout(timeout)
            .send_string(&body);
        let raw_resp = match resp {
            Ok(r) => r,
            Err(ureq::Error::Status(code, r)) => {
                let mut b = Vec::new();
                let _ = r.into_reader().take(4096).read_to_end(&mut b);
                let desc = serde_json::from_slice::<Value>(&b)
                    .ok()
                    .and_then(|v| v.get("description").and_then(Value::as_str).map(str::to_string))
                    .unwrap_or_default()
                    .replace(&self.token, "<token>");
                return Err(TelegramError(format!("Telegram {method} returned HTTP {code} {desc}").trim().to_string()));
            }
            Err(ureq::Error::Transport(t)) => {
                let msg = t.to_string().replace(&self.token, "<token>");
                return Err(TelegramError(format!("Telegram {method} failed: {msg}")));
            }
        };
        let mut buf = Vec::new();
        raw_resp
            .into_reader()
            .take((MAX_API_BYTES as u64) + 1)
            .read_to_end(&mut buf)
            .map_err(|e| TelegramError(format!("Telegram {method} read error: {}", e.to_string().replace(&self.token, "<token>"))))?;
        if buf.len() > MAX_API_BYTES {
            return Err(TelegramError(format!("Telegram {method} response exceeded limit")));
        }
        let data: Value = serde_json::from_slice(&buf)
            .map_err(|_| TelegramError(format!("Telegram {method} returned invalid JSON")))?;
        if data.get("ok").and_then(Value::as_bool) != Some(true) {
            let desc = data
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("not ok")
                .replace(&self.token, "<token>");
            return Err(TelegramError(format!("Telegram {method}: {desc}")));
        }
        Ok(data.get("result").cloned().unwrap_or(Value::Null))
    }

    pub fn photo_data_url(&self, file_id: &str) -> Result<String, TelegramError> {
        if file_id.is_empty() {
            return Err(TelegramError("Telegram photo has no file ID".to_string()));
        }
        let info = self.call("getFile", &json!({ "file_id": file_id }), 0.0)?;
        let file_path = info
            .get("file_path")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| TelegramError("Telegram returned no photo path".to_string()))?;
        if let Some(sz) = info.get("file_size").and_then(Value::as_u64) {
            if sz > MAX_IMAGE_BYTES as u64 {
                return Err(TelegramError("Photo exceeds the 10 MiB limit".to_string()));
            }
        }
        let url = format!(
            "{}/file/bot{}/{}",
            self.api.trim_end_matches('/'),
            self.token,
            file_path.trim_start_matches('/')
        );
        let resp = self
            .agent
            .get(&url)
            .timeout(Duration::from_secs_f64(self.pad_s.max(15.0)))
            .call()
            .map_err(|_| TelegramError("Telegram photo download failed".to_string()))?;
        let mut raw = Vec::new();
        resp.into_reader()
            .take((MAX_IMAGE_BYTES as u64) + 1)
            .read_to_end(&mut raw)
            .map_err(|_| TelegramError("Telegram photo read failed".to_string()))?;
        if raw.len() > MAX_IMAGE_BYTES {
            return Err(TelegramError("Photo exceeds the 10 MiB limit".to_string()));
        }
        if raw.is_empty() {
            return Err(TelegramError("Telegram returned an empty photo".to_string()));
        }
        let low = file_path.to_ascii_lowercase();
        let mime = if low.ends_with(".png") {
            "image/png"
        } else if low.ends_with(".webp") {
            "image/webp"
        } else if low.ends_with(".gif") {
            "image/gif"
        } else {
            "image/jpeg"
        };
        let b64 = base64::engine::general_purpose::STANDARD.encode(&raw);
        Ok(format!("data:{mime};base64,{b64}"))
    }
}

/// UTF-16-aware chunk splitter preferring newline breaks (Audit fix).
pub fn split_utf16(text: &str, max_units: usize) -> Vec<String> {
    let body = if text.is_empty() { "(empty)" } else { text };
    let limit = max_units.max(1);
    let mut chunks = Vec::new();
    let mut rest = body;
    while !rest.is_empty() {
        let mut units = 0usize;
        let mut end = 0usize;
        let mut last_nl = None;
        for (idx, ch) in rest.char_indices() {
            let w = ch.len_utf16();
            if units + w > limit {
                break;
            }
            if ch == '\n' {
                last_nl = Some(idx);
            }
            units += w;
            end = idx + ch.len_utf8();
        }
        if end >= rest.len() {
            chunks.push(rest.to_string());
            break;
        }
        let cut = match last_nl {
            Some(nl) if nl >= end / 2 => nl,
            _ => end.max(rest.chars().next().map(char::len_utf8).unwrap_or(1)),
        };
        chunks.push(rest[..cut].to_string());
        rest = rest[cut..].trim_start_matches('\n');
    }
    chunks
}

pub struct Bridge<'a> {
    pub s: &'a Settings,
    pub bot: Bot,
    pub owner: i64,
    pub guests: HashSet<i64>,
    pub api_key: String,
    pub store: &'a Store,
    pub client: &'a ProviderClient,
    offset: i64,
    updates: VecDeque<Value>,
    pending: VecDeque<Value>,
    callbacks: VecDeque<Value>,
    pub ignored: usize,
    last_activity_unix: f64, // Wall-clock so Android Doze sleep counts as idle! (Audit fix)
    stats: RuntimeStats,
    stats_prefs: StatsPreferences,
}

impl<'a> Bridge<'a> {
    pub fn new(
        s: &'a Settings,
        bot: Bot,
        owner: i64,
        guests: HashSet<i64>,
        api_key: String,
        store: &'a Store,
        client: &'a ProviderClient,
    ) -> Self {
        // Ensure existing guest sessions are flagged guest=1.
        if let Ok(rd) = fs::read_dir(&s.data_dir) {
            for e in rd.filter_map(Result::ok) {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with("telegram_session_") {
                    if let Ok(raw) = fs::read_to_string(e.path()) {
                        if let Ok(sid) = raw.trim().parse::<i64>() {
                            let _ = store.set_session_i64(sid, "guest", 1);
                        }
                    }
                }
            }
        }
        Self {
            s,
            bot,
            owner,
            guests,
            api_key,
            store,
            client,
            offset: 0,
            updates: VecDeque::new(),
            pending: VecDeque::new(),
            callbacks: VecDeque::new(),
            ignored: 0,
            last_activity_unix: now_secs(),
            stats: RuntimeStats::new(std::path::PathBuf::from(&s.workdir)),
            stats_prefs: StatsPreferences::load(&s.data_dir),
        }
    }

    fn log(&self, msg: &str) {
        let ts = Local::now().format("%Y-%m-%d %H:%M:%S");
        println!("{ts} {msg}");
    }

    fn session_file(&self, user: i64) -> std::path::PathBuf {
        let name = if user == self.owner {
            "telegram_session".to_string()
        } else {
            format!("telegram_session_{user}")
        };
        self.s.data_dir.join(name)
    }

    fn session_for(&self, user: i64) -> i64 {
        if let Ok(raw) = fs::read_to_string(self.session_file(user)) {
            if let Ok(sid) = raw.trim().parse::<i64>() {
                if self.store.session_exists(sid) {
                    if user != self.owner {
                        let _ = self.store.set_session_i64(sid, "guest", 1);
                    }
                    return sid;
                }
            }
        }
        self.new_session(user)
    }

    fn new_session(&self, user: i64) -> i64 {
        let sid = self.store.new_session().unwrap_or(1);
        if user != self.owner {
            let _ = self.store.set_session_i64(sid, "guest", 1);
        }
        let path = self.session_file(user);
        let _ = crate::fs_util::atomic_write_str(&path, &sid.to_string(), 0o600, false);
        sid
    }

    fn footer_suffix(&mut self, chat_id: i64) -> String {
        if !self.stats_prefs.enabled(chat_id) {
            return String::new();
        }
        let f = self.stats.footer(&self.stats_prefs.fields(chat_id));
        if f.is_empty() {
            String::new()
        } else {
            format!("\n\n{f}")
        }
    }

    fn send(&mut self, chat_id: i64, text: &str, decorate: bool, extra: Option<Value>) -> Option<i64> {
        let suffix = if decorate {
            self.footer_suffix(chat_id)
        } else {
            String::new()
        };
        let suffix_units = suffix.encode_utf16().count();
        let body_limit = MAX_TEXT.saturating_sub(suffix_units).max(200);
        let mut last_id = None;
        for chunk in split_utf16(text, body_limit) {
            let full = format!("{chunk}{suffix}");
            let mut params = json!({ "chat_id": chat_id, "text": full });
            if let (Some(dst), Some(Value::Object(ref src))) =
                (params.as_object_mut(), &extra)
            {
                for (k, v) in src {
                    dst.insert(k.clone(), v.clone());
                }
            }
            if let Ok(sent) = self.bot.call("sendMessage", &params, 0.0) {
                last_id = sent.get("message_id").and_then(Value::as_i64);
            }
        }
        last_id
    }

    fn fetch_one(&mut self, wait_s: u64) -> Result<Option<Value>, TelegramError> {
        if self.updates.is_empty() {
            let res = self.bot.call(
                "getUpdates",
                &json!({
                    "offset": self.offset,
                    "timeout": wait_s,
                    "allowed_updates": ["message", "callback_query"]
                }),
                wait_s as f64,
            )?;
            if let Some(arr) = res.as_array() {
                for u in arr {
                    if let Some(uid) = u.get("update_id").and_then(Value::as_i64) {
                        if uid + 1 > self.offset {
                            self.offset = uid + 1;
                        }
                    }
                    self.updates.push_back(u.clone());
                }
            }
        }
        Ok(self.updates.pop_front())
    }

    fn is_allowed_msg(&mut self, u: &Value) -> bool {
        let Some(m) = u.get("message") else {
            return false;
        };
        let sender = m.get("from").and_then(|f| f.get("id")).and_then(Value::as_i64);
        let chat_type = m.get("chat").and_then(|c| c.get("type")).and_then(Value::as_str);
        let ok = chat_type == Some("private")
            && sender.is_some_and(|id| id == self.owner || self.guests.contains(&id));
        if !ok {
            self.ignored += 1;
        }
        ok
    }

    fn is_owner_cb(&mut self, u: &Value) -> bool {
        let Some(cq) = u.get("callback_query") else {
            return false;
        };
        let ok = cq.get("from").and_then(|f| f.get("id")).and_then(Value::as_i64) == Some(self.owner);
        if !ok {
            self.ignored += 1;
        }
        ok
    }

    fn answer_cb(&self, cq: &Value, text: &str) {
        if let Some(id) = cq.get("id").and_then(Value::as_str) {
            let _ = self.bot.call("answerCallbackQuery", &json!({ "callback_query_id": id, "text": text }), 0.0);
        }
    }

    fn close_buttons(&mut self, cq: &Value, text: &str) {
        let Some(msg) = cq.get("message") else {
            return;
        };
        let Some(chat_id) = msg.get("chat").and_then(|c| c.get("id")).and_then(Value::as_i64) else {
            return;
        };
        let Some(msg_id) = msg.get("message_id").and_then(Value::as_i64) else {
            return;
        };
        let suffix = self.footer_suffix(chat_id);
        let chunks = split_utf16(text, MAX_TEXT.saturating_sub(suffix.encode_utf16().count()).max(200));
        let first = format!("{}{suffix}", chunks[0]);
        let _ = self.bot.call(
            "editMessageText",
            &json!({ "chat_id": chat_id, "message_id": msg_id, "text": first }),
            0.0,
        );
        for extra in chunks.iter().skip(1) {
            let _ = self.bot.call(
                "sendMessage",
                &json!({ "chat_id": chat_id, "text": format!("{extra}{suffix}") }),
                0.0,
            );
        }
    }

    fn approve_card(&mut self, chat_id: i64, req: ApprovalRequest) -> Choice {
        let mut nb = [0u8; 4];
        rand::thread_rng().fill_bytes(&mut nb);
        let nonce = hex::encode(nb);
        let buttons: Vec<Value> = req
            .choices
            .iter()
            .map(|&c| {
                json!({
                    "text": req.label(c),
                    "callback_data": format!("{}:{nonce}", choice_to_code(c))
                })
            })
            .collect();
        let rows: Vec<Vec<Value>> = buttons.chunks(2).map(|c| c.to_vec()).collect();
        let mut card = req.card();
        if card.chars().count() > CARD_DETAIL + 400 {
            card = format!(
                "{}\n... (cut off)",
                card.chars().take(CARD_DETAIL + 400).collect::<String>()
            );
        }
        let body = format!(
            "Allow this?\n{card}\n\n(No answer in {} min counts as Deny.)",
            APPROVAL_SECONDS / 60
        );
        self.send(chat_id, &body, true, Some(json!({ "reply_markup": { "inline_keyboard": rows } })));

        let deadline = Instant::now() + Duration::from_secs(APPROVAL_SECONDS);
        while Instant::now() < deadline {
            let rem = deadline.saturating_duration_since(Instant::now()).as_secs();
            let wait = rem.clamp(1, POLL_SECONDS);
            // Audit fix: catch transient TelegramError during approval wait instead of aborting turn!
            let update = match self.fetch_one(wait) {
                Ok(u) => u,
                Err(e) => {
                    self.log(&format!("[telegram] poll error during approval: {e}"));
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
            };
            let Some(u) = update else {
                continue;
            };
            if self.is_owner_cb(&u) {
                let cq = u.get("callback_query").cloned().unwrap_or(Value::Null);
                let data = cq.get("data").and_then(Value::as_str).unwrap_or("");
                if data.starts_with("sk:") {
                    if self.callbacks.len() < MAX_QUEUED {
                        self.callbacks.push_back(cq);
                    }
                    continue;
                }
                let (code, got) = data.split_once(':').unwrap_or((data, ""));
                let parsed = code_to_choice(code);
                if got != nonce || parsed.is_none_or(|c| !req.choices.contains(&c)) {
                    self.answer_cb(&cq, "That request has expired.");
                    continue;
                }
                let choice = parsed.unwrap();
                let done = match choice {
                    Choice::Once => "Allowed once",
                    Choice::Session => "Allowed for this conversation",
                    Choice::Always => {
                        if req.skill.is_some() {
                            "Always allowed for this skill"
                        } else {
                            "Always allowed for this action"
                        }
                    }
                    Choice::Deny => "Denied",
                };
                self.answer_cb(&cq, done);
                let fact = req.detail.lines().next().unwrap_or("");
                let closed = if fact.is_empty() {
                    format!("{done}: {}", req.title)
                } else {
                    format!("{done}: {}\n{fact}", req.title)
                };
                self.close_buttons(&cq, &closed);
                return choice;
            }
            if self.is_allowed_msg(&u) && self.pending.len() < MAX_QUEUED {
                if let Some(m) = u.get("message") {
                    self.pending.push_back(m.clone());
                }
            }
        }
        self.send(chat_id, "No answer in time, so that action was denied.", true, None);
        Choice::Deny
    }

    fn wait_out(&mut self, chat_id: i64, user: i64, secs: f64, cycle: usize, total: usize, err: &str) -> bool {
        self.send(
            chat_id,
            &format!("[waiting] Model API unavailable ({err}). Retrying automatically in {secs:.0}s (try {cycle}/{total}). Send /stop to cancel."),
            true,
            None,
        );
        let deadline = Instant::now() + Duration::from_secs_f64(secs.max(1.0));
        while Instant::now() < deadline {
            let rem = deadline.saturating_duration_since(Instant::now()).as_secs();
            let wait = rem.clamp(1, POLL_SECONDS);
            let update = match self.fetch_one(wait) {
                Ok(u) => u,
                Err(_) => {
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
            };
            let Some(u) = update else {
                continue;
            };
            if self.is_allowed_msg(&u) {
                if let Some(m) = u.get("message") {
                    let cmd = m
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .split('@')
                        .next()
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    let from_id = m.get("from").and_then(|f| f.get("id")).and_then(Value::as_i64);
                    if cmd == "/stop" && from_id == Some(user) {
                        self.send(chat_id, "Stopped retrying.", true, None);
                        return false;
                    }
                    if self.pending.len() < MAX_QUEUED {
                        self.pending.push_back(m.clone());
                    }
                }
            } else if self.is_owner_cb(&u) {
                if let Some(cq) = u.get("callback_query") {
                    if cq.get("data").and_then(Value::as_str).unwrap_or("").starts_with("sk:") {
                        if self.callbacks.len() < MAX_QUEUED {
                            self.callbacks.push_back(cq.clone());
                        }
                    } else {
                        self.answer_cb(cq, "That request has expired.");
                    }
                }
            }
        }
        true
    }

    fn send_pending_cards(&mut self, chat_id: i64, recs: &[crate::store::PendingRecord]) {
        for rec in recs {
            let mut card = skills::tools::pending_card(rec, self.s);
            if card.chars().count() > CARD_DETAIL + 400 {
                card = format!(
                    "{}\n... (cut off)",
                    card.chars().take(CARD_DETAIL + 400).collect::<String>()
                );
            }
            let markup = json!({
                "reply_markup": {
                    "inline_keyboard": [[
                        { "text": "Approve", "callback_data": format!("sk:ok:{}", rec.id) },
                        { "text": "Reject", "callback_data": format!("sk:no:{}", rec.id) },
                    ]]
                }
            });
            self.send(chat_id, &card, true, Some(markup));
        }
    }

    fn handle_skill_cb(&mut self, cq: &Value) {
        let data = cq.get("data").and_then(Value::as_str).unwrap_or("");
        let mut parts = data.splitn(3, ':');
        let _ = parts.next();
        let verdict = parts.next().unwrap_or("");
        let pid = parts.next().unwrap_or("");
        if pid.is_empty() {
            self.answer_cb(cq, "That button is broken.");
            return;
        }
        let res = if verdict == "ok" {
            skills::tools::apply_pending(self.s, self.store, pid)
        } else {
            skills::tools::reject_pending(self.store, pid)
        };
        let msg = match res {
            Ok(m) => m,
            Err(e) => e.0,
        };
        let short_toast: String = msg.chars().take(180).collect();
        self.answer_cb(cq, &short_toast);
        self.close_buttons(cq, &msg);
    }

    fn handle_message(&mut self, m: &Value) {
        let Some(chat_id) = m.get("chat").and_then(|c| c.get("id")).and_then(Value::as_i64) else {
            return;
        };
        let Some(user) = m.get("from").and_then(|f| f.get("id")).and_then(Value::as_i64) else {
            return;
        };
        let is_owner = user == self.owner;
        self.last_activity_unix = now_secs();

        let photos = m.get("photo").and_then(Value::as_array).cloned().unwrap_or_default();
        let raw_text = m
            .get("text")
            .or_else(|| m.get("caption"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if raw_text.is_empty() && photos.is_empty() {
            self.send(chat_id, "I can read text and photos for now.", true, None);
            return;
        }
        let text = if raw_text.is_empty() {
            "What is in this image?".to_string()
        } else {
            raw_text
        };

        let (command, arg) = if text.starts_with('/') {
            let mut it = text.splitn(2, |c: char| c.is_whitespace());
            let head = it.next().unwrap_or("");
            let cmd = head.split('@').next().unwrap_or("").to_ascii_lowercase();
            let rest = it.next().unwrap_or("").trim().to_string();
            (cmd, rest)
        } else {
            (String::new(), String::new())
        };

        if command == "/stats" {
            let args: Vec<&str> = arg.split_whitespace().collect();
            if args == ["info"] {
                let state = if self.stats_prefs.enabled(chat_id) { "on" } else { "off" };
                let fields = self.stats_prefs.fields(chat_id);
                // Audit fix: hide owner workdir path from guests in /stats info.
                let info = self.stats.info(&fields, is_owner);
                let msg = format!(
                    "Stats {state}.\n{info}\nPreferences: telegram_stats.json. {}",
                    self.stats_prefs.error
                );
                self.send(chat_id, msg.trim_end(), false, None);
                return;
            }
            let res = if args.is_empty() || args == ["on"] || args == ["off"] {
                let en = if args.is_empty() {
                    !self.stats_prefs.enabled(chat_id)
                } else {
                    args == ["on"]
                };
                self.stats_prefs.set(chat_id, en).map(|_| en).map_err(|e| format!("io: {e}"))
            } else {
                self.stats_prefs
                    .update(chat_id, args[0], &args[1..])
                    .map(|_| self.stats_prefs.enabled(chat_id))
            };
            match res {
                Ok(en) => {
                    let sel = if args.is_empty() || args == ["on"] || args == ["off"] {
                        String::new()
                    } else {
                        let fs = self.stats_prefs.fields(chat_id);
                        format!(
                            " Fields: {}.",
                            if fs.is_empty() { "none".to_string() } else { fs.join(", ") }
                        )
                    };
                    self.send(chat_id, &format!("Stats {}.{sel}", if en { "on" } else { "off" }), true, None);
                }
                Err(e) if e.starts_with("io:") => {
                    self.send(chat_id, "Could not save stats preference; state unchanged.", true, None);
                }
                Err(_) => {
                    self.send(
                        chat_id,
                        "Usage: /stats [on|off|info|reset] or /stats add|remove FIELD...\nFields: mem cpu bat swap up disk",
                        true,
                        None,
                    );
                }
            }
            return;
        }
        if matches!(command.as_str(), "/start" | "/help") {
            self.send(chat_id, if is_owner { HELP } else { GUEST_HELP }, true, None);
            return;
        }
        if command == "/new" {
            let sid = self.new_session(user);
            self.send(chat_id, &format!("Started conversation #{sid}."), true, None);
            return;
        }
        if command == "/stop" {
            self.send(chat_id, "Nothing to stop right now.", true, None);
            return;
        }
        if OWNER_ONLY.contains(&command.as_str()) && !is_owner {
            self.send(chat_id, "That command is for the owner only.", true, None);
            return;
        }
        if command == "/skills" {
            let found = skills::discover(&skills::root(self.s));
            let mut lines: Vec<String> = found
                .into_iter()
                .map(|k| format!("{}/{}: {}", if k.category.is_empty() { "general" } else { &k.category }, k.name, k.description))
                .collect();
            if lines.is_empty() {
                lines.push("No skills yet.".to_string());
            }
            let waiting = self.store.pending().len();
            if waiting > 0 {
                lines.push(format!("\n{waiting} change(s) wait for your OK: /pending"));
            }
            let always = self.store.always_grants();
            if !always.is_empty() {
                lines.push(format!("Always allowed: {}", always.join(", ")));
            }
            self.send(chat_id, &lines.join("\n"), true, None);
            return;
        }
        if command == "/pending" {
            let recs = self.store.pending();
            if recs.is_empty() {
                self.send(chat_id, "No changes are waiting.", true, None);
            } else {
                self.send_pending_cards(chat_id, &recs);
            }
            return;
        }
        if command == "/undo" {
            let msg = if arg.is_empty() {
                "Usage: /undo <skill name>".to_string()
            } else {
                let name = arg.split_whitespace().next().unwrap_or("");
                match skills::tools::undo(self.s, self.store, name) {
                    Ok(m) | Err(skills::SkillError(m)) => m,
                }
            };
            self.send(chat_id, &msg, true, None);
            return;
        }
        if command == "/approvals" {
            let msg = approval::manage(self.store, &arg);
            self.send(chat_id, &msg, true, None);
            return;
        }
        if command == "/memory" {
            let parts: Vec<&str> = arg.split_whitespace().collect();
            let msg = if parts.is_empty() {
                let mut t = memory::owner_view(self.s);
                let w = self.store.pending().iter().filter(|r| r.origin == memory::ORIGIN).count();
                if w > 0 {
                    t.push_str(&format!("\n{w} memory change(s) wait for your OK: /pending"));
                }
                t
            } else if parts.len() == 3 && parts[0] == "forget" {
                match memory::forget(self.s, parts[1], parts[2]) {
                    Ok(m) | Err(m) => m,
                }
            } else {
                "Usage: /memory, or /memory forget user|memory N".to_string()
            };
            self.send(chat_id, &msg, true, None);
            return;
        }
        // Audit fix C1: no `notes` variable shadowing!
        if matches!(command.as_str(), "/notes" | "/note") {
            let msg = notes::owner_command(self.s, &command, &arg);
            self.send(chat_id, &msg, true, None);
            return;
        }
        if command == "/cron" {
            let mut it = arg.splitn(2, |c: char| c.is_whitespace());
            let act = it.next().unwrap_or("list").to_ascii_lowercase();
            let act = if act.is_empty() { "list" } else { act.as_str() };
            let r = it.next().unwrap_or("").trim();
            let msg = match (act, r) {
                ("list", "") => {
                    let j = self.store.cron_jobs();
                    if j.is_empty() {
                        "No scheduled jobs.".to_string()
                    } else {
                        j.iter().map(cron::describe_job).collect::<Vec<_>>().join("\n\n")
                    }
                }
                ("pause", rf) if !rf.is_empty() => match cron::pause(self.store, rf) {
                    Ok(j) => format!("Paused.\n{}", cron::describe_job(&j)),
                    Err(e) => format!("[cron] {e}"),
                },
                ("resume", rf) if !rf.is_empty() => match cron::resume(self.store, rf) {
                    Ok(j) => format!("Resumed.\n{}", cron::describe_job(&j)),
                    Err(e) => format!("[cron] {e}"),
                },
                ("remove", rf) if !rf.is_empty() => match cron::remove(self.store, rf) {
                    Ok(j) => format!("Removed job {} ({}).", j.id, j.name),
                    Err(e) => format!("[cron] {e}"),
                },
                ("run", rf) if !rf.is_empty() => match cron::trigger(self.store, rf) {
                    Ok(j) => format!("Running {} now; its result comes as its own message.", j.name),
                    Err(e) => format!("[cron] {e}"),
                },
                _ => "Usage: /cron, or /cron pause|resume|run|remove JOB".to_string(),
            };
            self.send(chat_id, &msg, true, None);
            return;
        }

        let image_data_url = if let Some(largest) = photos.last() {
            let Some(fid) = largest.get("file_id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
                self.send(chat_id, "[error] Telegram photo has no file ID.", true, None);
                return;
            };
            match self.bot.photo_data_url(fid) {
                Ok(u) => Some(u),
                Err(e) => {
                    self.send(chat_id, &format!("[error] Could not fetch photo: {e}"), true, None);
                    return;
                }
            }
        } else {
            None
        };

        let mut api_text: Option<String> = None;
        let mut step_limit: Option<usize> = None;
        if command == "/learn" {
            if self.s.is_local() {
                self.send(chat_id, learn::LOCAL_REFUSAL, true, None);
                return;
            }
            api_text = Some(learn::build_prompt(self.s, &arg));
            step_limit = Some(LEARN_STEPS);
        }

        // Audit fix: peek cron notes and ONLY consume them after run_turn succeeds!
        let (cron_note_count, cron_note_block) = if is_owner && !self.s.is_local() {
            cron::peek_notes(self.store)
        } else {
            (0, String::new())
        };
        if cron_note_count > 0 {
            let base = api_text.as_deref().unwrap_or(&text);
            api_text = Some(format!("{cron_note_block}\n\n{base}"));
        }

        let sid = self.session_for(user);
        let _ = self.bot.call("sendChatAction", &json!({ "chat_id": chat_id, "action": "typing" }), 0.0);

        let s_ref = self.s;
        let store_ref = self.store;
        let client_ref = self.client;
        let key_ref = self.api_key.clone();

        // Execute agent turn with safe RefCell sharing across non-reentrant callbacks
        // (approve, on_event, and autorecover never invoke each other).
        let bridge_cell = std::cell::RefCell::new(&mut *self);
        let (reply_res, tools_ok, mem_notes, note_changes, review_due, mem_review_due) = {
            let mut approve_cb = |req: ApprovalRequest| -> Choice {
                let mut b = bridge_cell.borrow_mut();
                if is_owner {
                    b.approve_card(chat_id, req)
                } else {
                    b.log(&format!("[telegram] refused risky tool for guest {user}: {}", req.summary));
                    Choice::Deny
                }
            };
            let mut on_event = |kind: &str, detail: &str| {
                if matches!(kind, "retry" | "wait" | "guard" | "notice") {
                    let ts = Local::now().format("%Y-%m-%d %H:%M:%S");
                    println!("{ts} [telegram] {kind}: {detail}");
                }
                if kind == "wait" {
                    let b = bridge_cell.borrow();
                    let _ = b.bot.call(
                        "sendMessage",
                        &json!({ "chat_id": chat_id, "text": format!("[waiting] {detail}") }),
                        0.0,
                    );
                }
            };
            let mut recover_cb = |secs: f64, cycle: usize, total: usize, err: &str| -> bool {
                bridge_cell
                    .borrow_mut()
                    .wait_out(chat_id, user, secs, cycle, total, err)
            };
            let mut agent = Agent::new(
                s_ref,
                &key_ref,
                store_ref,
                client_ref,
                sid,
                &mut approve_cb,
                &mut on_event,
            );
            agent.hard_stop = true;
            agent.guest = !is_owner;
            agent.autorecover = Some(&mut recover_cb);
            let res = agent.run_turn(&text, api_text.as_deref(), step_limit, image_data_url);
            (
                res,
                agent.tools_ok.clone(),
                agent.memory_notes.clone(),
                agent.note_changes.clone(),
                agent.review_due,
                agent.memory_review_due,
            )
        };
        drop(bridge_cell);

        let reply = match reply_res {
            Ok(r) => {
                if cron_note_count > 0 {
                    cron::consume_notes(self.store, cron_note_count);
                }
                r
            }
            Err(e) => {
                self.send(chat_id, &format!("[error] {e}"), true, None);
                return;
            }
        };

        let mut summary_prefix = String::new();
        let used: Vec<&str> = {
            let mut seen = HashSet::new();
            tools_ok
                .iter()
                .map(String::as_str)
                .filter(|t| !matches!(*t, "memory" | "note_write" | "note_edit" | "note_move" | "note_trash"))
                .filter(|t| seen.insert(*t))
                .collect()
        };
        if !used.is_empty() {
            summary_prefix.push_str(&format!("[used {}]\n", used.join(", ")));
        }
        for n in mem_notes {
            summary_prefix.push_str(&format!("[remembered] {n}\n"));
        }
        for n in note_changes {
            summary_prefix.push_str(&format!("[note] {n}\n"));
        }
        let full_reply = format!("{summary_prefix}{reply}");
        self.send(chat_id, &full_reply, true, None);

        if is_owner && (review_due || mem_review_due) && !self.s.is_local() {
            let _ = self.bot.call("sendChatAction", &json!({ "chat_id": chat_id, "action": "typing" }), 0.0);
            let rr = review::run(
                self.s,
                self.api_key.as_str(),
                self.store,
                self.client,
                sid,
                false,
                review_due,
                mem_review_due,
            );
            let sum = rr.summary();
            self.log(&format!("[telegram] {sum}"));
            if rr.has_news() {
                self.send(chat_id, &sum, true, None);
            }
            if !rr.staged.is_empty() {
                let staged_recs: Vec<_> = self
                    .store
                    .pending()
                    .into_iter()
                    .filter(|r| rr.staged.contains(&r.id))
                    .collect();
                self.send_pending_cards(chat_id, &staged_recs);
            }
        }
        self.last_activity_unix = now_secs();
    }

    fn housekeeping(&mut self) {
        while let Some(cq) = self.callbacks.pop_front() {
            self.handle_skill_cb(&cq);
        }
        // Audit fix: skip cron & curator when running local profile.
        if !self.s.is_local() {
            let owner = self.owner;
            let bot_ref = &self.bot;
            let mut runner = cron::Runner {
                s: self.s,
                api_key: &self.api_key,
                store: self.store,
                client: self.client,
                deliver: Some(Box::new(move |msg: &str| {
                    let mut last_id = None;
                    for chunk in split_utf16(msg, MAX_TEXT) {
                        if let Ok(sent) = bot_ref.call("sendMessage", &json!({ "chat_id": owner, "text": chunk }), 0.0) {
                            last_id = sent.get("message_id").and_then(Value::as_i64);
                        }
                    }
                    last_id
                })),
                log: Box::new(|line: &str| {
                    let ts = Local::now().format("%Y-%m-%d %H:%M:%S");
                    println!("{ts} [cron] {line}");
                }),
                watch: None,
            };
            let _ = cron::tick(&mut runner);
            drop(runner);

            let notices = jobs::collect(self.s);
            for msg in notices {
                if self.send(self.owner, &msg, true, None).is_some() {
                    cron::add_note(self.store, &msg);
                } else {
                    self.log("[telegram] could not deliver background job notice");
                }
            }

            // Audit fix: wall-clock idle time survives Android Doze sleep!
            let idle_s = (now_secs() - self.last_activity_unix).max(0.0);
            if let Some(report) = curator::maybe_run(self.s, self.store, idle_s, now_secs()) {
                self.log(&format!("[telegram] {}", report.text));
                if report.has_work {
                    self.send(self.owner, &report.text, true, None);
                }
            }
        }
    }

    fn poll_wait(&self) -> u64 {
        if self.s.is_local() {
            return POLL_SECONDS;
        }
        let mut wait = POLL_SECONDS;
        if let Some(due) = cron::seconds_until_due(self.store) {
            wait = wait.min((due.ceil() as u64).max(1));
        }
        if jobs::any_running(self.s) {
            wait = wait.min(JOB_CHECK_SECONDS);
        }
        wait.max(1)
    }

    fn publish_menu(&self) {
        let guest: Vec<Value> = MENU
            .iter()
            .filter(|(_, _, owner_only)| !owner_only)
            .map(|(c, d, _)| json!({ "command": c, "description": d }))
            .collect();
        let full: Vec<Value> = MENU
            .iter()
            .map(|(c, d, _)| json!({ "command": c, "description": d }))
            .collect();
        let _ = self.bot.call("setMyCommands", &json!({ "commands": guest }), 0.0);
        let _ = self.bot.call(
            "setMyCommands",
            &json!({ "commands": full, "scope": { "type": "chat", "chat_id": self.owner } }),
            0.0,
        );
    }

    pub fn run_forever(&mut self) -> i32 {
        let mut backoff = 5u64;
        // Audit fix C2: `getMe` and `publish_menu` are INSIDE the retry loop so
        // termux-boot survives starting before Wi-Fi/cellular comes up!
        loop {
            match self.bot.call("getMe", &json!({}), 0.0) {
                Ok(me) => {
                    self.publish_menu();
                    let uname = me.get("username").and_then(Value::as_str).unwrap_or("bot");
                    let who = if self.guests.is_empty() {
                        format!("owner {}", self.owner)
                    } else {
                        format!("owner {} and {} guest(s)", self.owner, self.guests.len())
                    };
                    self.log(&format!("Telegram bridge running as @{uname}; answering only {who}. Ctrl-C stops it."));
                    break;
                }
                Err(e) => {
                    self.log(&format!("[telegram] startup {e}; retrying in {backoff}s"));
                    std::thread::sleep(Duration::from_secs(backoff));
                    backoff = (backoff * 2).min(300);
                }
            }
        }

        if !self.s.is_local() {
            let owner = self.owner;
            let bot_ref = &self.bot;
            let mut runner = cron::Runner {
                s: self.s,
                api_key: &self.api_key,
                store: self.store,
                client: self.client,
                deliver: Some(Box::new(move |msg: &str| {
                    bot_ref
                        .call("sendMessage", &json!({ "chat_id": owner, "text": msg }), 0.0)
                        .ok()
                        .and_then(|v| v.get("message_id").and_then(Value::as_i64))
                })),
                log: Box::new(|line: &str| {
                    let ts = Local::now().format("%Y-%m-%d %H:%M:%S");
                    println!("{ts} [cron] {line}");
                }),
                watch: None,
            };
            for r in cron::recover(&mut runner) {
                println!("Recovered interrupted cron run {} of job {}", r.id, r.job_id);
            }
        }

        backoff = 5;
        loop {
            while let Some(msg) = self.pending.pop_front() {
                self.handle_message(&msg);
            }
            self.housekeeping();
            let wait = self.poll_wait();
            match self.fetch_one(wait) {
                Ok(Some(u)) => {
                    if self.is_allowed_msg(&u) {
                        if let Some(m) = u.get("message") {
                            self.handle_message(m);
                        }
                    } else if self.is_owner_cb(&u) {
                        if let Some(cq) = u.get("callback_query") {
                            if cq.get("data").and_then(Value::as_str).unwrap_or("").starts_with("sk:") {
                                self.handle_skill_cb(cq);
                            } else {
                                self.answer_cb(cq, "That request has expired.");
                            }
                        }
                    }
                    backoff = 5;
                }
                Ok(None) => {
                    backoff = 5;
                }
                Err(e) => {
                    self.log(&format!("[telegram] {e}; retrying in {backoff}s"));
                    std::thread::sleep(Duration::from_secs(backoff));
                    backoff = (backoff * 2).min(300);
                }
            }
        }
    }
}

pub fn run(s: &Settings) -> Result<i32, ConfigError> {
    let (token, owner) = load_telegram_config(s)?;
    let guests = load_guests(s, owner)?;
    let api_key = load_api_key(s)?;
    let store = Store::open(&s.db_path())
        .map_err(|e| ConfigError(format!("cannot open history database: {e}")))?;
    let client = ProviderClient::new(s.request_timeout);
    let mut bridge = Bridge::new(s, Bot::new(token, API, 15.0), owner, guests, api_key, &store, &client);
    Ok(bridge.run_forever())
}
