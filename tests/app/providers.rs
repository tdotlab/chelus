//! Each service Chelus knows by name, against a server that answers the way its documentation says.

use std::fs;
use std::io::Write;
use std::process::Stdio;

use serde_json::{json, Value};

use crate::harness::*;

const IDS: [&str; 10] =
    ["openrouter", "anthropic", "openai", "gemini", "xai", "deepseek", "mistral", "groq", "moonshot", "zai"];

fn sse(list: &[Value]) -> Resp {
    Resp::Stream(list.iter().map(|v| Bit::Say(format!("data: {v}\n\n"))).collect())
}

fn phone_for(id: &str, mock: &Mock, more: &str) -> Phone {
    let p = Phone::new();
    // At an address of its own, `openai` means any compatible service; this is OpenAI's own way.
    let name = if id == "openai" { "openai-responses" } else { id };
    p.config(&format!("provider = \"{name}\"\nbase_url = \"{}\"\napi_max_retries = 0\nautorecover_cycles = 0\n{more}\n", mock.url));
    fs::write(p.path(&format!("cfg/{id}.key")), KEY).unwrap();
    fs::write(p.path("home/fact.txt"), "the fact is 42\n").unwrap();
    p
}

const ARGS: &str = "{\"path\":\"fact.txt\"}";

/// Asks for a file, in the service's own way of writing.
fn wants_file(id: &str) -> Resp {
    let chat = |mut deltas: Vec<Value>| {
        let last = deltas.pop().unwrap();
        let mut out: Vec<Value> =
            deltas.into_iter().map(|d| json!({ "choices": [{ "index": 0, "delta": d, "finish_reason": null }] })).collect();
        out.push(json!({ "choices": [{ "index": 0, "delta": last, "finish_reason": "tool_calls" }],
            "usage": { "prompt_tokens": 50, "completion_tokens": 9, "prompt_tokens_details": { "cached_tokens": 20 } } }));
        sse(&out)
    };
    let call = |id: &str| json!({ "tool_calls": [{ "index": 0, "id": id, "type": "function",
        "function": { "name": "read_file", "arguments": ARGS } }] });
    match id {
        "anthropic" => sse(&[
            json!({ "type": "message_start", "message": { "usage": { "input_tokens": 5, "cache_read_input_tokens": 40, "cache_creation_input_tokens": 3, "output_tokens": 1 } } }),
            json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "thinking", "thinking": "", "signature": "" } }),
            json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "thinking_delta", "thinking": "Let me " } }),
            json!({ "type": "ping" }),
            json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "thinking_delta", "thinking": "look." } }),
            json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "signature_delta", "signature": "SEAL" } }),
            json!({ "type": "content_block_stop", "index": 0 }),
            json!({ "type": "content_block_start", "index": 1, "content_block": { "type": "tool_use", "id": "toolu_1", "name": "read_file", "input": {} } }),
            json!({ "type": "content_block_delta", "index": 1, "delta": { "type": "input_json_delta", "partial_json": "{\"path\":" } }),
            json!({ "type": "content_block_delta", "index": 1, "delta": { "type": "input_json_delta", "partial_json": "\"fact.txt\"}" } }),
            json!({ "type": "content_block_stop", "index": 1 }),
            json!({ "type": "message_delta", "delta": { "stop_reason": "tool_use" }, "usage": { "output_tokens": 30 } }),
            json!({ "type": "message_stop" }),
        ]),
        "openai" | "xai" => {
            let thought = json!({ "type": "reasoning", "id": "rs_1", "status": "completed", "summary": [], "encrypted_content": "SEAL" });
            let call = json!({ "type": "function_call", "id": "fc_1", "call_id": "call_1", "name": "read_file", "arguments": ARGS, "status": "completed" });
            sse(&[
                json!({ "type": "response.reasoning_summary_text.delta", "delta": "Let me look." }),
                json!({ "type": "response.output_item.done", "output_index": 0, "item": thought }),
                json!({ "type": "response.output_item.done", "output_index": 1, "item": call }),
                json!({ "type": "response.completed", "response": { "status": "completed", "usage": {
                    "input_tokens": 48, "output_tokens": 30, "input_tokens_details": { "cached_tokens": 40 } } } }),
            ])
        }
        "openrouter" => chat(vec![
            json!({ "reasoning": "Let me ", "reasoning_details": [{ "type": "reasoning.text", "index": 0, "format": "f", "text": "Let me " }] }),
            json!({ "reasoning": "look.", "reasoning_details": [{ "type": "reasoning.text", "index": 0, "format": "f", "text": "look.", "signature": "SEAL" }] }),
            call("toolu_1"),
        ]),
        "gemini" => {
            let mut c = call("function-call-1");
            c["tool_calls"][0]["extra_content"] = json!({ "google": { "thought_signature": "SEAL" } });
            chat(vec![c])
        }
        "mistral" => chat(vec![
            json!({ "content": [{ "type": "thinking", "thinking": [{ "type": "text", "text": "Let me look." }] }] }),
            json!({ "content": "" }),
            call("abcdefghi-too-long"),
        ]),
        "groq" => chat(vec![json!({ "reasoning": "Let me look." }), call("fc_1")]),
        _ => chat(vec![json!({ "content": "", "reasoning_content": "Let me look." }), call("read_file:0")]),
    }
}

