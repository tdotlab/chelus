use std::io::{self, Read};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use rand::Rng;
use serde_json::{json, Value};

use crate::config::Settings;
use crate::store::now_secs;
use crate::stream::{self, Delta, Live};
use crate::wires::{self, Refused};

pub const RETRY_AFTER_CAP_S: f64 = 600.0;
pub const BACKOFF_BASE_S: f64 = 2.0;
pub const BACKOFF_MAX_S: f64 = 60.0;
pub const LONG_WAIT_S: f64 = 60.0;
pub const RESPONSE_MAX_BYTES: usize = 2 * 1024 * 1024;

/// What went wrong, for callers that choose a screen or a next step by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Offline,
    Timeout,
    SignedOut,
    KeyRejected,
    NoCredit,
    RateLimited,
    ProviderDown,
    ProviderRefused,
    Busy,
    Stopped,
    Internal,
}

#[derive(Debug, Clone)]
pub struct ProviderError {
    pub message: String,
    pub retryable: bool,
    pub transient: bool,
    pub retry_after: Option<f64>,
    pub kind: ErrorKind,
}

impl std::fmt::Display for ProviderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ProviderError {}

impl ProviderError {
    pub fn permanent(msg: impl Into<String>) -> Self {
        Self {
            message: msg.into(),
            retryable: false,
            transient: false,
            retry_after: None,
            kind: ErrorKind::Internal,
        }
    }

    pub fn of(mut self, kind: ErrorKind) -> Self {
        self.kind = kind;
        self
    }

    pub fn retryable(msg: impl Into<String>, transient: bool, retry_after: Option<f64>) -> Self {
        Self {
            message: msg.into(),
            retryable: true,
            transient,
            retry_after,
            kind: ErrorKind::ProviderDown,
        }
    }
}

pub fn jittered_backoff(attempt: usize, base: f64, cap: f64, jitter: f64) -> f64 {
    let exp = attempt.saturating_sub(1).min(16) as i32;
    let delay = (base * 2.0f64.powi(exp)).min(cap);
    let j = rand::thread_rng().gen_range(0.0..=jitter * delay);
    delay + j
}

pub fn parse_retry_after(raw: Option<&str>) -> Option<f64> {
    let text = raw?.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(v) = text.parse::<f64>() {
        if v.is_finite() {
            return Some(v.max(0.0));
        }
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc2822(text) {
        let secs = (dt.with_timezone(&Utc) - Utc::now()).num_milliseconds() as f64 / 1000.0;
        return Some(secs.max(0.0));
    }
    None
}

fn api_message(msg: &Value, thinking: bool) -> Value {
    let Some(obj) = msg.as_object() else {
        return msg.clone();
    };
    let mut out = serde_json::Map::new();
    for k in ["role", "content", "tool_calls", "tool_call_id", "name"] {
        if let Some(v) = obj.get(k) {
            out.insert(k.to_string(), v.clone());
        }
    }
    let role = obj.get("role").and_then(Value::as_str).unwrap_or("");
    if role == "user" {
        if let Some(ac) = obj.get("api_content") {
            if !ac.is_null() {
                out.insert("content".to_string(), ac.clone());
            }
        }
    }
    if role == "assistant" {
        let has_calls = out
            .get("tool_calls")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty());
        let empty_content = out
            .get("content")
            .and_then(Value::as_str)
            .is_some_and(str::is_empty);
        if has_calls && empty_content {
            out.insert("content".to_string(), Value::Null);
        }
        if thinking {
            let rc = obj
                .get("reasoning_content")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(" ");
            out.insert("reasoning_content".to_string(), Value::String(rc.to_string()));
        }
    }
    Value::Object(out)
}

pub fn build_payload(
    s: &Settings,
    messages: &[Value],
    tools: &[Value],
    max_tokens: Option<i64>,
) -> Value {
    let deepseek = s.provider == "deepseek";
    let shaped: Vec<Value> = messages
        .iter()
        .map(|m| api_message(m, s.thinking && deepseek))
        .collect();
    let mut payload = json!({
        "model": s.model,
        "messages": shaped,
        "max_tokens": max_tokens.unwrap_or(s.max_tokens),
        "stream": false,
    });
    let map = payload.as_object_mut().unwrap();
    if s.temperature >= 0.0 && s.temperature.is_finite() {
        map.insert("temperature".to_string(), json!(s.temperature));
    }
    // Audit fix: only send llama-server chat_template_kwargs for local OpenAI-compatible servers.
    if s.is_local() && s.provider == "openai" {
        map.insert(
            "chat_template_kwargs".to_string(),
            json!({ "enable_thinking": s.thinking }),
        );
    }
    if deepseek {
        map.insert(
            "thinking".to_string(),
            json!({ "type": if s.thinking { "enabled" } else { "disabled" } }),
        );
        if s.thinking {
            map.insert(
                "reasoning_effort".to_string(),
                Value::String(s.reasoning_effort.clone()),
            );
        }
    }
    if !tools.is_empty() {
        map.insert("tools".to_string(), Value::Array(tools.to_vec()));
    }
    payload
}

/// A connection that sat idle longer than this is not used again. Mobile networks and home routers
/// forget quiet connections, and a device that slept comes back with ones that are dead at the other
/// end. A new handshake costs less than finding that out.
const IDLE_MAX_S: f64 = 45.0;

/// HTTP/1.1 keep-alive client. Steps of one turn share a TLS connection, which small processors feel.
pub struct ProviderClient {
    timeout: Duration,
    line: Mutex<Line>,
    /// Settings a model turned down, so that they aren't sent to it again.
    refused: Refused,
}

struct Line {
    agent: ureq::Agent,
    /// Wall-clock time of the last use, because a monotonic clock stops while the device sleeps.
    /// None until something has gone over it.
    last: Option<f64>,
    /// `stream::wakes()` when the agent was made.
    wakes: usize,
}

fn new_agent(t: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(t.min(Duration::from_secs(30)))
        .timeout_read(t)
        .timeout_write(t)
        .build()
}

