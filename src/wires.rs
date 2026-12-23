//! Asks the services in `providers`: shapes each request the way that service wants it, brings back
//! what it needs to see again, and tries once more without a setting the model turns down.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::claude;
use crate::config::Settings;
use crate::provider::{
    build_codex_payload, encode, http_error, parse_responses, transport_error, ErrorKind, ProviderError, WireCallIds,
};
use crate::providers::{self, keeps_thinking, levels, sign, think_of, Provider, Think, Wire};
use crate::stream::{self, Live};

/// What a model turned down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Setting {
    StreamOptions,
    Summary,
    /// Every word about thinking, and the temperature.
    Thinking,
}

pub type Refused = Arc<Mutex<HashSet<(String, Setting)>>>;

/// The service, if it is asked by this module. DeepSeek has its own way in `provider`.
pub fn of(s: &Settings) -> Option<&'static Provider> {
    providers::of(s).filter(|p| p.id != "deepseek")
}

/// Accepted by Gemini in place of the signature of a call that it didn't make itself.
const NO_SIGNATURE: &str = "skip_thought_signature_validator";

/// Mistral wants exactly nine letters and digits.
fn nine(id: &str) -> String {
    if id.len() == 9 && id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        id.to_string()
    } else {
        hex::encode(Sha256::digest(id.as_bytes()))[..9].to_string()
    }
}

fn whole(id: &str) -> String {
    id.to_string()
}

/// The conversation in chat-completions form.
fn chat_messages(p: &Provider, model: &str, messages: &[Value], think: Think) -> Vec<Value> {
    let mut ids = WireCallIds::with(if p.id == "mistral" { nine } else { whole });
    let role_of = |m: &Value| m.get("role").and_then(Value::as_str).unwrap_or("").to_string();
    let last_user = messages.iter().rposition(|m| role_of(m) == "user").unwrap_or(0);
    let mut out: Vec<Value> = Vec::with_capacity(messages.len());
    for (at, msg) in messages.iter().enumerate() {
        let role = role_of(msg);
        let content = msg.get("content").cloned().unwrap_or(Value::Null);
        match role.as_str() {
            "tool" => {
                let id = msg.get("tool_call_id").and_then(Value::as_str).unwrap_or("");
                out.push(json!({ "role": "tool", "tool_call_id": ids.for_output(id), "content": content }));
            }
            "assistant" => out.push(assistant(p, model, msg, think, &mut ids, at > last_user)),
            _ => {
                if p.id == "mistral" && role == "user" && out.last().is_some_and(|m| m["role"] == "tool") {
                    // It takes no question straight after a tool's answer.
                    out.push(json!({ "role": "assistant", "content": "OK." }));
                }
                let sent = msg.get("api_content").filter(|v| !v.is_null()).cloned();
                out.push(json!({ "role": role, "content": sent.unwrap_or(content) }));
            }
        }
    }
    out
}

