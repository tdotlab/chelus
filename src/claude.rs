//! Anthropic's Messages API: turns a conversation into a request and the streamed answer back into
//! the message shape the rest of Chelus uses.

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::provider::{classify_error, ErrorKind, ProviderError, WireCallIds, RESPONSE_MAX_BYTES};
use crate::providers::{claude_version, Think};
use crate::stream::{self, Delta, Live};

/// Room kept for the answer itself when a model takes a fixed budget for thinking.
const ANSWER_ROOM: i64 = 1024;

/// Tool ids may hold letters, digits, `_` and `-` only; other services use more.
fn clean_id(id: &str) -> String {
    let fine = !id.is_empty()
        && id.len() <= 64
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
    if fine {
        id.to_string()
    } else {
        format!("call_{}", &hex::encode(Sha256::digest(id.as_bytes()))[..24])
    }
}

/// Marks a point in a conversation. Thinking may only be sent back while everything before it is
/// unchanged, and older messages can fall out of the window between two steps.
struct Mark(Sha256);

impl Mark {
    fn new(tools: &[Value]) -> Self {
        let mut h = Sha256::new();
        for t in tools {
            h.update(t.to_string().as_bytes());
        }
        Self(h)
    }

    fn add(&mut self, msg: &Value) {
        for k in ["role", "content", "api_content", "tool_calls", "tool_call_id"] {
            if let Some(v) = msg.get(k).filter(|v| !v.is_null()) {
                self.0.update(k.as_bytes());
                self.0.update(v.to_string().as_bytes());
            }
        }
    }

    fn here(&self) -> String {
        hex::encode(&self.0.clone().finalize()[..12])
    }
}

fn image(url: &str) -> Value {
    if let Some((kind, data)) = url.strip_prefix("data:").and_then(|r| r.split_once(";base64,")) {
        return json!({ "type": "image", "source": { "type": "base64", "media_type": kind, "data": data } });
    }
    json!({ "type": "image", "source": { "type": "url", "url": url } })
}

