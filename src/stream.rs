//! Live replies: reads a model's answer while it is being written, and can be stopped at any moment.
//!
//! The request runs on a small helper thread that hands over raw bytes, so a stop never has to wait
//! for a slow network read. The caller's thread does all the parsing.

use std::cell::Cell;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::provider::{classify_error, ErrorKind, ProviderError, RESPONSE_MAX_BYTES};

/// Even a reply that keeps trickling in ends here.
const LONGEST_REPLY: Duration = Duration::from_secs(1800);
const STOP_CHECK: Duration = Duration::from_millis(100);

pub enum Delta<'a> {
    Text(&'a str),
    Thinking(&'a str),
    /// What was streamed for this model call is void; it starts over.
    Reset,
}

pub struct Live<'a> {
    pub cancel: &'a AtomicBool,
    pub on_delta: &'a mut dyn FnMut(Delta<'_>),
    /// Called before a wait between tries: attempt, of how many, seconds, and why.
    pub on_wait: &'a mut dyn FnMut(usize, usize, f64, &ProviderError),
}

pub fn stopped() -> ProviderError {
    ProviderError::permanent("cancelled by the owner").of(ErrorKind::Stopped)
}

/// How often the device, or the app on it, came back. Connections and waits from before are void.
static WAKES: AtomicUsize = AtomicUsize::new(0);

pub fn wakes() -> usize {
    WAKES.load(Ordering::Relaxed)
}

/// The app is in front again, or the network changed: drop old connections and try again now.
pub fn wake() {
    WAKES.fetch_add(1, Ordering::Relaxed);
}

/// Sleep that a stop cuts short. Returns false when it was stopped.
pub fn pause(cancel: &AtomicBool, secs: f64) -> bool {
    wait(cancel, secs, &|| false)
}

thread_local! {
    /// `wakes()` when this thread's last try began. Every turn has a thread of its own.
    static TRIED_AT: Cell<usize> = const { Cell::new(0) };
}

/// A try begins on this thread.
pub fn trying() {
    TRIED_AT.set(wakes());
}

/// Like `pause`, after a try on this thread lost its connection: `wake` ends it early, and the next
/// try goes ahead. A wake that came while the last try was still failing counts as well.
pub fn pause_or_wake(cancel: &AtomicBool, secs: f64) -> bool {
    let before = TRIED_AT.get();
    wait(cancel, secs, &|| wakes() != before)
}

fn wait(cancel: &AtomicBool, secs: f64, enough: &dyn Fn() -> bool) -> bool {
    let until = Instant::now() + Duration::from_secs_f64(secs.clamp(0.0, 86_400.0));
    loop {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() || enough() {
            return true;
        }
        std::thread::sleep(left.min(STOP_CHECK));
    }
}

enum Piece {
    Open { sse: bool },
    Data(Vec<u8>),
    End(Result<(), ProviderError>),
}

fn relay(resp: ureq::Response, tx: &SyncSender<Piece>) -> Result<(), ProviderError> {
    let sse = resp
        .header("Content-Type")
        .is_some_and(|c| c.to_ascii_lowercase().contains("text/event-stream"));
    if tx.send(Piece::Open { sse }).is_err() {
        return Ok(());
    }
    let mut reader = resp.into_reader();
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                if tx.send(Piece::Data(buf[..n].to_vec())).is_err() {
                    return Ok(()); // nobody is listening any more
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => {
                let kind = if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) {
                    ErrorKind::Timeout
                } else {
                    ErrorKind::Offline
                };
                return Err(ProviderError::retryable(
                    format!("network error reading model response: {e}"),
                    true,
                    None,
                )
                .of(kind));
            }
        }
    }
}