fn answers(id: &str) -> Resp {
    match id {
        "anthropic" => sse(&[
            json!({ "type": "message_start", "message": { "usage": { "input_tokens": 9, "output_tokens": 1 } } }),
            json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": "" } }),
            json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": "It is " } }),
            json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": "42." } }),
            json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn" }, "usage": { "output_tokens": 5 } }),
            json!({ "type": "message_stop" }),
        ]),
        "openai" | "xai" => sse(&[
            json!({ "type": "response.output_text.delta", "delta": "It is " }),
            json!({ "type": "response.output_text.delta", "delta": "42." }),
            json!({ "type": "response.completed", "response": { "status": "completed", "usage": { "input_tokens": 9, "output_tokens": 5 } } }),
        ]),
        _ => say(&["It is ", "42."]),
    }
}

fn talks_and_uses_tools(id: &'static str) -> (Vec<Value>, Vec<String>) {
    let mock = Mock::new(move |_, n| if n == 0 { wants_file(id) } else { answers(id) });
    let phone = phone_for(id, &mock, "thinking = true\nreasoning_effort = \"medium\"");
    let mut c = phone.hello();
    assert_eq!((c.state["model"]["provider"].as_str(), c.state["model"]["ready"].as_bool()), (Some(id), Some(true)), "{id}");
    let s = c.session();
    let turn = c.talk(s, "What does fact.txt say?");
    assert_eq!(turn["reply"], "It is 42.", "{id}");
    assert_eq!(c.events("reply.delta").len(), 2, "{id}: the reply arrives as it is written");
    if id != "gemini" {
        assert!(!c.events("thinking.delta").is_empty(), "{id}: thinking is shown");
    }
    c.talk(s, "Thanks.");
    let (_, log) = c.close();
    assert!(!json!(log).to_string().contains(KEY), "{id}");
    let db = phone.db();
    let rows: String = db.query_row("SELECT group_concat(body) FROM messages", [], |r| r.get(0)).unwrap();
    assert!(!rows.contains("SEAL") && !rows.contains("_carry"), "{id}: only this turn needs it");
    let seen = mock.seen.lock().unwrap();
    assert_eq!(seen.len(), 3, "{id}");
    (seen.iter().map(|r| r.body.clone()).collect(), seen.iter().map(|r| format!("{} {}", r.path, r.head)).collect())
}