fn user_blocks(content: Option<&Value>) -> Vec<Value> {
    let text = |t: &str| (!t.trim().is_empty()).then(|| json!({ "type": "text", "text": t }));
    match content {
        Some(Value::String(t)) => text(t).into_iter().collect(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|p| match p.get("type").and_then(Value::as_str) {
                Some("image_url") => p.pointer("/image_url/url").and_then(Value::as_str).map(image),
                _ => p.get("text").and_then(Value::as_str).and_then(text),
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn is_thinking(block: &Value) -> bool {
    matches!(block.get("type").and_then(Value::as_str), Some("thinking" | "redacted_thinking"))
}

/// The blocks of an assistant message; with its thinking if that may still be sent.
fn assistant_blocks(msg: &Value, thinking: bool, ids: &mut WireCallIds) -> Vec<Value> {
    let calls = msg.get("tool_calls").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let id_of = |c: &Value| c.get("id").and_then(Value::as_str).unwrap_or("").to_string();
    let kept = msg.pointer("/_carry/blocks").and_then(Value::as_array).filter(|_| thinking);
    if let Some(blocks) = kept {
        let mut out = Vec::with_capacity(blocks.len());
        let mut whole = true;
        for b in blocks {
            if b.get("type").and_then(Value::as_str) == Some("tool_use") {
                let id = b.get("id").and_then(Value::as_str).unwrap_or("");
                if !calls.iter().any(|c| id_of(c) == id) {
                    // A call that was dropped as a repeat: what was thought after it goes too.
                    whole = false;
                    continue;
                }
                let mut b = b.clone();
                b["id"] = Value::String(ids.for_call(id));
                out.push(b);
            } else if whole || !is_thinking(b) {
                out.push(b.clone());
            }
        }
        // Nor may a message end in thinking.
        while out.last().is_some_and(is_thinking) {
            out.pop();
        }
        return out;
    }
    let mut out = user_blocks(msg.get("content"));
    for c in calls {
        let raw = c.pointer("/function/arguments").and_then(Value::as_str).unwrap_or("");
        let input = serde_json::from_str::<Value>(raw).ok().filter(Value::is_object).unwrap_or_else(|| json!({}));
        out.push(json!({
            "type": "tool_use",
            "id": ids.for_call(&id_of(c)),
            "name": c.pointer("/function/name").and_then(Value::as_str).unwrap_or(""),
            "input": input,
        }));
    }
    out
}

fn push(out: &mut Vec<Value>, role: &str, mut blocks: Vec<Value>) {
    if blocks.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut().filter(|m| m["role"] == role) {
        if let Some(content) = last["content"].as_array_mut() {
            content.append(&mut blocks);
            return;
        }
    }
    out.push(json!({ "role": role, "content": blocks }));
}

/// The request, and the mark that thinking in its answer belongs to.
pub fn build_payload(
    model: &str,
    messages: &[Value],
    tools: &[Value],
    max_tokens: i64,
    think: Think,
) -> (Value, String) {
    // Models before 4.6 take a number of tokens to think with, and don't mind older thinking.
    let budgeted = claude_version(&model.to_ascii_lowercase()).is_some_and(|(v, _)| v < (4, 6));
    let mut mark = Mark::new(tools);
    let mut ids = WireCallIds::with(clean_id);
    let mut system = String::new();
    let mut out: Vec<Value> = Vec::new();
    let mut unthought = false;
    for msg in messages {
        match msg.get("role").and_then(Value::as_str).unwrap_or("") {
            "system" | "developer" => {
                if let Some(t) = msg.get("content").and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()) {
                    if !system.is_empty() {
                        system.push_str("\n\n");
                    }
                    system.push_str(t);
                }
            }
            "user" => {
                unthought = false;
                let content = msg.get("api_content").filter(|v| !v.is_null()).or_else(|| msg.get("content"));
                push(&mut out, "user", user_blocks(content));
            }
            "assistant" => {
                let at = msg.pointer("/_carry/at").and_then(Value::as_str);
                let keep = at.is_some_and(|at| budgeted || at == mark.here());
                let has_calls = msg.get("tool_calls").and_then(Value::as_array).is_some_and(|c| !c.is_empty());
                unthought |= has_calls && !keep;
                if out.is_empty() {
                    push(&mut out, "user", user_blocks(Some(&json!("(earlier messages left out)"))));
                }
                push(&mut out, "assistant", assistant_blocks(msg, keep, &mut ids));
            }
            "tool" => {
                let id = msg.get("tool_call_id").and_then(Value::as_str).unwrap_or("");
                let mut block = json!({ "type": "tool_result", "tool_use_id": ids.for_output(id) });
                if let Some(t) = msg.get("content").and_then(Value::as_str).filter(|t| !t.trim().is_empty()) {
                    block["content"] = Value::String(t.to_string());
                }
                push(&mut out, "user", vec![block]);
            }
            _ => {}
        }
        mark.add(msg);
    }
    let mut payload = json!({
        "model": model,
        "max_tokens": max_tokens,
        "messages": out,
        "stream": true,
        "cache_control": { "type": "ephemeral" },
    });
    if !system.is_empty() {
        payload["system"] = Value::String(system);
    }
    let tools: Vec<Value> = tools
        .iter()
        .filter_map(|t| {
            let f = t.get("function")?;
            Some(json!({
                "name": f.get("name")?,
                "description": f.get("description").and_then(Value::as_str).unwrap_or(""),
                "input_schema": f.get("parameters").cloned().unwrap_or_else(|| json!({ "type": "object", "properties": {} })),
            }))
        })
        .collect();
    if !tools.is_empty() {
        payload["tools"] = Value::Array(tools);
    }
    match think {
        Think::Unsaid => {}
        Think::Off => {
            // 4.6 to 4.8 don't think unless asked; the later ones have to be told not to.
            if claude_version(&model.to_ascii_lowercase()).is_some_and(|(v, _)| v >= (5, 0)) {
                payload["thinking"] = json!({ "type": "disabled" });
            }
        }
        Think::Level(level) if budgeted => {
            let want = match level {
                "low" => 2048,
                "medium" => 6144,
                _ => 12_288,
            };
            let budget = want.min(max_tokens - ANSWER_ROOM);
            // Such a model refuses to go on with a tool call whose thinking is gone.
            if budget >= 1024 && !unthought {
                payload["thinking"] = json!({ "type": "enabled", "budget_tokens": budget });
            }
        }
        Think::Level(level) => {
            payload["thinking"] = json!({ "type": "adaptive", "display": "summarized" });
            payload["output_config"] = json!({ "effort": level });
        }
    }
    (payload, mark.here())
}

/// Takes earlier thinking out of a request that was turned down. False: there was none.
pub fn drop_carried(payload: &mut Value) -> bool {
    let mut dropped = false;
    for m in payload["messages"].as_array_mut().into_iter().flatten() {
        if let Some(blocks) = m["content"].as_array_mut() {
            let before = blocks.len();
            blocks.retain(|b| !is_thinking(b));
            dropped |= blocks.len() != before;
        }
    }
    if let Some(list) = payload["messages"].as_array_mut() {
        list.retain(|m| m["content"].as_array().is_none_or(|b| !b.is_empty()));
    }
    dropped
}

/// The answer while it comes in.
#[derive(Default)]
struct Parts {
    blocks: Vec<Value>,
    /// Arguments of tool calls, by block; they arrive as pieces of JSON.
    args: Vec<String>,
    stop: String,
    refusal: String,
    usage: Map<String, Value>,
    size: usize,
    ended: bool,
}

fn error_of(err: &Value) -> ProviderError {
    let msg: String = err.get("message").and_then(Value::as_str).unwrap_or("it reported an error").chars().take(300).collect();
    let kind = err.get("type").and_then(Value::as_str).unwrap_or("");
    let status = match kind {
        "authentication_error" => 401,
        "billing_error" => 402,
        "rate_limit_error" => 429,
        "overloaded_error" | "api_error" | "timeout_error" => 529,
        _ => 400,
    };
    classify_error(status, kind, &msg, format!("model API error: {msg}"), None)
}

impl Parts {
    fn usage(&mut self, u: Option<&Value>) {
        for (k, v) in u.and_then(Value::as_object).into_iter().flatten() {
            if v.is_number() {
                self.usage.insert(k.clone(), v.clone());
            }
        }
    }

    fn event(&mut self, data: &str, on_delta: &mut dyn FnMut(Delta<'_>)) -> Result<(), ProviderError> {
        let Ok(v) = serde_json::from_str::<Value>(data) else {
            return Ok(());
        };
        match v.get("type").and_then(Value::as_str).unwrap_or("") {
            "message_start" => self.usage(v.pointer("/message/usage")),
            "content_block_start" => {
                self.blocks.push(v.get("content_block").cloned().unwrap_or(Value::Null));
                self.args.push(String::new());
                let text = v.pointer("/content_block/text").and_then(Value::as_str).unwrap_or("");
                if !text.is_empty() {
                    on_delta(Delta::Text(text));
                }
            }
            "content_block_delta" => {
                let at = v.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let (Some(block), Some(args), Some(d)) = (self.blocks.get_mut(at), self.args.get_mut(at), v.get("delta")) else {
                    return Ok(());
                };
                let mut add = |key: &str| {
                    let piece = d.get(key).and_then(Value::as_str).unwrap_or("").to_string();
                    if let Some(Value::String(s)) = block.get_mut(key) {
                        s.push_str(&piece);
                    } else {
                        block[key] = Value::String(piece.clone());
                    }
                    piece
                };
                let piece = match d.get("type").and_then(Value::as_str).unwrap_or("") {
                    "text_delta" => {
                        let t = add("text");
                        on_delta(Delta::Text(&t));
                        t
                    }
                    "thinking_delta" => {
                        let t = add("thinking");
                        if !t.is_empty() {
                            on_delta(Delta::Thinking(&t));
                        }
                        t
                    }
                    "signature_delta" => add("signature"),
                    "input_json_delta" => {
                        let t = d.get("partial_json").and_then(Value::as_str).unwrap_or("").to_string();
                        args.push_str(&t);
                        t
                    }
                    _ => String::new(),
                };
                self.size += piece.len();
                if self.size > RESPONSE_MAX_BYTES {
                    return Err(stream::too_big());
                }
            }
            "message_delta" => {
                self.usage(v.get("usage"));
                self.stopped(&v["delta"]);
            }
            "message_stop" => self.ended = true,
            "error" => return Err(error_of(&v["error"])),
            // A whole answer, from a server that doesn't stream.
            "message" => {
                self.usage(v.get("usage"));
                self.stopped(&v);
                self.blocks = v.get("content").and_then(Value::as_array).cloned().unwrap_or_default();
                self.args = self.blocks.iter().map(|_| String::new()).collect();
                for b in &self.blocks {
                    if let Some(t) = b.get("text").and_then(Value::as_str) {
                        on_delta(Delta::Text(t));
                    }
                }
                self.ended = true;
            }
            _ => {}
        }
        Ok(())
    }

    fn stopped(&mut self, v: &Value) {
        if let Some(r) = v.get("stop_reason").and_then(Value::as_str) {
            self.stop = r.to_string();
        }
        if let Some(t) = v.pointer("/stop_details/explanation").and_then(Value::as_str) {
            self.refusal = t.chars().take(300).collect();
        }
    }

    fn into_message(mut self, at: String) -> Result<Value, ProviderError> {
        if self.stop == "refusal" {
            let why = if self.refusal.is_empty() { String::new() } else { format!(": {}", self.refusal) };
            return Err(ProviderError::permanent(format!(
                "the model declined this request for safety reasons{why}. Rephrase it, or start a new conversation with /new"
            ))
            .of(ErrorKind::ProviderRefused));
        }
        let mut text = String::new();
        let mut calls = Vec::new();
        for (b, args) in self.blocks.iter_mut().zip(&self.args) {
            match b.get("type").and_then(Value::as_str).unwrap_or("") {
                "text" => text.push_str(b.get("text").and_then(Value::as_str).unwrap_or("")),
                "tool_use" => {
                    let raw = if args.trim().is_empty() {
                        b.get("input").filter(|i| i.is_object()).map_or_else(|| "{}".to_string(), Value::to_string)
                    } else {
                        args.clone()
                    };
                    // Arguments that broke off can't go back as they are; the reader of the call
                    // still sees them.
                    b["input"] = serde_json::from_str::<Value>(&raw).ok().filter(Value::is_object).unwrap_or_else(|| json!({}));
                    calls.push(json!({
                        "id": b.get("id").and_then(Value::as_str).unwrap_or(""),
                        "type": "function",
                        "function": { "name": b.get("name").and_then(Value::as_str).unwrap_or(""), "arguments": raw },
                    }));
                }
                _ => {}
            }
        }
        let thought = self.blocks.iter().any(is_thinking);
        self.blocks.retain(|b| b.get("text").and_then(Value::as_str).is_none_or(|t| !t.is_empty()));
        let n = |k: &str| self.usage.get(k).and_then(Value::as_i64).unwrap_or(0);
        let hit = n("cache_read_input_tokens");
        let miss = n("input_tokens") + n("cache_creation_input_tokens");
        let mut out = json!({
            "role": "assistant",
            "content": if text.is_empty() { Value::Null } else { Value::String(text) },
            "_finish_reason": match self.stop.as_str() {
                "max_tokens" | "model_context_window_exceeded" => "length",
                "tool_use" => "tool_calls",
                _ => "stop",
            },
            "_usage": {
                "prompt_tokens": hit + miss,
                "completion_tokens": n("output_tokens"),
                "total_tokens": hit + miss + n("output_tokens"),
                "prompt_cache_hit_tokens": hit,
                "prompt_cache_miss_tokens": miss,
            },
        });
        if !calls.is_empty() {
            out["tool_calls"] = Value::Array(calls);
            if thought {
                out["_carry"] = json!({ "at": at, "blocks": self.blocks });
            }
        }
        Ok(out)
    }
}

pub(crate) fn read(
    open: impl FnOnce() -> Result<ureq::Response, ProviderError> + Send + 'static,
    at: String,
    live: &mut Live<'_>,
) -> Result<Value, ProviderError> {
    let mut parts = Parts::default();
    let on_delta = &mut *live.on_delta;
    let plain = stream::read_events(open, live.cancel, &mut |d| parts.event(d, on_delta))?;
    if let Some(body) = plain {
        parts.event(&String::from_utf8_lossy(&body), on_delta)?;
        if !parts.ended {
            return Err(crate::provider::unexpected(&String::from_utf8_lossy(&body[..body.len().min(300)])));
        }
    }
    if !parts.ended {
        return Err(stream::broke_off());
    }
    parts.into_message(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(id: &str, at: Option<String>) -> Value {
        let mut m = json!({ "role": "assistant", "content": null, "tool_calls": [
            { "id": id, "type": "function", "function": { "name": "read_file", "arguments": "{\"path\":\"a\"}" } }] });
        if let Some(at) = at {
            m["_carry"] = json!({ "at": at, "blocks": [
                { "type": "thinking", "thinking": "Hm.", "signature": "S" },
                { "type": "tool_use", "id": id, "name": "read_file", "input": { "path": "a" } },
                { "type": "thinking", "thinking": "Again.", "signature": "S2" },
                { "type": "tool_use", "id": "repeat", "name": "read_file", "input": { "path": "a" } },
            ] });
        }
        m
    }

    #[test]
    fn thinking_goes_back_only_while_what_came_before_it_is_the_same() {
        let level = Think::Level("low");
        let start = vec![json!({ "role": "system", "content": "Be kind." }), json!({ "role": "user", "content": "old" }),
            json!({ "role": "assistant", "content": "ok" }), json!({ "role": "user", "content": "Read a" })];
        let (_, at) = build_payload("claude-opus-5-6", &start, &[], 100, level);
        let mut next = start.clone();
        next.push(asked("t1", Some(at)));
        next.push(json!({ "role": "tool", "tool_call_id": "t1", "content": "text of a" }));
        let (p, _) = build_payload("claude-opus-5-6", &next, &[], 100, level);
        // What was thought after a repeated call that was dropped can't stay either.
        assert_eq!(p["messages"][3]["content"].as_array().unwrap().iter().map(|b| b["type"].as_str().unwrap()).collect::<Vec<_>>(), ["thinking", "tool_use"]);
        // The oldest messages fall out of the window.
        next.drain(1..3);
        let (p, _) = build_payload("claude-opus-5-6", &next, &[], 100, level);
        assert!(!p.to_string().contains("signature"));
        assert!(p.to_string().contains("tool_use"));
        // Older models don't mind.
        let (p, _) = build_payload("claude-haiku-4-5", &next, &[], 8000, level);
        assert!(p.to_string().contains("signature"));
        assert_eq!(p["thinking"], json!({ "type": "enabled", "budget_tokens": 2048 }));
        // But they won't go on with a call whose thinking is gone.
        next[2] = asked("t1", None);
        let (p, _) = build_payload("claude-haiku-4-5", &next, &[], 8000, level);
        assert!(p.get("thinking").is_none());
    }

    #[test]
    fn calls_from_other_services_and_pictures_fit_in() {
        let mut bad = asked("run_shell:0", None);
        bad["tool_calls"][0]["function"]["arguments"] = json!("{\"path\": \"a");
        let msgs = vec![
            asked("run_shell:0", None),
            json!({ "role": "tool", "tool_call_id": "run_shell:0", "content": "" }),
            bad,
            json!({ "role": "tool", "tool_call_id": "run_shell:0", "content": "error" }),
            json!({ "role": "user", "content": "x", "api_content": [{ "type": "text", "text": "See" },
                { "type": "image_url", "image_url": { "url": "data:image/png;base64,QUJD" } }] }),
        ];
        let (p, _) = build_payload("claude-sonnet-5", &msgs, &[], 100, Think::Off);
        let m = p["messages"].as_array().unwrap();
        assert_eq!(m[0]["role"], "user", "a conversation starts with a question");
        let (a, b) = (&m[1]["content"][0]["id"], &m[3]["content"][0]["id"]);
        assert!(a != b && clean_id(a.as_str().unwrap()) == a.as_str().unwrap());
        assert_eq!((&m[2]["content"][0]["tool_use_id"], &m[4]["content"][0]["tool_use_id"]), (a, b));
        assert_eq!(m[3]["content"][0]["input"], json!({}));
        assert_eq!(m[4]["content"][2]["source"], json!({ "type": "base64", "media_type": "image/png", "data": "QUJD" }));
        assert_eq!(p["thinking"], json!({ "type": "disabled" }));
    }
}