/// Runs `open` on a helper thread and feeds what it reads to `on_bytes`. Returns whether the answer
/// was an event stream.
fn pump(
    open: impl FnOnce() -> Result<ureq::Response, ProviderError> + Send + 'static,
    cancel: &AtomicBool,
    on_bytes: &mut dyn FnMut(bool, &[u8]) -> Result<(), ProviderError>,
) -> Result<bool, ProviderError> {
    let (tx, rx): (SyncSender<Piece>, Receiver<Piece>) = sync_channel(16);
    std::thread::Builder::new()
        .name("reply".to_string())
        .stack_size(1024 * 1024)
        .spawn(move || {
            let res = open().and_then(|r| relay(r, &tx));
            let _ = tx.send(Piece::End(res));
        })
        .map_err(|e| ProviderError::permanent(format!("could not start a request: {e}")))?;
    let deadline = Instant::now() + LONGEST_REPLY;
    let mut is_sse = false;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(stopped());
        }
        if Instant::now() > deadline {
            return Err(ProviderError::permanent("the model's reply took more than 30 minutes")
                .of(ErrorKind::Timeout));
        }
        match rx.recv_timeout(STOP_CHECK) {
            Ok(Piece::Open { sse }) => is_sse = sse,
            Ok(Piece::Data(d)) => on_bytes(is_sse, &d)?,
            Ok(Piece::End(res)) => return res.map(|()| is_sse),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(ProviderError::retryable("the request ended unexpectedly", true, None)
                    .of(ErrorKind::Offline));
            }
        }
    }
}

/// Cuts a byte stream into whole lines.
#[derive(Default)]
struct Lines {
    rest: Vec<u8>,
}

impl Lines {
    fn feed(
        &mut self,
        bytes: &[u8],
        f: &mut dyn FnMut(&str) -> Result<(), ProviderError>,
    ) -> Result<(), ProviderError> {
        let mut from = 0;
        while let Some(i) = bytes[from..].iter().position(|&b| b == b'\n') {
            self.rest.extend_from_slice(&bytes[from..from + i]);
            from += i + 1;
            let line = std::mem::take(&mut self.rest);
            f(String::from_utf8_lossy(&line).trim_end_matches('\r'))?;
        }
        self.rest.extend_from_slice(&bytes[from..]);
        if self.rest.len() > RESPONSE_MAX_BYTES {
            return Err(too_big());
        }
        Ok(())
    }

    fn finish(&mut self, f: &mut dyn FnMut(&str) -> Result<(), ProviderError>) -> Result<(), ProviderError> {
        if self.rest.is_empty() {
            return Ok(());
        }
        let line = std::mem::take(&mut self.rest);
        f(String::from_utf8_lossy(&line).trim_end_matches('\r'))
    }
}

pub(crate) fn broke_off() -> ProviderError {
    ProviderError::retryable("the reply broke off before it was finished", true, None).of(ErrorKind::Offline)
}

pub(crate) fn too_big() -> ProviderError {
    ProviderError::retryable(format!("model response exceeded {RESPONSE_MAX_BYTES} bytes"), true, None)
        .of(ErrorKind::ProviderDown)
}

fn data_of(line: &str) -> Option<&str> {
    let d = line.strip_prefix("data:")?;
    Some(d.strip_prefix(' ').unwrap_or(d))
}

#[derive(Default)]
struct Call {
    index: u64,
    id: String,
    name: String,
    args: String,
    /// Google's signature, which has to come back with the call.
    extra: Value,
}

/// Puts a chat-completions stream back together into the answer a non-streamed request would give.
#[derive(Default)]
struct ChatParts {
    content: String,
    thinking: String,
    calls: Vec<Call>,
    /// OpenRouter's thinking, which has to come back as it was.
    details: Vec<Value>,
    finish: Value,
    usage: Value,
    size: usize,
    ended: bool,
}

/// The pieces of one block of thinking share an index and a type; put together they are one block.
fn merge_detail(all: &mut Vec<Value>, new: &Value) {
    let same = |a: &Value| {
        new.get("index").is_some_and(|i| !i.is_null()) && a.get("index") == new.get("index") && a.get("type") == new.get("type")
    };
    let Some((old, new_map)) = all.last_mut().filter(|a| same(a)).and_then(Value::as_object_mut).zip(new.as_object()) else {
        all.push(new.clone());
        return;
    };
    for (k, v) in new_map.iter().filter(|(_, v)| !v.is_null()) {
        match (old.get_mut(k), v) {
            (Some(Value::String(have)), Value::String(more)) if matches!(k.as_str(), "text" | "summary" | "data") => {
                have.push_str(more);
            }
            _ => {
                old.insert(k.clone(), v.clone());
            }
        }
    }
}