fn assistant(p: &Provider, model: &str, msg: &Value, think: Think, ids: &mut WireCallIds, this_turn: bool) -> Value {
    let text = msg.get("content").and_then(Value::as_str).unwrap_or("");
    let carry = msg.get("_carry");
    let mut calls = Vec::new();
    for c in msg.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
        let id = c.get("id").and_then(Value::as_str).unwrap_or("");
        let raw = c.pointer("/function/arguments").and_then(Value::as_str).unwrap_or("");
        // A call the model garbled would have the whole conversation refused.
        let args = if serde_json::from_str::<Value>(raw).is_ok_and(|v| v.is_object()) { raw } else { "{}" };
        let mut call = json!({
            "id": ids.for_call(id),
            "type": "function",
            "function": { "name": c.pointer("/function/name"), "arguments": args },
        });
        if p.id == "gemini" && this_turn {
            if let Some(x) = carry.and_then(|c| c["extra"].get(id)) {
                call["extra_content"] = x.clone();
            } else if carry.is_none() && calls.is_empty() {
                call["extra_content"] = json!({ "google": { "thought_signature": NO_SIGNATURE } });
            }
        }
        calls.push(call);
    }
    let mut out = json!({ "role": "assistant", "content": text });
    let thought = msg.get("reasoning_content").and_then(Value::as_str).filter(|t| !t.trim().is_empty());
    match p.id {
        "openrouter" => {
            if let Some(d) = carry.and_then(|c| c.get("details")) {
                out["reasoning_details"] = d.clone();
            } else if let Some(t) = thought.filter(|_| keeps_thinking(p, model)) {
                out["reasoning"] = json!(t);
            }
        }
        "moonshot" if think != Think::Off => out["reasoning_content"] = json!(thought.unwrap_or(" ")),
        "zai" if think != Think::Off => {
            if let Some(t) = thought {
                out["reasoning_content"] = json!(t);
            }
        }
        "mistral" if matches!(think, Think::Level(_)) => {
            if let Some(t) = thought {
                let mut parts = vec![json!({ "type": "thinking", "thinking": [{ "type": "text", "text": t }] })];
                if !text.is_empty() {
                    parts.push(json!({ "type": "text", "text": text }));
                }
                out["content"] = Value::Array(parts);
            }
        }
        _ => {}
    }
    if !calls.is_empty() {
        out["tool_calls"] = Value::Array(calls);
        if out["content"] == "" {
            out["content"] = if p.id == "mistral" { json!("") } else { Value::Null };
        }
    }
    out
}

fn say_how_to_think(p: &Provider, model: &str, think: Think, payload: &mut Value) {
    let kind = if think == Think::Off { "disabled" } else { "enabled" };
    match (p.id, think) {
        (_, Think::Unsaid) => {}
        ("openrouter", Think::Off) => payload["reasoning"] = json!({ "enabled": false }),
        ("openrouter", Think::Level(l)) => payload["reasoning"] = json!({ "effort": l }),
        ("moonshot", _) if model.contains("kimi-k2") => payload["thinking"] = json!({ "type": kind }),
        ("zai", _) => {
            payload["thinking"] = json!({ "type": kind, "clear_thinking": false });
            if let Think::Level(l) = think {
                // Older ones only know on and off.
                if levels(p, model).contains(&"max") {
                    payload["reasoning_effort"] = json!(l);
                }
            }
        }
        (_, Think::Off) => payload["reasoning_effort"] = json!("none"),
        (_, Think::Level(l)) => payload["reasoning_effort"] = json!(l),
    }
}

/// The request for one of the services, and for Claude the mark its thinking belongs to.
pub fn build(
    p: &Provider,
    s: &Settings,
    messages: &[Value],
    tools: &[Value],
    max_tokens: Option<i64>,
) -> (Value, String) {
    let think = think_of(p, s);
    let room = max_tokens.unwrap_or(s.max_tokens);
    let warm = s.temperature.is_finite() && s.temperature >= 0.0;
    match p.wire {
        Wire::Claude => claude::build_payload(&s.model, messages, tools, room, think),
        Wire::Responses => {
            let mut payload = build_codex_payload(s, messages, tools);
            payload["max_output_tokens"] = json!(room.max(16));
            if let Some(map) = payload.as_object_mut() {
                map.remove("reasoning");
            }
            let effort = match think {
                Think::Unsaid => None,
                Think::Off => Some("none"),
                Think::Level(l) => Some(l),
            };
            if let Some(e) = effort {
                payload["include"] = json!(["reasoning.encrypted_content"]);
                payload["reasoning"] = json!({ "effort": e });
                if p.id == "openai" && e != "none" {
                    payload["reasoning"]["summary"] = json!("auto");
                }
            } else if warm {
                payload["temperature"] = json!(s.temperature);
            }
            (payload, String::new())
        }
        Wire::Chat => {
            let room_key = if p.id == "groq" { "max_completion_tokens" } else { "max_tokens" };
            let mut payload = json!({
                "model": s.model,
                "messages": chat_messages(p, &s.model, messages, think),
                room_key: room,
                "stream": true,
            });
            if p.id != "mistral" {
                payload["stream_options"] = json!({ "include_usage": true });
            }
            if warm && p.id != "moonshot" {
                payload["temperature"] = json!(s.temperature);
            }
            if !tools.is_empty() {
                payload["tools"] = Value::Array(tools.to_vec());
            }
            if p.id == "openrouter" && s.model.starts_with("anthropic/") {
                payload["cache_control"] = json!({ "type": "ephemeral" });
            }
            say_how_to_think(p, &s.model, think, &mut payload);
            (payload, String::new())
        }
    }
}