impl ProviderClient {
    pub fn new(timeout_s: f64) -> Self {
        let timeout = Duration::from_secs_f64(timeout_s.clamp(1.0, 1800.0));
        let line = Line { agent: new_agent(timeout), last: None, wakes: stream::wakes() };
        Self { timeout, line: Mutex::new(line), refused: Refused::default() }
    }

    /// The agent to send the next request with, and whether it may hold an old connection.
    fn agent(&self) -> (ureq::Agent, bool) {
        let mut l = self.line.lock().unwrap_or_else(PoisonError::into_inner);
        let (now, wakes) = (now_secs(), stream::wakes());
        // An age below zero means the clock was set back, so nothing is known about it.
        let stale = l.last.is_some_and(|t| !(0.0..=IDLE_MAX_S).contains(&(now - t)));
        if stale || l.wakes != wakes {
            *l = Line { agent: new_agent(self.timeout), last: None, wakes };
        }
        (l.agent.clone(), l.last.is_some())
    }

    fn used(&self) {
        self.line.lock().unwrap_or_else(PoisonError::into_inner).last = Some(now_secs());
    }

    /// Drops every open connection.
    fn renew(&self) {
        let fresh = Line { agent: new_agent(self.timeout), last: None, wakes: stream::wakes() };
        *self.line.lock().unwrap_or_else(PoisonError::into_inner) = fresh;
    }

    pub fn chat(
        &self,
        s: &Settings,
        api_key: &str,
        messages: &[Value],
        tools: &[Value],
        max_tokens: Option<i64>,
        on_retry: &mut dyn FnMut(usize, usize, f64, &str),
    ) -> Result<Value, ProviderError> {
        self.chat_with(s, api_key, messages, tools, max_tokens, on_retry, None)
    }