impl ChatParts {
    fn event(&mut self, data: &str, on_delta: &mut dyn FnMut(Delta<'_>)) -> Result<(), ProviderError> {
        if data.trim() == "[DONE]" {
            self.ended = true;
            return Ok(());
        }
        let Ok(v) = serde_json::from_str::<Value>(data) else {
            return Ok(());
        };
        if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
            return Err(stream_error(err));
        }
        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
            self.usage = u.clone();
        }
        let Some(choice) = v.get("choices").and_then(Value::as_array).and_then(|a| a.first()) else {
            return Ok(());
        };
        if let Some(delta) = choice.get("delta").or_else(|| choice.get("message")) {
            let said = |k: &str| delta.get(k).and_then(Value::as_str).filter(|t| !t.is_empty());
            if let Some(t) = said("reasoning_content").or_else(|| said("reasoning")) {
                self.think(t, on_delta);
            }
            if let Some(t) = said("content") {
                self.say(t, on_delta);
            }
            // Mistral writes a list of pieces while it thinks.
            for piece in delta.get("content").and_then(Value::as_array).into_iter().flatten() {
                if let Some(t) = piece.get("text").and_then(Value::as_str) {
                    self.say(t, on_delta);
                }
                for t in piece.get("thinking").and_then(Value::as_array).into_iter().flatten() {
                    self.think(t.get("text").and_then(Value::as_str).unwrap_or(""), on_delta);
                }
            }
            for d in delta.get("reasoning_details").and_then(Value::as_array).into_iter().flatten() {
                self.size += ["text", "summary", "data", "signature"]
                    .iter()
                    .filter_map(|k| Some(d.get(k)?.as_str()?.len()))
                    .sum::<usize>();
                merge_detail(&mut self.details, d);
            }
            for tc in delta.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
                self.call(tc);
            }
        }
        if let Some(err) = choice.get("error").filter(|e| !e.is_null()) {
            return Err(stream_error(err));
        }
        if let Some(f) = choice.get("finish_reason").filter(|f| !f.is_null()) {
            self.finish = f.clone();
            self.ended = true;
        }
        if self.size > RESPONSE_MAX_BYTES {
            return Err(too_big());
        }
        Ok(())
    }

    fn think(&mut self, t: &str, on_delta: &mut dyn FnMut(Delta<'_>)) {
        if !t.is_empty() {
            self.size += t.len();
            self.thinking.push_str(t);
            on_delta(Delta::Thinking(t));
        }
    }

    fn say(&mut self, t: &str, on_delta: &mut dyn FnMut(Delta<'_>)) {
        if !t.is_empty() {
            self.size += t.len();
            self.content.push_str(t);
            on_delta(Delta::Text(t));
        }
    }

    fn call(&mut self, tc: &Value) {
        let id = tc.get("id").and_then(Value::as_str).unwrap_or("");
        let index = tc
            .get("index")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| self.calls.last().map_or(0, |c| c.index));
        // Some servers number every parallel call 0; a new id still means a new call.
        let slot = self
            .calls
            .iter()
            .rposition(|c| c.index == index && (id.is_empty() || c.id.is_empty() || c.id == id));
        let at = slot.unwrap_or_else(|| {
            self.calls.push(Call { index, ..Call::default() });
            self.calls.len() - 1
        });
        let c = &mut self.calls[at];
        if c.id.is_empty() {
            c.id = id.to_string();
        }
        if let Some(x) = tc.get("extra_content").filter(|x| x.is_object()) {
            c.extra = x.clone();
        }
        if let Some(f) = tc.get("function") {
            if let Some(n) = f.get("name").and_then(Value::as_str) {
                if c.name != n {
                    c.name.push_str(n);
                }
            }
            match f.get("arguments") {
                Some(Value::String(a)) => {
                    self.size += a.len();
                    c.args.push_str(a);
                }
                Some(o @ Value::Object(_)) => c.args = o.to_string(),
                _ => {}
            }
        }
    }

    /// What has to come back with this answer during the same turn, if it called tools.
    fn carry(&mut self) -> Value {
        let mut out = json!({});
        if !self.details.is_empty() {
            out["details"] = Value::Array(std::mem::take(&mut self.details));
        }
        for (i, c) in self.calls.iter_mut().enumerate().filter(|(_, c)| c.extra.is_object()) {
            let id = if c.id.is_empty() { format!("call_{i}") } else { c.id.clone() };
            out["extra"][id] = c.extra.take();
        }
        out
    }

    fn into_response(self) -> Value {
        let mut msg = json!({
            "role": "assistant",
            "content": if self.content.is_empty() { Value::Null } else { Value::String(self.content) },
        });
        if !self.thinking.is_empty() {
            msg["reasoning_content"] = Value::String(self.thinking);
        }
        if !self.calls.is_empty() {
            let calls: Vec<Value> = self
                .calls
                .into_iter()
                .enumerate()
                .map(|(i, c)| {
                    let id = if c.id.is_empty() { format!("call_{i}") } else { c.id };
                    json!({ "id": id, "type": "function", "function": { "name": c.name, "arguments": c.args } })
                })
                .collect();
            msg["tool_calls"] = Value::Array(calls);
        }
        json!({ "choices": [{ "message": msg, "finish_reason": self.finish }], "usage": self.usage })
    }
}