/// Takes a setting out of a request. False: it wasn't in there.
fn without(p: &Provider, setting: Setting, payload: &mut Value) -> bool {
    let Some(map) = payload.as_object_mut() else {
        return false;
    };
    match setting {
        Setting::StreamOptions => map.remove("stream_options").is_some(),
        Setting::Summary => map
            .get_mut("reasoning")
            .and_then(Value::as_object_mut)
            .is_some_and(|r| r.remove("summary").is_some()),
        Setting::Thinking => {
            let mut hit = false;
            for k in ["reasoning", "reasoning_effort", "thinking", "output_config", "include", "temperature"] {
                hit |= map.remove(k).is_some();
            }
            // Without the setting there must be no trace of it in the conversation either.
            drop_carried(p, payload) | hit
        }
    }
}

fn drop_carried(p: &Provider, payload: &mut Value) -> bool {
    if p.wire == Wire::Claude {
        return claude::drop_carried(payload);
    }
    if let Some(items) = payload.get_mut("input").and_then(Value::as_array_mut) {
        let before = items.len();
        items.retain(|i| i["type"] != "reasoning");
        return items.len() != before;
    }
    let mut hit = false;
    for m in payload.get_mut("messages").and_then(Value::as_array_mut).into_iter().flatten() {
        if let Some(m) = m.as_object_mut() {
            for k in ["reasoning_details", "reasoning", "reasoning_content"] {
                hit |= m.remove(k).is_some();
            }
            let pieces = m.get_mut("content").and_then(Value::as_array_mut);
            if let Some(list) = pieces.filter(|_| p.id == "mistral") {
                let before = list.len();
                list.retain(|b| b["type"] != "thinking");
                hit |= list.len() != before;
            }
        }
    }
    hit
}

struct Call {
    http: ureq::Agent,
    refused: Refused,
    p: &'static Provider,
    base: String,
    key: String,
    model: String,
    payload: Value,
}

impl Call {
    fn send(&self) -> Result<ureq::Response, (u16, ProviderError)> {
        let path = match self.p.wire {
            Wire::Chat => "chat/completions",
            Wire::Responses => "responses",
            Wire::Claude => "messages",
        };
        let req = self
            .http
            .post(&format!("{}/{path}", self.base.trim_end_matches('/')))
            .set("Content-Type", "application/json")
            .set("Accept", "text/event-stream, application/json")
            .set("Accept-Encoding", "identity");
        let body = encode(&self.payload).map_err(|e| (0, e))?;
        match sign(req, Some(self.p), &self.key).send_string(&body) {
            Ok(r) => Ok(r),
            Err(ureq::Error::Status(code, r)) => Err((code, http_error(code, r))),
            Err(ureq::Error::Transport(t)) => Err((0, transport_error(&self.base, &t))),
        }
    }