#[test]
fn every_service_talks_streams_and_uses_tools() {
    let all: Vec<_> = std::thread::scope(|sc| {
        let runs: Vec<_> = IDS.iter().map(|id| sc.spawn(move || talks_and_uses_tools(id))).collect();
        IDS.iter().zip(runs).map(|(id, r)| (*id, r.join().unwrap())).collect()
    });
    for (id, (bodies, heads)) in all {
        let (first, second, third) = (&bodies[0], &bodies[1], &bodies[2]);
        assert_eq!(first["stream"], true, "{id}");
        assert!(first["tools"].as_array().is_some_and(|t| !t.is_empty()), "{id}");
        let key_line = if id == "anthropic" { format!("x-api-key: {KEY}") } else { format!("Authorization: Bearer {KEY}") };
        assert!(heads[0].contains(&key_line), "{id}");
        let path = match id {
            "anthropic" => "/messages ",
            "openai" | "xai" => "/responses ",
            _ => "/chat/completions ",
        };
        assert!(heads[0].starts_with(path), "{id}: {}", heads[0]);
        let msgs = second["messages"].as_array().cloned().unwrap_or_default();
        let asked = msgs.iter().find(|m| m.get("tool_calls").is_some()).cloned().unwrap_or(Value::Null);
        let result = msgs.last().cloned().unwrap_or(Value::Null);
        match id {
            "anthropic" => {
                assert!(heads[0].contains("anthropic-version: 2026-10-21"));
                assert_eq!(first["thinking"], json!({ "type": "adaptive", "display": "summarized" }));
                assert_eq!(first["output_config"]["effort"], "medium");
                assert!(first["system"].is_string() && first.get("temperature").is_none());
                assert!(first["tools"][0]["input_schema"].is_object());
                assert_eq!(msgs[1]["content"], json!([
                    { "type": "thinking", "thinking": "Let me look.", "signature": "SEAL" },
                    { "type": "tool_use", "id": "toolu_1", "name": "read_file", "input": { "path": "fact.txt" } },
                ]));
                assert_eq!((result["role"].as_str(), result["content"][0]["type"].as_str()), (Some("user"), Some("tool_result")));
                assert!(result["content"][0]["content"].as_str().unwrap().contains("42"));
                assert!(!third.to_string().contains("SEAL"));
            }
            "openai" | "xai" => {
                assert_eq!((first["store"].as_bool(), &first["include"]), (Some(false), &json!(["reasoning.encrypted_content"])));
                assert_eq!(first["reasoning"]["effort"], "medium");
                assert_eq!(first["reasoning"].get("summary").is_some(), id == "openai");
                let input = second["input"].as_array().unwrap();
                let n = input.len();
                assert_eq!(input[n - 3], json!({ "type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "SEAL" }));
                assert_eq!(input[n - 2], json!({ "type": "function_call", "call_id": "call_1", "name": "read_file", "arguments": ARGS }));
                assert_eq!((input[n - 1]["type"].as_str(), input[n - 1]["call_id"].as_str()), (Some("function_call_output"), Some("call_1")));
                assert!(!third.to_string().contains("SEAL"));
            }
            _ => {
                assert_eq!(result["role"], "tool", "{id}");
                assert_eq!(result["tool_call_id"], asked["tool_calls"][0]["id"], "{id}");
                assert!(result["content"].as_str().unwrap().contains("42"), "{id}");
            }
        }
        match id {
            "openrouter" => {
                assert_eq!(first["reasoning"], json!({ "effort": "medium" }));
                assert_eq!(asked["reasoning_details"], json!([{ "type": "reasoning.text", "index": 0, "format": "f", "text": "Let me look.", "signature": "SEAL" }]));
            }
            "gemini" => {
                assert_eq!(first["reasoning_effort"], "medium");
                assert_eq!(asked["tool_calls"][0]["extra_content"]["google"]["thought_signature"], "SEAL");
            }
            "mistral" => {
                assert_eq!(first["reasoning_effort"], "high");
                assert!(first.get("stream_options").is_none());
                assert_eq!(asked["content"][0]["thinking"][0]["text"], "Let me look.");
                assert_eq!(asked["tool_calls"][0]["id"].as_str().unwrap().len(), 9);
            }
            "groq" => {
                assert_eq!((first["reasoning_effort"].as_str(), first["max_completion_tokens"].as_i64()), (Some("medium"), Some(4096)));
                assert!(first.get("max_tokens").is_none() && asked.get("reasoning").is_none());
            }
            "moonshot" | "zai" => {
                assert_eq!(first["reasoning_effort"], "high");
                assert_eq!(asked["reasoning_content"], "Let me look.");
                assert!(third.to_string().contains("Let me look."), "{id} wants to see earlier turns' thinking too");
            }
            "deepseek" => assert_eq!(asked["reasoning_content"], "Let me look."),
            _ => {}
        }
    }
}

#[test]
fn a_stop_ends_any_of_them_at_once() {
    std::thread::scope(|sc| {
        for id in ["openrouter", "anthropic", "openai"] {
            sc.spawn(move || {
                let mock = Mock::new(move |_, _| {
                    let Resp::Stream(mut bits) = answers(id) else { unreachable!() };
                    let at = bits.len() - if id == "openrouter" { 3 } else { 2 };
                    bits.insert(at, Bit::Wait(8000));
                    Resp::Stream(bits)
                });
                let phone = phone_for(id, &mock, "");
                let mut c = phone.hello();
                let s = c.session();
                c.send(s, "Hi");
                c.event("reply.delta");
                let t = std::time::Instant::now();
                c.ok("chat.stop", json!({ "session": s }));
                c.event("turn.stopped");
                assert!(t.elapsed().as_secs() < 3, "{id}");
            });
        }
    });
}

#[test]
fn a_setting_the_model_refuses_is_left_out_from_then_on() {
    std::thread::scope(|sc| {
        for (id, words) in [
            ("openai", "Unsupported parameter: 'reasoning.effort' is not supported with this model."),
            ("anthropic", "adaptive thinking is not supported on this model"),
            ("mistral", "reasoning_effort: extra inputs are not permitted"),
            ("openrouter", "Reasoning is mandatory for this endpoint and cannot be disabled."),
        ] {
            sc.spawn(move || {
                let has = |b: &Value| ["reasoning", "reasoning_effort", "thinking", "output_config"].iter().any(|k| b.get(k).is_some());
                let mock = Mock::new(move |r, _| {
                    if has(&r.body) {
                        Resp::Json(400, json!({ "error": { "message": words, "type": "invalid_request_error" } }))
                    } else {
                        answers(id)
                    }
                });
                let phone = phone_for(id, &mock, if id == "openrouter" { "thinking = false" } else { "thinking = true" });
                let mut c = phone.hello();
                let s = c.session();
                assert_eq!(c.talk(s, "Hi")["reply"], "It is 42.", "{id}");
                let before = mock.seen.lock().unwrap().len();
                assert_eq!(c.talk(s, "And again")["reply"], "It is 42.", "{id}");
                assert_eq!(mock.seen.lock().unwrap().len(), before + 1, "{id}: asked the right way at once");
            });
        }
    });
}

#[test]
fn each_service_has_its_own_way_to_say_no() {
    let e = |code: u16, v: Value| Resp::Json(code, v);
    let cases = vec![
        ("anthropic", e(401, json!({ "type": "error", "error": { "type": "authentication_error", "message": "invalid x-api-key" } })), "key_rejected"),
        ("anthropic", e(400, json!({ "type": "error", "error": { "type": "invalid_request_error", "message": "Your credit balance is too low to access the Anthropic API." } })), "no_credit"),
        ("anthropic", e(529, json!({ "type": "error", "error": { "type": "overloaded_error", "message": "Overloaded" } })), "provider_down"),
        ("anthropic", sse(&[json!({ "type": "error", "error": { "type": "overloaded_error", "message": "Overloaded" } })]), "provider_down"),
        ("anthropic", sse(&[
            json!({ "type": "message_start", "message": { "usage": {} } }),
            json!({ "type": "message_delta", "delta": { "stop_reason": "refusal" } }),
            json!({ "type": "message_stop" }),
        ]), "provider_refused"),
        ("openai", e(429, json!({ "error": { "message": "You exceeded your current quota", "type": "insufficient_quota", "code": "insufficient_quota" } })), "no_credit"),
        ("openai", sse(&[json!({ "type": "response.failed", "response": { "error": { "code": "insufficient_quota", "message": "No quota" } } })]), "no_credit"),
        ("xai", e(400, json!({ "code": "Client specified an invalid argument", "error": "Incorrect API key provided: xx. You can obtain an API key from the console." })), "key_rejected"),
        ("xai", e(403, json!({ "code": "x", "error": "Your team has either used all available credits or reached its monthly spending limit." })), "no_credit"),
        ("gemini", e(400, json!([{ "error": { "code": 400, "message": "API key not valid. Please pass a valid API key.", "status": "INVALID_ARGUMENT" } }])), "key_rejected"),
        ("openrouter", e(402, json!({ "error": { "code": 402, "message": "Insufficient credits" } })), "no_credit"),
        ("openrouter", e(200, json!({ "error": { "code": 502, "message": "Provider returned error" } })), "provider_down"),
        ("moonshot", e(429, json!({ "error": { "type": "exceeded_current_quota_error", "message": "Your account is suspended" } })), "no_credit"),
        ("zai", e(429, json!({ "error": { "code": "1113", "message": "Insufficient balance or no resource package." } })), "no_credit"),
        ("zai", e(429, json!({ "error": { "code": "1302", "message": "High concurrency usage" } })), "rate_limited"),
        ("mistral", e(401, json!({ "detail": "Unauthorized" })), "key_rejected"),
        ("groq", e(429, json!({ "error": { "type": "tokens", "code": "rate_limit_exceeded", "message": "Rate limit reached" } })), "rate_limited"),
    ];
    std::thread::scope(|sc| {
        for (id, resp, kind) in cases {
            sc.spawn(move || {
                let mock = Mock::script(vec![resp]);
                let phone = phone_for(id, &mock, "");
                let mut c = phone.hello();
                let s = c.session();
                c.send(s, "Hi");
                let e = c.event("turn.failed")["error"].clone();
                assert_eq!(e["type"], kind, "{id}: {e}");
            });
        }
        sc.spawn(|| {
            let mock = Mock::script(vec![Resp::Json(429, json!({ "error": { "code": 429, "message": "You exceeded your current quota",
                "details": [{ "@type": "type.googleapis.com/google.rpc.RetryInfo", "retryDelay": "34s" }] } }))]);
            let phone = phone_for("gemini", &mock, "");
            let mut c = phone.hello();
            let s = c.session();
            c.send(s, "Hi");
            let e = c.event("turn.failed")["error"].clone();
            assert_eq!(e["type"], "rate_limited", "a free Gemini key says this every minute");
            assert!(e["retry_at"].as_f64().unwrap() - chelus::store::now_secs() > 25.0);
        });
        sc.spawn(|| {
            let mock = Mock::script(vec![Resp::Json(403, json!({ "error": { "code": 403, "message": "Provider returned error",
                "metadata": { "provider_name": "Acme", "raw": "{\"error\":{\"message\":\"not in your region\"}}" } } }))]);
            let phone = phone_for("openrouter", &mock, "");
            let mut c = phone.hello();
            let s = c.session();
            c.send(s, "Hi");
            let e = c.event("turn.failed")["error"].clone();
            assert!(e["detail"].as_str().unwrap().contains("Acme said: not in your region"), "{e}");
        });
    });
}

#[test]
fn the_terminal_streams_from_them_too() {
    std::thread::scope(|sc| {
        for id in ["openrouter", "anthropic", "openai", "gemini"] {
            sc.spawn(move || {
                let mock = Mock::new(move |_, n| if n == 0 { wants_file(id) } else { answers(id) });
                let phone = phone_for(id, &mock, "");
                let mut child = phone.command().args(["ask", "What does fact.txt say?"])
                    .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
                child.stdin.take().unwrap().flush().unwrap();
                let out = child.wait_with_output().unwrap();
                let said = String::from_utf8_lossy(&out.stdout).into_owned();
                assert!(said.contains("It is 42."), "{id}: {said} {}", String::from_utf8_lossy(&out.stderr));
                assert_eq!(mock.seen.lock().unwrap()[0].body["stream"], true, "{id}");
            });
        }
    });
}

#[test]
fn the_app_gets_the_list_and_can_change_over() {
    let mock = Mock::new(|r, _| match r.path.split('?').next().unwrap() {
        "/models" => Resp::Json(200, json!({ "data": [
            { "id": "maker/big", "name": "Maker: Big", "supported_parameters": ["tools", "reasoning"],
              "reasoning": { "mandatory": true, "supported_efforts": ["high", "low"] } },
            { "id": "maker/plain", "name": "Maker: Plain", "supported_parameters": ["tools"] },
        ] })),
        "/key" if r.head.contains(KEY) => Resp::Json(200, json!({ "data": { "label": "x" } })),
        "/key" => Resp::Json(401, json!({ "error": { "message": "User not found.", "code": 401 } })),
        _ => say(&["Hello."]),
    });
    let phone = Phone::new();
    let mut c = phone.hello();
    let list = c.ok("provider.list", json!({}));
    let rows = list["providers"].as_array().unwrap();
    let ids: Vec<&str> = rows.iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(ids[..10], IDS);
    assert_eq!(ids[10..], ["codex", "custom"]);
    assert!(rows.iter().all(|r| r["ready"] == false && r["name"].is_string() && r["note"].is_string()));
    assert_eq!((rows[0]["kind"].as_str(), rows[10]["kind"].as_str(), rows[11]["kind"].as_str()), (Some("key"), Some("signin"), Some("address")));

    let p = |key: &str| json!({ "provider": "openrouter", "key": key, "base_url": mock.url });
    assert_eq!(c.fails("key.check", p("sk-or-wrong")), "key_rejected", "though its list is open to all");
    let ok = c.ok("key.check", p(KEY));
    assert_eq!((ok["checked"].as_bool(), &ok["models"]), (Some(true), &json!(["maker/big", "maker/plain"])));
    assert_eq!(ok["list"], json!([
        { "id": "maker/big", "name": "Maker: Big", "reasoning": ["low", "high"] },
        { "id": "maker/plain", "name": "Maker: Plain", "reasoning": [] },
    ]));
    let mut save = p(KEY);
    save["model"] = json!("maker/big");
    let m = c.ok("key.save", save)["model"].clone();
    assert_eq!((m["provider"].as_str(), m["provider_name"].as_str(), m["model"].as_str(), m["ready"].as_bool()),
        (Some("openrouter"), Some("OpenRouter"), Some("maker/big"), Some(true)));
    let s = c.session();
    assert_eq!(c.talk(s, "Hi")["reply"], "Hello.");

    // Picking the one in use changes the model at most.
    c.ok("provider.use", json!({ "provider": "openrouter", "model": "maker/plain" }));
    assert!(fs::read_to_string(phone.path("cfg/config.toml")).unwrap().contains(&mock.url));

    // A key for another one, without a model: it starts with the usual one.
    let m = c.ok("key.save", json!({ "provider": "anthropic", "key": KEY }))["model"].clone();
    assert_eq!((m["provider"].as_str(), m["model"].as_str(), m["reasoning"].as_str()), (Some("anthropic"), Some("claude-opus-5-6"), Some("medium")));
    let list = c.ok("provider.list", json!({}));
    assert_eq!(list["current"], "anthropic");
    let ready: Vec<&Value> = list["providers"].as_array().unwrap().iter().filter(|r| r["ready"] == true).map(|r| &r["id"]).collect();
    assert_eq!(ready, ["openrouter", "anthropic"]);
    let m = c.ok("provider.use", json!({ "provider": "openrouter" }))["model"].clone();
    assert_eq!((m["provider"].as_str(), m["model"].as_str()), (Some("openrouter"), Some("openrouter/auto")));
    assert_eq!(c.fails("provider.use", json!({ "provider": "groq" })), "signed_out");
    assert_eq!(c.fails("provider.use", json!({ "provider": "codex" })), "signed_out");
    assert_eq!(c.fails("provider.use", json!({ "provider": "nobody" })), "bad_request");

    // Any other address, and a key that would go to the wrong place.
    let other = |url: &str| json!({ "provider": "custom", "key": KEY, "base_url": url, "model": "m" });
    assert_eq!(c.fails("key.save", other("https://api.openai.com/v1")), "bad_request");
    assert_eq!(c.fails("key.check", json!({ "provider": "xai", "key": KEY, "base_url": "https://api.groq.com/openai/v1" })), "bad_request");
    c.ok("key.save", other(&mock.url));
    assert_eq!(c.talk(s, "Hi")["reply"], "Hello.");
    let list = c.ok("provider.list", json!({}));
    assert_eq!((list["current"].as_str(), list["providers"][11]["base_url"].as_str()), (Some("custom"), Some(mock.url.as_str())));
    let (_, log) = c.close();
    assert!(!json!(log).to_string().contains(KEY));
}

#[test]
fn a_key_that_an_older_setup_kept_for_another_service_never_goes_to_openai() {
    let mock = Mock::script(vec![say(&["Hello."])]);
    let phone = Phone::with(&mock, "");
    assert!(phone.path("cfg/openai.key").exists());
    let mut c = phone.hello();
    let list = c.ok("provider.list", json!({}));
    assert_eq!((list["current"].as_str(), list["providers"][2]["ready"].as_bool()), (Some("custom"), Some(false)));
    assert_eq!(c.fails("provider.use", json!({ "provider": "openai" })), "signed_out");
    let s = c.session();
    assert_eq!(c.talk(s, "Hi")["reply"], "Hello.", "and the old setup still works");
}

#[test]
fn config_files_from_before_still_mean_what_they_did() {
    let load = |text: &str| {
        let phone = Phone::new();
        phone.config(text);
        let out = phone.command().args(["config", "list"]).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
    };
    let (_, old) = load("provider = \"openai\"\nbase_url = \"https://example.com/v1\"\nmodel = \"m\"");
    for line in ["max_tokens = 2048 ", "request_timeout = 60 ", "thinking = false"] {
        assert!(old.contains(line), "{line}\n{old}");
    }
    let (_, deepseek) = load("");
    assert!(deepseek.contains("provider = \"deepseek\"") && deepseek.contains("max_tokens = 2048 "), "{deepseek}");
    let (_, groq) = load("provider = \"groq\"");
    for line in ["base_url = \"https://api.groq.com/openai/v1\"", "api_key_env = \"GROQ_API_KEY\"", "api_key_file = \"groq.key\"", "model = \"openai/gpt-oss-120b\"", "max_tokens = 4096"] {
        assert!(groq.contains(line), "{line}\n{groq}");
    }
    let (_, local) = load("profile = \"local\"");
    assert!(local.contains("base_url = \"http://127.0.0.1:8081/v1\"") && local.contains("max_tokens = 1536"), "{local}");
    for (bad, why) in [
        ("provider = \"banana\"", "openrouter"),
        ("provider = \"custom\"", "base_url is missing"),
        ("provider = \"anthropic\"\nbase_url = \"https://api.deepseek.com\"", "DeepSeek's address"),
    ] {
        let (ok, said) = load(bad);
        assert!(!ok && said.contains(why), "{said}");
    }
}