fn stream_error(err: &Value) -> ProviderError {
    let msg: String = err
        .get("message")
        .and_then(Value::as_str)
        .or_else(|| err.as_str())
        .unwrap_or("the model API reported an error")
        .chars()
        .take(300)
        .collect();
    let code = err.get("code").or_else(|| err.get("type"));
    let word = code.map(|c| c.to_string().to_ascii_lowercase()).unwrap_or_default();
    let status = match code.and_then(Value::as_u64) {
        Some(n) => n as u16,
        None if word.contains("rate_limit") => 429,
        None if ["server", "overloaded", "timeout"].iter().any(|w| word.contains(w)) => 500,
        None => 400,
    };
    classify_error(status, &word, &msg, format!("model API error: {msg}"), None)
}

/// Runs a request and hands over each `data:` line of its event stream. An answer that isn't one
/// comes back whole.
pub(crate) fn read_events(
    open: impl FnOnce() -> Result<ureq::Response, ProviderError> + Send + 'static,
    cancel: &AtomicBool,
    each: &mut dyn FnMut(&str) -> Result<(), ProviderError>,
) -> Result<Option<Vec<u8>>, ProviderError> {
    let mut lines = Lines::default();
    let mut plain = Vec::new();
    let mut line = |l: &str| data_of(l).map_or(Ok(()), &mut *each);
    let sse = pump(open, cancel, &mut |sse, bytes| {
        if sse {
            return lines.feed(bytes, &mut line);
        }
        plain.extend_from_slice(bytes);
        if plain.len() > RESPONSE_MAX_BYTES {
            return Err(too_big());
        }
        Ok(())
    })?;
    // A few servers stream without saying so in the content type.
    let start = plain.trim_ascii_start();
    let unlabelled = !sse && (start.starts_with(b"data:") || start.starts_with(b"event:"));
    if !sse && !unlabelled {
        return Ok(Some(plain));
    }
    if unlabelled {
        lines.feed(&plain, &mut line)?;
    }
    lines.finish(&mut line)?;
    Ok(None)
}