    /// Models change faster than any list of what they accept, so a request that is refused over
    /// one of these settings goes out again without it, and the setting stays off for that model.
    fn open(mut self) -> Result<ureq::Response, ProviderError> {
        let name = |x: Setting| (self.model.clone(), x);
        let known: Vec<Setting> = {
            let r = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
            [Setting::StreamOptions, Setting::Summary, Setting::Thinking].into_iter().filter(|x| r.contains(&name(*x))).collect()
        };
        for x in known {
            without(self.p, x, &mut self.payload);
        }
        let (code, first) = match self.send() {
            Ok(r) => return Ok(r),
            Err(e) => e,
        };
        let said = first.message.to_ascii_lowercase();
        let about = |words: &[&str]| words.iter().any(|w| said.contains(w));
        if !matches!(code, 400 | 422) || first.kind != ErrorKind::ProviderRefused {
            return Err(first);
        }
        let mut steps: Vec<Option<Setting>> = Vec::new();
        if about(&["stream_options"]) {
            steps.push(Some(Setting::StreamOptions));
        } else if about(&[
            "reason", "think", "effort", "summar", "signature", "encrypted", "temperature", "verified", "unsupported",
            "unrecognized", "unknown", "extra", "not support", "not permitted",
        ]) {
            steps = vec![Some(Setting::Summary), None, Some(Setting::Thinking)];
        }
        let mut dropped = Vec::new();
        for step in steps {
            let changed = match step {
                Some(x) => without(self.p, x, &mut self.payload),
                None => drop_carried(self.p, &mut self.payload),
            };
            if !changed {
                continue;
            }
            dropped.extend(step);
            match self.send() {
                Ok(r) => {
                    let mut known = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
                    known.extend(dropped.into_iter().map(|x| (self.model.clone(), x)));
                    return Ok(r);
                }
                Err((400 | 422, _)) => {}
                Err((_, e)) => return Err(e),
            }
        }
        Err(first)
    }
}

/// What the rest of Chelus keeps of an answer.
fn settle(p: &Provider, s: &Settings, mut msg: Value) -> Result<Value, ProviderError> {
    let empty = |m: &Value| m.get("content").and_then(Value::as_str).unwrap_or("").is_empty() && m.get("tool_calls").is_none();
    if empty(&msg) && matches!(msg["_finish_reason"].as_str(), Some("content_filter" | "safety")) {
        return Err(ProviderError::permanent("the model's safety filter stopped the answer. Rephrase the request")
            .of(ErrorKind::ProviderRefused));
    }
    if !keeps_thinking(p, &s.model) {
        if let Some(m) = msg.as_object_mut() {
            m.remove("reasoning_content");
        }
    }
    let u = &msg["_usage"];
    let cached = u.pointer("/prompt_tokens_details/cached_tokens").or_else(|| u.get("cached_tokens")).and_then(Value::as_i64);
    if let (Some(hit), None, Some(all)) = (cached, u.get("prompt_cache_hit_tokens"), u.get("prompt_tokens").and_then(Value::as_i64)) {
        msg["_usage"]["prompt_cache_hit_tokens"] = json!(hit);
        msg["_usage"]["prompt_cache_miss_tokens"] = json!((all - hit).max(0));
    }
    Ok(msg)
}