    /// Like `chat`; with `live`, the reply is handed out while it is written and a stop takes
    /// effect at once, also during a wait between tries.
    #[allow(clippy::too_many_arguments)]
    pub fn chat_with(
        &self,
        s: &Settings,
        api_key: &str,
        messages: &[Value],
        tools: &[Value],
        max_tokens: Option<i64>,
        on_retry: &mut dyn FnMut(usize, usize, f64, &str),
        mut live: Option<&mut Live<'_>>,
    ) -> Result<Value, ProviderError> {
        // The services Chelus knows by name are always read as they write: long thinking would
        // run into the time limit of a request that is answered in one piece.
        if live.is_none() && wires::of(s).is_some() {
            let never = AtomicBool::new(false);
            let mut quiet = Live { cancel: &never, on_delta: &mut |_| {}, on_wait: &mut |_, _, _, _| {} };
            return self.chat_with(s, api_key, messages, tools, max_tokens, on_retry, Some(&mut quiet));
        }
        let max_retries = s.api_max_retries.max(0) as usize;
        let mut attempt = 0usize;
        let mut quiet = true;
        loop {
            stream::trying();
            let (agent, old) = self.agent();
            let res = match live.as_deref_mut() {
                Some(l) => self.chat_live(&agent, s, api_key, messages, tools, max_tokens, l),
                None => self.chat_once(&agent, s, api_key, messages, tools, max_tokens),
            };
            self.used();
            match res {
                Ok(msg) => return Ok(msg),
                // The other end had hung up on a connection kept from before. That says nothing
                // about the network, so it is not a failed try: go again at once on a new one.
                Err(e) if old && quiet && e.retryable && e.kind == ErrorKind::Offline => {
                    quiet = false;
                    self.renew();
                }
                Err(e) => {
                    if !e.retryable || attempt >= max_retries {
                        if attempt > 0 {
                            return Err(ProviderError {
                                message: format!("{} (gave up after {attempt} retries)", e.message),
                                retryable: e.retryable,
                                transient: e.transient,
                                retry_after: e.retry_after,
                                kind: e.kind,
                            });
                        }
                        return Err(e);
                    }
                    attempt += 1;
                    quiet = false;
                    let gone = matches!(e.kind, ErrorKind::Offline | ErrorKind::Timeout);
                    if gone {
                        self.renew();
                    }
                    let wait = match e.retry_after {
                        Some(ra) => ra.min(RETRY_AFTER_CAP_S),
                        None => jittered_backoff(attempt, BACKOFF_BASE_S, BACKOFF_MAX_S, 0.5),
                    };
                    on_retry(attempt, max_retries, wait, &e.message);
                    match live.as_deref_mut() {
                        Some(l) => {
                            (l.on_wait)(attempt, max_retries, wait, &e);
                            let on = if gone { stream::pause_or_wake(l.cancel, wait) } else { stream::pause(l.cancel, wait) };
                            if !on {
                                return Err(stream::stopped());
                            }
                        }
                        None => std::thread::sleep(Duration::from_secs_f64(wait.max(0.0))),
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn chat_live(
        &self,
        agent: &ureq::Agent,
        s: &Settings,
        api_key: &str,
        messages: &[Value],
        tools: &[Value],
        max_tokens: Option<i64>,
        live: &mut Live<'_>,
    ) -> Result<Value, ProviderError> {
        let mut started = false;
        let agent = agent.clone();
        let res = {
            let on_delta = &mut *live.on_delta;
            let mut watch = |d: Delta<'_>| {
                started = true;
                on_delta(d);
            };
            let mut inner = Live { cancel: live.cancel, on_delta: &mut watch, on_wait: &mut *live.on_wait };
            if let Some(p) = wires::of(s) {
                let refused = Arc::clone(&self.refused);
                wires::ask(agent, refused, p, s, api_key, messages, tools, max_tokens, &mut inner)
            } else if s.is_codex() {
                let body = encode(&build_codex_payload(s, messages, tools))?;
                let s = s.clone();
                stream::codex(move || codex_open(&agent, &s, &body, true), &mut inner, parse_codex_sse)
            } else {
                let mut payload = build_payload(s, messages, tools, max_tokens);
                payload["stream"] = Value::Bool(true);
                payload["stream_options"] = json!({ "include_usage": true });
                let (base, key) = (s.base_url.clone(), api_key.to_string());
                stream::chat_completions(move || open_stream(&agent, &base, &key, payload), &mut inner)
            }
        };
        if res.is_err() && started {
            (live.on_delta)(Delta::Reset);
        }
        res
    }

    fn chat_once(
        &self,
        agent: &ureq::Agent,
        s: &Settings,
        api_key: &str,
        messages: &[Value],
        tools: &[Value],
        max_tokens: Option<i64>,
    ) -> Result<Value, ProviderError> {
        if s.is_codex() {
            return self.chat_once_codex(agent, s, messages, tools);
        }
        let url = format!("{}/chat/completions", s.base_url.trim_end_matches('/'));
        let body = encode(&build_payload(s, messages, tools, max_tokens))?;

        let deadline = Instant::now() + Duration::from_secs_f64(s.request_deadline.max(1.0));
        let mut req = agent
            .post(&url)
            .set("Content-Type", "application/json")
            .set("Accept", "application/json")
            .timeout(Duration::from_secs_f64(s.request_timeout.max(1.0)));
        if !api_key.is_empty() {
            req = req.set("Authorization", &format!("Bearer {api_key}"));
        }

        let resp = match req.send_string(&body) {
            Ok(r) => r,
            Err(ureq::Error::Status(code, r)) => {
                return Err(http_error(code, r));
            }
            Err(ureq::Error::Transport(t)) => return Err(transport_error(&s.base_url, &t)),
        };

        let raw = read_until(resp.into_reader(), deadline, s.request_deadline)?;
        parse_and_validate_response(&raw)
    }
}

pub(crate) fn encode(payload: &Value) -> Result<String, ProviderError> {
    serde_json::to_string(payload)
        .map_err(|e| ProviderError::permanent(format!("failed to encode request: {e}")))
}

pub(crate) fn transport_error(base_url: &str, t: &ureq::Transport) -> ProviderError {
    let msg = t.to_string();
    let low = msg.to_ascii_lowercase();
    if low.contains("certificate") || (low.contains("tls") && low.contains("verify")) {
        return ProviderError::permanent(format!(
            "TLS certificate check failed for {base_url}: {msg}. Check this device's date and time."
        ))
        .of(ErrorKind::Offline);
    }
    let connecting = matches!(t.kind(), ureq::ErrorKind::Dns | ureq::ErrorKind::ConnectionFailed);
    let kind = if low.contains("timed out") && !connecting {
        ErrorKind::Timeout
    } else {
        ErrorKind::Offline
    };
    ProviderError::retryable(format!("could not reach {base_url}: {msg}"), true, None).of(kind)
}

/// Opens a streamed chat-completions request. A server that rejects `stream_options`, or streaming
/// itself, is asked again without it.
fn open_stream(
    agent: &ureq::Agent,
    base_url: &str,
    api_key: &str,
    mut payload: Value,
) -> Result<ureq::Response, ProviderError> {
    let url = format!("{}/chat/completions", base_url.trim_end_matches('/'));
    loop {
        let mut req = agent
            .post(&url)
            .set("Content-Type", "application/json")
            .set("Accept", "text/event-stream, application/json")
            .set("Accept-Encoding", "identity");
        if !api_key.is_empty() {
            req = req.set("Authorization", &format!("Bearer {api_key}"));
        }
        let err = match req.send_string(&encode(&payload)?) {
            Ok(r) => return Ok(r),
            Err(ureq::Error::Status(code, r)) => {
                let e = http_error(code, r);
                if !matches!(code, 400 | 422) || !e.message.to_ascii_lowercase().contains("stream") {
                    return Err(e);
                }
                e
            }
            Err(ureq::Error::Transport(t)) => return Err(transport_error(base_url, &t)),
        };
        let map = payload.as_object_mut().unwrap();
        if map.remove("stream_options").is_none()
            && map.insert("stream".to_string(), Value::Bool(false)) == Some(Value::Bool(false))
        {
            return Err(err);
        }
    }
}

fn read_until(
    mut reader: impl Read,
    deadline: Instant,
    total: f64,
) -> Result<Vec<u8>, ProviderError> {
    let mut out = Vec::new();
    let mut buf = [0u8; 32_768];
    loop {
        if Instant::now() > deadline {
            return Err(ProviderError::retryable(
                format!("model request took longer than {total}s in total"),
                true,
                None,
            )
            .of(ErrorKind::Timeout));
        }
        match reader.read(&mut buf) {
            Ok(0) => return Ok(out),
            Ok(n) => {
                if out.len() + n > RESPONSE_MAX_BYTES {
                    return Err(ProviderError::retryable(
                        format!("model response exceeded {RESPONSE_MAX_BYTES} bytes"),
                        true,
                        None,
                    ));
                }
                out.extend_from_slice(&buf[..n]);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                return Err(ProviderError::retryable(
                    format!("network error reading model response: {e}"),
                    true,
                    None,
                )
                .of(ErrorKind::Offline));
            }
        }
    }
}

/// Sorts an error by its HTTP status, the service's own word for it and its text. Services differ
/// in which of the three they use to say that a key is wrong or the money is gone.
pub(crate) fn classify_error(
    code: u16,
    word: &str,
    detail: &str,
    message: String,
    retry_after: Option<f64>,
) -> ProviderError {
    let word = word.to_ascii_lowercase();
    let text = detail.to_ascii_lowercase();
    let word_has = |list: &[&str]| list.iter().any(|w| word.contains(w));
    let text_has = |list: &[&str]| list.iter().any(|w| text.contains(w));
    let bad_key = code == 401
        || (matches!(code, 400 | 403)
            && (word_has(&["api_key_invalid", "invalid_api_key"])
                || text_has(&["api key not valid", "incorrect api key", "invalid api key", "invalid x-api-key"])));
    let no_credit = code == 402
        || word_has(&["insufficient_quota", "billing_error", "exceeded_current_quota", "enforced_spend_limit"])
        || word.split(' ').any(|w| w == "1113")
        || (matches!(code, 400 | 403 | 429)
            && text_has(&[
                "credit balance",
                "insufficient balance",
                "insufficient credit",
                "spending limit",
                "used all available credits",
                "purchase more credits",
            ]));
    let kind = if no_credit {
        ErrorKind::NoCredit
    } else if bad_key {
        ErrorKind::KeyRejected
    } else {
        match code {
            408 => ErrorKind::Timeout,
            429 => ErrorKind::RateLimited,
            c if c >= 500 => ErrorKind::ProviderDown,
            // The model wrote a call its service couldn't read; the next try mostly works.
            400 if word_has(&["tool_use_failed"]) => ErrorKind::ProviderDown,
            _ => ErrorKind::ProviderRefused,
        }
    };
    let retryable = matches!(kind, ErrorKind::Timeout | ErrorKind::RateLimited | ErrorKind::ProviderDown);
    ProviderError {
        message,
        retryable,
        transient: retryable && (code == 408 || code >= 500),
        retry_after,
        kind,
    }
}

/// What a service said in the body of an error: its word for it, the text, and how long to wait.
fn read_error(body: &[u8]) -> (String, String, Option<f64>) {
    let secs = |v: &Value| {
        v.as_f64().or_else(|| v.as_str().and_then(|s| parse_retry_after(Some(s)))).filter(|v| v.is_finite())
    };
    let clip = |t: &str| t.chars().take(300).collect::<String>();
    let mut v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    if let Value::Array(list) = &mut v {
        // Google wraps it in a list.
        v = list.first_mut().map(Value::take).unwrap_or(Value::Null);
    }
    let Some(top) = v.as_object() else {
        return Default::default();
    };
    let err = top.get("error").filter(|e| !e.is_null()).unwrap_or(&v);
    let mut word = String::new();
    for w in ["code", "type", "status"].iter().filter_map(|k| err.get(k)) {
        word.push_str(&w.as_str().map_or_else(|| w.to_string(), str::to_string));
        word.push(' ');
    }
    if let Some(c) = err.pointer("/details/error_code").and_then(Value::as_str) {
        word.push_str(c);
    }
    let mut text = match err.get("message").or_else(|| err.get("detail")) {
        Some(Value::String(t)) => clip(t),
        Some(Value::Null) | None => err.as_str().map(clip).unwrap_or_default(),
        Some(other) => clip(&other.to_string()),
    };
    // OpenRouter passes on what the service behind it said.
    if let Some(raw) = err.pointer("/metadata/raw").and_then(Value::as_str).filter(|r| !r.trim().is_empty()) {
        let inner = serde_json::from_str::<Value>(raw).ok();
        let said = inner
            .as_ref()
            .and_then(|i| i.pointer("/error/message").or_else(|| i.get("message")))
            .and_then(Value::as_str)
            .unwrap_or(raw);
        let who = err.pointer("/metadata/provider_name").and_then(Value::as_str).unwrap_or("the provider");
        text = clip(&format!("{text}; {who} said: {said}"));
    }
    let wait = err.get("retry_after").and_then(secs).or_else(|| top.get("retry_after").and_then(secs)).or_else(|| {
        // Google: {"details": [{"retryDelay": "34s"}]}
        let list = err.get("details")?.as_array()?;
        let raw = list.iter().find_map(|d| d.get("retryDelay")?.as_str())?;
        raw.strip_suffix('s')?.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0)
    });
    (word.trim().to_string(), text, wait)
}

pub(crate) fn http_error(code: u16, resp: ureq::Response) -> ProviderError {
    let header_ra = parse_retry_after(resp.header("Retry-After"));
    let mut buf = Vec::new();
    let _ = resp.into_reader().take(8192).read_to_end(&mut buf);
    let (word, detail, body_ra) = read_error(&buf);
    let mut e = classify_error(code, &word, &detail, String::new(), header_ra.or(body_ra));
    let hint = match (e.kind, code) {
        (ErrorKind::KeyRejected, _) => ": the API key was rejected (check the key file in ~/.config/chelus)",
        (ErrorKind::NoCredit, _) => ": the provider account is out of balance",
        (_, 429) => ": rate limited by the provider",
        (_, c) if c >= 500 => ": provider server error",
        _ => "",
    };
    e.message = format!("model API returned HTTP {code}{hint}");
    if !detail.is_empty() {
        e.message.push_str(&format!(" ({detail})"));
    }
    e
}

pub fn parse_and_validate_response(raw: &[u8]) -> Result<Value, ProviderError> {
    let preview: String = String::from_utf8_lossy(&raw[..raw.len().min(300)]).into_owned();
    let data: Value = serde_json::from_slice(raw).map_err(|_| unexpected(&preview))?;
    validate_response(&data, &preview)
}

pub(crate) fn unexpected(preview: &str) -> ProviderError {
    ProviderError::retryable(
        format!("unexpected response from model API: {preview:?}"),
        true,
        None,
    )
}

pub(crate) fn validate_response(data: &Value, preview: &str) -> Result<Value, ProviderError> {
    let bad = || unexpected(preview);
    let choice = data
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .ok_or_else(bad)?;
    let message = choice
        .get("message")
        .and_then(Value::as_object)
        .ok_or_else(bad)?;
    for field in ["content", "reasoning_content"] {
        if let Some(v) = message.get(field) {
            if !v.is_null() && !v.is_string() {
                return Err(bad());
            }
        }
    }
    let mut normalized_calls = Vec::new();
    if let Some(calls_val) = message.get("tool_calls") {
        if !calls_val.is_null() {
            let calls = calls_val.as_array().ok_or_else(bad)?;
            for tc in calls {
                let tc_obj = tc.as_object().ok_or_else(bad)?;
                let id = tc_obj
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(bad)?;
                let fn_obj = tc_obj
                    .get("function")
                    .and_then(Value::as_object)
                    .ok_or_else(bad)?;
                let name = fn_obj
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(bad)?;
                let args_str = match fn_obj.get("arguments") {
                    None | Some(Value::Null) => "{}",
                    Some(Value::String(s)) => {
                        if s.is_empty() {
                            "{}"
                        } else {
                            s.as_str()
                        }
                    }
                    Some(_) => return Err(bad()),
                };
                normalized_calls.push(json!({
                    "id": id,
                    "type": "function",
                    "function": { "name": name, "arguments": args_str }
                }));
            }
        }
    }
    let mut out = serde_json::Map::new();
    out.insert("role".to_string(), Value::String("assistant".to_string()));
    out.insert(
        "content".to_string(),
        message.get("content").cloned().unwrap_or(Value::Null),
    );
    if !normalized_calls.is_empty() {
        out.insert("tool_calls".to_string(), Value::Array(normalized_calls));
    }
    if let Some(rc) = message
        .get("reasoning_content")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        out.insert("reasoning_content".to_string(), Value::String(rc.to_string()));
    }
    out.insert(
        "_finish_reason".to_string(),
        choice.get("finish_reason").cloned().unwrap_or(Value::Null),
    );
    out.insert(
        "_usage".to_string(),
        data.get("usage").cloned().unwrap_or(Value::Null),
    );
    Ok(Value::Object(out))
}

// ---- ChatGPT / Codex Responses API (SSE) adapter ----

fn clamp_call_id(id: &str) -> String {
    if id.len() <= 64 {
        id.to_string()
    } else {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(id.as_bytes());
        format!("call_{}", &hex::encode(h.finalize())[..32])
    }
}

/// Gives each tool call an id the service accepts, and its result the same one.
pub(crate) struct WireCallIds {
    clean: fn(&str) -> String,
    seen: std::collections::HashMap<String, usize>,
    queues: std::collections::HashMap<String, std::collections::VecDeque<String>>,
}

impl WireCallIds {
    pub(crate) fn with(clean: fn(&str) -> String) -> Self {
        Self {
            clean,
            seen: std::collections::HashMap::new(),
            queues: std::collections::HashMap::new(),
        }
    }

    pub(crate) fn for_call(&mut self, raw: &str) -> String {
        let base = (self.clean)(raw);
        let n = self.seen.entry(base.clone()).or_insert(0);
        let wire = if *n == 0 {
            base.clone()
        } else {
            (self.clean)(&format!("{base}_dup{}", *n))
        };
        *n += 1;
        self.queues.entry(base).or_default().push_back(wire.clone());
        wire
    }

    pub(crate) fn for_output(&mut self, raw: &str) -> String {
        let base = (self.clean)(raw);
        self.queues
            .get_mut(&base)
            .and_then(|q| q.pop_front())
            .unwrap_or(base)
    }
}

fn content_to_codex_parts(content: Option<&Value>, text_type: &str) -> Vec<Value> {
    let mut parts = Vec::new();
    match content {
        Some(Value::String(s)) => {
            if !s.is_empty() {
                parts.push(json!({ "type": text_type, "text": s }));
            }
        }
        Some(Value::Array(arr)) => {
            for item in arr {
                let Some(obj) = item.as_object() else {
                    continue;
                };
                match obj.get("type").and_then(Value::as_str).unwrap_or("") {
                    "text" | "input_text" | "output_text" => {
                        if let Some(t) = obj.get("text").and_then(Value::as_str) {
                            parts.push(json!({ "type": text_type, "text": t }));
                        }
                    }
                    "image_url" | "input_image" if text_type == "input_text" => {
                        let url_opt = obj.get("image_url").and_then(|v| {
                            v.as_str()
                                .or_else(|| v.as_object().and_then(|o| o.get("url")).and_then(Value::as_str))
                        });
                        if let Some(u) = url_opt {
                            if !u.is_empty() {
                                parts.push(json!({ "type": "input_image", "image_url": u }));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    parts
}

/// Convert Chelus chat-completions messages & tool schemas into a Codex Responses API payload.
pub fn build_codex_payload(s: &Settings, messages: &[Value], tools: &[Value]) -> Value {
    let mut instructions_parts: Vec<String> = Vec::new();
    let mut input: Vec<Value> = Vec::new();
    let mut wire_ids = WireCallIds::with(clamp_call_id);

    for (msg_idx, msg) in messages.iter().enumerate() {
        let Some(obj) = msg.as_object() else {
            continue;
        };
        let role = obj.get("role").and_then(Value::as_str).unwrap_or("");
        match role {
            "system" | "developer" => {
                if let Some(text) = obj.get("content").and_then(Value::as_str) {
                    let t = text.trim();
                    if !t.is_empty() {
                        instructions_parts.push(t.to_string());
                    }
                }
            }
            "user" => {
                let effective = obj
                    .get("api_content")
                    .filter(|v| !v.is_null())
                    .or_else(|| obj.get("content"));
                let parts = content_to_codex_parts(effective, "input_text");
                if !parts.is_empty() {
                    input.push(json!({
                        "type": "message",
                        "role": "user",
                        "content": parts,
                    }));
                }
            }
            "assistant" => {
                if let Some(items) = msg.pointer("/_carry/items").and_then(Value::as_array) {
                    let calls = obj.get("tool_calls").and_then(Value::as_array);
                    input.extend(items.iter().filter_map(|item| {
                        let Some(id) = item.get("call_id").and_then(Value::as_str) else {
                            return Some(item.clone());
                        };
                        // Without a call that was dropped as a repeat.
                        calls?.iter().find(|c| c.get("id").and_then(Value::as_str) == Some(id))?;
                        let mut item = item.clone();
                        item["call_id"] = Value::String(wire_ids.for_call(id));
                        Some(item)
                    }));
                    continue;
                }
                let parts = content_to_codex_parts(obj.get("content"), "output_text");
                if !parts.is_empty() {
                    input.push(json!({
                        "type": "message",
                        "role": "assistant",
                        "content": parts,
                    }));
                }
                if let Some(calls) = obj.get("tool_calls").and_then(Value::as_array) {
                    for (tc_idx, tc) in calls.iter().enumerate() {
                        let Some(tc_obj) = tc.as_object() else {
                            continue;
                        };
                        let Some(fn_obj) = tc_obj.get("function").and_then(Value::as_object) else {
                            continue;
                        };
                        let Some(name) = fn_obj
                            .get("name")
                            .and_then(Value::as_str)
                            .filter(|n| !n.trim().is_empty())
                        else {
                            continue;
                        };
                        let args_str = match fn_obj.get("arguments") {
                            Some(Value::String(st)) if !st.trim().is_empty() => st.clone(),
                            Some(v @ Value::Object(_)) => v.to_string(),
                            _ => "{}".to_string(),
                        };
                        let raw_id = tc_obj
                            .get("id")
                            .and_then(Value::as_str)
                            .filter(|id| !id.trim().is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("call_{msg_idx}_{tc_idx}"));
                        input.push(json!({
                            "type": "function_call",
                            "call_id": wire_ids.for_call(&raw_id),
                            "name": name,
                            "arguments": args_str,
                        }));
                    }
                }
            }
            "tool" => {
                let Some(raw_id) = obj
                    .get("tool_call_id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.trim().is_empty())
                else {
                    continue;
                };
                let out_val = match obj.get("content") {
                    Some(Value::String(st)) => Value::String(st.clone()),
                    Some(Value::Null) | None => Value::String(String::new()),
                    Some(other) => Value::String(other.to_string()),
                };
                input.push(json!({
                    "type": "function_call_output",
                    "call_id": wire_ids.for_output(raw_id),
                    "output": out_val,
                }));
            }
            _ => {}
        }
    }

    let instructions = if instructions_parts.is_empty() {
        "You are Chelus, a helpful personal assistant.".to_string()
    } else {
        instructions_parts.join("\n\n")
    };

    let mut payload = json!({
        "model": s.model,
        "instructions": instructions,
        "input": input,
        "store": false,
        "stream": true,
    });
    let map = payload.as_object_mut().unwrap();

    if !tools.is_empty() {
        let mut resp_tools = Vec::with_capacity(tools.len());
        for t in tools {
            let fn_obj = t.get("function").and_then(Value::as_object);
            let Some(fn_obj) = fn_obj else {
                continue;
            };
            let Some(name) = fn_obj
                .get("name")
                .and_then(Value::as_str)
                .filter(|n| !n.trim().is_empty())
            else {
                continue;
            };
            resp_tools.push(json!({
                "type": "function",
                "name": name,
                "description": fn_obj.get("description").and_then(Value::as_str).unwrap_or(""),
                "strict": false,
                "parameters": fn_obj.get("parameters").cloned().unwrap_or_else(|| json!({"type": "object", "properties": {}})),
            }));
        }
        if !resp_tools.is_empty() {
            map.insert("tools".to_string(), Value::Array(resp_tools));
        }
    }

    if s.thinking {
        map.insert("reasoning".to_string(), json!({ "effort": s.reasoning_effort }));
    }

    payload
}

fn codex_usage_to_chelus(usage: &Value) -> Value {
    let Some(obj) = usage.as_object() else {
        return Value::Null;
    };
    let input_tokens = obj.get("input_tokens").and_then(Value::as_i64).unwrap_or(0);
    let output_tokens = obj.get("output_tokens").and_then(Value::as_i64).unwrap_or(0);
    let cached = obj
        .get("input_tokens_details")
        .and_then(Value::as_object)
        .and_then(|d| d.get("cached_tokens"))
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .max(0);
    let miss = (input_tokens - cached).max(0);
    json!({
        "prompt_tokens": input_tokens,
        "completion_tokens": output_tokens,
        "total_tokens": input_tokens + output_tokens,
        "prompt_cache_hit_tokens": cached,
        "prompt_cache_miss_tokens": miss,
    })
}

fn extract_codex_message_text(item: &Value) -> String {
    let mut out = String::new();
    if let Some(parts) = item.get("content").and_then(Value::as_array) {
        for p in parts {
            let ptype = p.get("type").and_then(Value::as_str).unwrap_or("");
            if ptype == "output_text" || ptype == "text" {
                if let Some(t) = p.get("text").and_then(Value::as_str) {
                    out.push_str(t);
                }
            } else if ptype == "refusal" {
                if let Some(t) = p.get("refusal").and_then(Value::as_str) {
                    out.push_str(t);
                }
            }
        }
    }
    out
}

fn codex_output_to_message(
    items: &[Value],
    delta_text: &str,
    usage: &Value,
    status: &str,
) -> Value {
    let mut text_parts = Vec::new();
    let mut tool_calls = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        match item.get("type").and_then(Value::as_str).unwrap_or("") {
            "message" => {
                let t = extract_codex_message_text(item);
                if !t.is_empty() {
                    text_parts.push(t);
                }
            }
            "function_call" => {
                let Some(name) = item
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|n| !n.trim().is_empty())
                else {
                    continue;
                };
                let call_id = item
                    .get("call_id")
                    .or_else(|| item.get("id"))
                    .and_then(Value::as_str)
                    .filter(|id| !id.trim().is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("call_out_{idx}"));
                let args = match item.get("arguments") {
                    Some(Value::String(s)) if !s.is_empty() => s.clone(),
                    Some(v @ Value::Object(_)) => v.to_string(),
                    _ => "{}".to_string(),
                };
                tool_calls.push(json!({
                    "id": call_id,
                    "type": "function",
                    "function": { "name": name, "arguments": args },
                }));
            }
            _ => {}
        }
    }
    let content = if !text_parts.is_empty() {
        text_parts.join("")
    } else {
        delta_text.to_string()
    };
    let finish_reason = if status == "incomplete" {
        "length"
    } else if !tool_calls.is_empty() {
        "tool_calls"
    } else {
        "stop"
    };
    let mut out = serde_json::Map::new();
    out.insert("role".to_string(), Value::String("assistant".to_string()));
    out.insert(
        "content".to_string(),
        if content.is_empty() && !tool_calls.is_empty() {
            Value::Null
        } else {
            Value::String(content)
        },
    );
    if !tool_calls.is_empty() {
        out.insert("tool_calls".to_string(), Value::Array(tool_calls));
    }
    out.insert(
        "_finish_reason".to_string(),
        Value::String(finish_reason.to_string()),
    );
    out.insert("_usage".to_string(), codex_usage_to_chelus(usage));
    Value::Object(out)
}

fn codex_sse_error(event_val: &Value, who: &str) -> ProviderError {
    let err_obj = event_val
        .get("response")
        .and_then(|r| r.get("error"))
        .or_else(|| event_val.get("error"))
        .unwrap_or(event_val);
    let code = err_obj
        .get("code")
        .or_else(|| err_obj.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let msg = err_obj
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("it returned an error");
    if code.contains("insufficient_quota") {
        return ProviderError::permanent(format!("{who} error: {msg}")).of(ErrorKind::NoCredit);
    }
    let limited = code.contains("rate_limit") || code.contains("usage_limit");
    let kind = if limited { ErrorKind::RateLimited } else { ErrorKind::ProviderRefused };
    let retryable = code.contains("rate_limit")
        || code.contains("server_error")
        || code.contains("overloaded")
        || code.contains("timeout");
    if retryable {
        let e = ProviderError::retryable(format!("{who} error ({code}): {msg}"), code != "rate_limit", None);
        if limited { e.of(kind) } else { e }
    } else {
        ProviderError::permanent(format!("{who} error: {msg}")).of(kind)
    }
}

/// Parse a Codex Responses API SSE stream (or plain JSON fallback) into Chelus's normalized assistant message.
pub fn parse_codex_sse(raw: &[u8]) -> Result<Value, ProviderError> {
    parse_responses(raw, "Codex API").map(|(msg, _)| msg)
}

/// The answer, and the items it was made of.
pub(crate) fn parse_responses(raw: &[u8], who: &str) -> Result<(Value, Vec<Value>), ProviderError> {
    let text = String::from_utf8_lossy(raw);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(ProviderError::retryable(format!("empty response from {who}"), true, None));
    }
    // Plain JSON fallback (e.g. non-streaming proxies or mock servers).
    if trimmed.starts_with('{') {
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            if let Some(err) = val.get("error").filter(|v| !v.is_null()) {
                return Err(codex_sse_error(&json!({ "error": err }), who));
            }
            if let Some(items) = val.get("output").and_then(Value::as_array) {
                let status = val.get("status").and_then(Value::as_str).unwrap_or("completed");
                let usage = val.get("usage").unwrap_or(&Value::Null);
                return Ok((codex_output_to_message(items, "", usage, status), items.clone()));
            }
            if val.get("choices").is_some() {
                return Ok((parse_and_validate_response(raw)?, Vec::new()));
            }
        }
    }

    let mut done_items: Vec<Value> = Vec::new();
    let mut pending_calls: std::collections::BTreeMap<usize, (String, String, String)> =
        std::collections::BTreeMap::new();
    let mut delta_text = String::new();
    let mut terminal_usage = Value::Null;
    let mut terminal_status = "completed".to_string();
    let mut terminal_output: Option<Vec<Value>> = None;
    let mut saw_event = false;

    let mut cur_event = String::new();
    let mut data_lines: Vec<&str> = Vec::new();

    let flush = |ev_name: &str,
                 data: &mut Vec<&str>,
                 done_items: &mut Vec<Value>,
                 pending_calls: &mut std::collections::BTreeMap<usize, (String, String, String)>,
                 delta_text: &mut String,
                 terminal_usage: &mut Value,
                 terminal_status: &mut String,
                 terminal_output: &mut Option<Vec<Value>>,
                 saw_event: &mut bool|
     -> Result<(), ProviderError> {
        if data.is_empty() {
            return Ok(());
        }
        let payload_str = data.join("\n");
        data.clear();
        if payload_str.trim() == "[DONE]" {
            return Ok(());
        }
        let Ok(val) = serde_json::from_str::<Value>(&payload_str) else {
            return Ok(());
        };
        *saw_event = true;
        let etype = val
            .get("type")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(ev_name);
        match etype {
            "response.output_item.added" => {
                if let Some(item) = val.get("item") {
                    if item.get("type").and_then(Value::as_str) == Some("function_call") {
                        let out_idx = val
                            .get("output_index")
                            .and_then(Value::as_u64)
                            .map(|i| i as usize)
                            .unwrap_or(pending_calls.len());
                        let cid = item
                            .get("call_id")
                            .or_else(|| item.get("id"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let name = item
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let args = item
                            .get("arguments")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        pending_calls.entry(out_idx).or_insert((cid, name, args));
                    }
                }
            }
            "response.function_call_arguments.delta" => {
                if let Some(d) = val.get("delta").and_then(Value::as_str) {
                    let out_idx = val
                        .get("output_index")
                        .and_then(Value::as_u64)
                        .map(|i| i as usize)
                        .unwrap_or(0);
                    if let Some(entry) = pending_calls.get_mut(&out_idx) {
                        entry.2.push_str(d);
                    }
                }
            }
            "response.function_call_arguments.done" => {
                if let Some(a) = val.get("arguments").and_then(Value::as_str) {
                    let out_idx = val
                        .get("output_index")
                        .and_then(Value::as_u64)
                        .map(|i| i as usize)
                        .unwrap_or(0);
                    if let Some(entry) = pending_calls.get_mut(&out_idx) {
                        entry.2 = a.to_string();
                    }
                }
            }
            "response.output_item.done" => {
                if let Some(out_idx) = val.get("output_index").and_then(Value::as_u64) {
                    pending_calls.remove(&(out_idx as usize));
                }
                if let Some(item) = val.get("item") {
                    done_items.push(item.clone());
                }
            }
            "response.output_text.delta" | "response.text.delta" | "response.refusal.delta" => {
                if let Some(d) = val.get("delta").and_then(Value::as_str) {
                    delta_text.push_str(d);
                }
            }
            "response.completed" | "response.incomplete" => {
                if let Some(resp) = val.get("response") {
                    if let Some(u) = resp.get("usage").filter(|u| !u.is_null()) {
                        *terminal_usage = u.clone();
                    }
                    if let Some(st) = resp.get("status").and_then(Value::as_str) {
                        *terminal_status = st.to_string();
                    } else if etype == "response.incomplete" {
                        *terminal_status = "incomplete".to_string();
                    }
                    if let Some(out_arr) = resp.get("output").and_then(Value::as_array) {
                        if !out_arr.is_empty() {
                            *terminal_output = Some(out_arr.clone());
                        }
                    }
                }
            }
            "response.failed" | "error" => {
                return Err(codex_sse_error(&val, who));
            }
            _ => {}
        }
        Ok(())
    };

    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            flush(
                &cur_event,
                &mut data_lines,
                &mut done_items,
                &mut pending_calls,
                &mut delta_text,
                &mut terminal_usage,
                &mut terminal_status,
                &mut terminal_output,
                &mut saw_event,
            )?;
            cur_event.clear();
            continue;
        }
        if line.starts_with(':') {
            continue;
        }
        if let Some(ev) = line.strip_prefix("event:") {
            cur_event = ev.trim().to_string();
        } else if let Some(d) = line.strip_prefix("data:") {
            data_lines.push(d.strip_prefix(' ').unwrap_or(d));
        }
    }
    flush(
        &cur_event,
        &mut data_lines,
        &mut done_items,
        &mut pending_calls,
        &mut delta_text,
        &mut terminal_usage,
        &mut terminal_status,
        &mut terminal_output,
        &mut saw_event,
    )?;

    if !saw_event {
        let preview: String = trimmed.chars().take(240).collect();
        return Err(ProviderError::retryable(
            format!("unexpected non-SSE response from {who}: {preview:?}"),
            true,
            None,
        ));
    }

    let mut items = if !done_items.is_empty() {
        done_items
    } else if let Some(term) = terminal_output {
        term
    } else {
        Vec::new()
    };

    // Settle any announced function_calls whose output_item.done was omitted by backend.
    for (_, (cid, name, args)) in pending_calls {
        if !name.is_empty() {
            items.push(json!({
                "type": "function_call",
                "call_id": cid,
                "name": name,
                "arguments": if args.is_empty() { "{}" } else { args.as_str() },
            }));
        }
    }

    let msg = codex_output_to_message(&items, &delta_text, &terminal_usage, &terminal_status);
    Ok((msg, items))
}

fn is_official_codex_url(base_url: &str) -> bool {
    url::Url::parse(base_url).ok().is_some_and(|u| {
        u.scheme() == "https"
            && u.host_str() == Some("chatgpt.com")
            && u.path().trim_end_matches('/').starts_with("/backend-api/codex")
    })
}

/// Sends one Codex request, renewing the sign-in once if it was turned down. `live` drops the
/// whole-request time limit, so only silence ends a stream.
fn codex_open(
    agent: &ureq::Agent,
    s: &Settings,
    body: &str,
    live: bool,
) -> Result<ureq::Response, ProviderError> {
    let url = format!("{}/responses", s.base_url.trim_end_matches('/'));
    let mut token = crate::codex_auth::get_valid_access_token(agent, s, None, None)?;
    let mut retried_401 = false;

    loop {
        let mut req = agent
            .post(&url)
            .set("Authorization", &format!("Bearer {token}"))
            .set("Content-Type", "application/json")
            .set("Accept", "text/event-stream");
        req = if live {
            req.set("Accept-Encoding", "identity")
        } else {
            req.timeout(Duration::from_secs_f64(s.request_timeout.max(1.0)))
        };

        if is_official_codex_url(&s.base_url) {
            req = req
                .set("User-Agent", &format!("Chelus/{}", crate::config::VERSION))
                .set("originator", "chelus");
        } else {
            req = req
                .set("User-Agent", &format!("codex_cli_rs/{} (Chelus)", crate::config::VERSION))
                .set("originator", "codex_cli_rs");
        }
        for (k, v) in crate::codex_auth::jwt_account_headers(&token) {
            req = req.set(&k, &v);
        }

        match req.send_string(body) {
            Ok(resp) => return Ok(resp),
            Err(ureq::Error::Status(401, r)) if !retried_401 => {
                retried_401 = true;
                // Drain body briefly before retrying with a refreshed token.
                let mut _sink = Vec::new();
                let _ = r.into_reader().take(2048).read_to_end(&mut _sink);
                if std::env::var("CHELUS_CODEX_ACCESS_TOKEN").is_ok_and(|v| !v.trim().is_empty()) {
                    return Err(ProviderError::permanent(
                        "Codex returned HTTP 401 for CHELUS_CODEX_ACCESS_TOKEN.",
                    )
                    .of(ErrorKind::SignedOut));
                }
                token = crate::codex_auth::get_valid_access_token(agent, s, Some(&token), None)?;
            }
            Err(ureq::Error::Status(code, r)) => {
                let e = http_error(code, r);
                return Err(if code == 401 { e.of(ErrorKind::SignedOut) } else { e });
            }
            Err(ureq::Error::Transport(t)) => return Err(transport_error(&s.base_url, &t)),
        }
    }
}

impl ProviderClient {
    fn chat_once_codex(
        &self,
        agent: &ureq::Agent,
        s: &Settings,
        messages: &[Value],
        tools: &[Value],
    ) -> Result<Value, ProviderError> {
        let body = encode(&build_codex_payload(s, messages, tools))?;
        let deadline = Instant::now() + Duration::from_secs_f64(s.request_deadline.max(1.0));
        let resp = codex_open(agent, s, &body, false)?;
        let raw = read_until(resp.into_reader(), deadline, s.request_deadline)?;
        parse_codex_sse(&raw)
    }
}