/// One streamed chat-completions call. Returns the same shape a non-streamed answer has. Servers
/// that ignore `stream` and send plain JSON work too.
pub(crate) fn chat_completions(
    open: impl FnOnce() -> Result<ureq::Response, ProviderError> + Send + 'static,
    live: &mut Live<'_>,
) -> Result<Value, ProviderError> {
    let mut parts = ChatParts::default();
    let on_delta = &mut *live.on_delta;
    let plain = read_events(open, live.cancel, &mut |d| parts.event(d, on_delta))?;
    if let Some(plain) = plain {
        let msg = crate::provider::parse_and_validate_response(&plain)?;
        if let Some(t) = msg.get("reasoning_content").and_then(Value::as_str) {
            on_delta(Delta::Thinking(t));
        }
        if let Some(t) = msg.get("content").and_then(Value::as_str).filter(|t| !t.is_empty()) {
            on_delta(Delta::Text(t));
        }
        return Ok(msg);
    }
    if !parts.ended {
        return Err(broke_off());
    }
    crate::provider::validate_response(&parts.into_response(), "(streamed reply)")
}

/// The same for a service Chelus knows by name, with what must come back to it under `_carry`.
pub(crate) fn own_chat(
    open: impl FnOnce() -> Result<ureq::Response, ProviderError> + Send + 'static,
    live: &mut Live<'_>,
) -> Result<Value, ProviderError> {
    let mut parts = ChatParts::default();
    let on_delta = &mut *live.on_delta;
    let plain = read_events(open, live.cancel, &mut |d| parts.event(d, on_delta))?;
    if let Some(plain) = plain {
        let body = String::from_utf8_lossy(&plain);
        parts.event(&body, on_delta)?;
        if !parts.ended {
            return Err(crate::provider::unexpected(&body.chars().take(300).collect::<String>()));
        }
    }
    if !parts.ended {
        return Err(broke_off());
    }
    let carry = parts.carry();
    let mut msg = crate::provider::validate_response(&parts.into_response(), "(streamed reply)")?;
    if msg.get("tool_calls").is_some() && carry != json!({}) {
        msg["_carry"] = carry;
    }
    Ok(msg)
}

/// One streamed Codex Responses call: text goes out as it arrives, and the complete stream is
/// parsed at the end by the same code the terminal and Telegram use.
pub(crate) fn codex(
    open: impl FnOnce() -> Result<ureq::Response, ProviderError> + Send + 'static,
    live: &mut Live<'_>,
    parse: impl FnOnce(&[u8]) -> Result<Value, ProviderError>,
) -> Result<Value, ProviderError> {
    let mut raw = Vec::new();
    let mut lines = Lines::default();
    let mut said = false;
    let mut ended = false;
    let on_delta = &mut *live.on_delta;
    pump(open, live.cancel, &mut |_, bytes| {
        if raw.len() + bytes.len() > RESPONSE_MAX_BYTES {
            return Err(too_big());
        }
        raw.extend_from_slice(bytes);
        lines.feed(bytes, &mut |l| {
            let Some(d) = data_of(l) else {
                return Ok(());
            };
            if d.contains("\"response.completed\"") || d.contains("\"response.incomplete\"") {
                ended = true;
                return Ok(());
            }
            if !d.contains(".delta\"") {
                return Ok(());
            }
            let Ok(v) = serde_json::from_str::<Value>(d) else {
                return Ok(());
            };
            let text = v.get("delta").and_then(Value::as_str).unwrap_or("");
            if text.is_empty() {
                return Ok(());
            }
            match v.get("type").and_then(Value::as_str).unwrap_or("") {
                "response.output_text.delta" | "response.text.delta" | "response.refusal.delta" => {
                    said = true;
                    on_delta(Delta::Text(text));
                }
                "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                    on_delta(Delta::Thinking(text));
                }
                _ => {}
            }
            Ok(())
        })
    })?;
    let msg = parse(&raw)?;
    let is_stream = raw.trim_ascii_start().first() != Some(&b'{');
    if is_stream && !ended {
        return Err(broke_off());
    }
    if !said {
        if let Some(t) = msg.get("content").and_then(Value::as_str).filter(|t| !t.is_empty()) {
            on_delta(Delta::Text(t));
        }
    }
    Ok(msg)
}