/// The answer of a Responses stream, with the thinking behind its tool calls under `_carry`.
fn read_responses(raw: &[u8]) -> Result<Value, ProviderError> {
    let (mut msg, items) = parse_responses(raw, "model API")?;
    let sealed = |i: &Value| i["type"] == "reasoning" && i["encrypted_content"].is_string();
    if msg.get("tool_calls").is_none() || !items.iter().any(sealed) {
        return Ok(msg);
    }
    let kept = items.iter().filter_map(|i| {
        let keys: &[&str] = match i["type"].as_str()? {
            "reasoning" if sealed(i) => &["type", "id", "summary", "encrypted_content"],
            "message" => &["type", "role", "content", "phase"],
            "function_call" => &["type", "call_id", "name", "arguments"],
            _ => return None,
        };
        let picked = keys.iter().filter_map(|k| Some((k.to_string(), i.get(k)?.clone())));
        Some(Value::Object(picked.collect()))
    });
    let kept: Vec<Value> = kept.collect();
    msg["_carry"] = json!({ "items": kept });
    Ok(msg)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ask(
    http: ureq::Agent,
    refused: Refused,
    p: &'static Provider,
    s: &Settings,
    key: &str,
    messages: &[Value],
    tools: &[Value],
    max_tokens: Option<i64>,
    live: &mut Live<'_>,
) -> Result<Value, ProviderError> {
    let (payload, mark) = build(p, s, messages, tools, max_tokens);
    let call = Call {
        http,
        refused,
        p,
        base: s.base_url.clone(),
        key: key.to_string(),
        model: s.model.clone(),
        payload,
    };
    let open = move || call.open();
    let msg = match p.wire {
        Wire::Chat => stream::own_chat(open, live),
        Wire::Responses => stream::codex(open, live, read_responses),
        Wire::Claude => claude::read(open, mark, live),
    }?;
    settle(p, s, msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(id: &str, model: &str) -> (&'static Provider, Settings) {
        let p = providers::find(id).unwrap();
        let s = Settings { provider: id.into(), base_url: p.base_url.into(), model: model.into(), thinking: true, ..Settings::default() };
        (p, s)
    }

    fn after_a_tool() -> Vec<Value> {
        let call = |a: &str| json!({ "id": "x", "type": "function", "function": { "name": "f", "arguments": a } });
        vec![
            json!({ "role": "user", "content": "1" }),
            json!({ "role": "assistant", "content": "", "reasoning_content": "hm", "tool_calls": [call("{}")] }),
            json!({ "role": "tool", "tool_call_id": "x", "content": "r" }),
            json!({ "role": "user", "content": "2" }),
            json!({ "role": "assistant", "content": null, "tool_calls": [call("{broken")] }),
            json!({ "role": "tool", "tool_call_id": "x", "content": "r" }),
        ]
    }

    #[test]
    fn a_conversation_started_elsewhere_goes_on() {
        let (p, s) = set("gemini", "gemini-3-flash");
        let (v, _) = build(p, &s, &after_a_tool(), &[], None);
        let calls: Vec<&Value> = v["messages"].as_array().unwrap().iter().filter_map(|m| m["tool_calls"].get(0)).collect();
        assert!(calls[0].get("extra_content").is_none(), "only the current turn's calls need it");
        assert_eq!(calls[1]["extra_content"]["google"]["thought_signature"], NO_SIGNATURE);
        assert_eq!(calls[1]["function"]["arguments"], "{}");

        let (p, s) = set("mistral", "mistral-medium-latest");
        let (v, _) = build(p, &s, &after_a_tool(), &[], None);
        let roles: Vec<&str> = v["messages"].as_array().unwrap().iter().map(|m| m["role"].as_str().unwrap()).collect();
        assert_eq!(roles, ["user", "assistant", "tool", "assistant", "user", "assistant", "tool"]);
        assert_ne!(v["messages"][1]["tool_calls"][0]["id"], v["messages"][5]["tool_calls"][0]["id"]);

        let (p, s) = set("moonshot", "kimi-k3");
        let (v, _) = build(p, &s, &after_a_tool(), &[], None);
        assert_eq!(v["messages"][4]["reasoning_content"], " ", "it refuses a call without any");
    }

    #[test]
    fn an_existing_openrouter_or_openai_config_is_asked_the_right_way() {
        let (_, mut s) = set("openrouter", "deepseek/deepseek-v4-pro");
        s.provider = "openai".into();
        assert_eq!(of(&s).unwrap().id, "openrouter");
        s.base_url = "https://api.openai.com/v1".into();
        assert_eq!(of(&s).unwrap().wire, Wire::Responses);
        s.model = "gpt-4.1".into();
        s.temperature = 0.5;
        let (v, _) = build(of(&s).unwrap(), &s, &after_a_tool(), &[], None);
        assert!(v.get("reasoning").is_none() && v["temperature"] == 0.5);
        s.base_url = "https://example.com/v1".into();
        assert!(of(&s).is_none());
    }
}
