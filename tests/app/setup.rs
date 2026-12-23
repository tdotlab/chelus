use std::fs;

use base64::Engine;
use serde_json::{json, Value};

use crate::harness::*;

fn jwt(claims: Value) -> String {
    let b = |v: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v);
    format!("{}.{}.x", b("{}"), b(&claims.to_string()))
}

fn token() -> String {
    jwt(json!({ "exp": 4_000_000_000i64, "email": "someone@example.com",
        "https://api.openai.com/auth": { "chatgpt_plan_type": "plus", "chatgpt_account_id": "acct" } }))
}

/// Signs people in, lists models and answers as ChatGPT does.
fn chatgpt(polls_before_yes: usize) -> Mock {
    let polls = std::sync::atomic::AtomicUsize::new(0);
    Mock::new(move |r, _| match r.path.split('?').next().unwrap() {
        "/api/accounts/deviceauth/usercode" => {
            Resp::Json(200, json!({ "device_auth_id": "d1", "user_code": "ABCD-1234", "interval": 1 }))
        }
        "/api/accounts/deviceauth/token" => {
            if polls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < polls_before_yes {
                Resp::Json(403, json!({}))
            } else {
                Resp::Json(200, json!({ "authorization_code": "c1", "code_verifier": "v1" }))
            }
        }
        "/oauth/token" => Resp::Json(200, json!({ "access_token": token(), "refresh_token": "r1", "id_token": token() })),
        "/models" => Resp::Json(200, json!({ "models": [
            { "slug": "gpt-hidden", "visibility": "hide" },
            { "slug": "gpt-small", "display_name": "GPT Small", "default_reasoning_level": "low",
              "supported_reasoning_levels": [{ "effort": "low" }, { "effort": "high" }] },
            { "slug": "gpt-large", "display_name": "GPT Large", "default_reasoning_level": "medium",
              "supported_reasoning_levels": [{ "effort": "medium" }, { "effort": "xhigh" }, { "effort": "unheard-of" }] },
        ] })),
        _ => {
            let ev = |v: Value| Bit::Say(format!("event: x\ndata: {v}\n\n"));
            Resp::Stream(vec![
                ev(json!({ "type": "response.reasoning_summary_text.delta", "delta": "Hmm." })),
                ev(json!({ "type": "response.output_text.delta", "delta": "Signed " })),
                Bit::Wait(50),
                ev(json!({ "type": "response.output_text.delta", "delta": "in." })),
                ev(json!({ "type": "response.output_item.done", "item": { "type": "message", "role": "assistant",
                    "content": [{ "type": "output_text", "text": "Signed in." }] } })),
                ev(json!({ "type": "response.completed", "response": { "id": "r", "status": "completed",
                    "usage": { "input_tokens": 10, "output_tokens": 2 } } })),
            ])
        }
    })
}

fn codex_phone(mock: &Mock) -> Phone {
    let phone = Phone::new();
    phone.config(&format!("provider = \"codex\"\nbase_url = \"{}\"\nmodel = \"gpt-old\"\napi_max_retries = 0", mock.url));
    phone
}

#[test]
fn signing_in_with_chatgpt_ends_in_a_streamed_reply() {
    let mock = chatgpt(1);
    let phone = codex_phone(&mock);
    let mut c = phone.wake(&[("CHELUS_CODEX_ISSUER", &mock.url)]);
    let st = c.ok("hello", json!({ "protocol": 1 }));
    assert_eq!((st["model"]["ready"].as_bool(), st["model"]["problem"]["type"].as_str()), (Some(false), Some("signed_out")));
    assert_eq!(c.ok("signin.status", json!({})), json!({ "signed_in": false }));
    let code = c.ok("signin.start", json!({}));
    assert_eq!(code["code"], "ABCD-1234");
    assert_eq!(code["url"], format!("{}/codex/device", mock.url));
    let done = c.event("signin.state");
    assert_eq!((done["state"].as_str(), done["plan"].as_str(), done["email"].as_str()), (Some("done"), Some("plus"), Some("someone@example.com")));
    assert_eq!((done["model"]["ready"].as_bool(), done["model"]["model"].as_str(), done["model"]["reasoning"].as_str()), (Some(true), Some("gpt-small"), Some("low")));
    let list = c.ok("model.list", json!({}));
    assert_eq!(list["models"], json!([
        { "id": "gpt-small", "name": "GPT Small", "reasoning": ["off", "low", "high"] },
        { "id": "gpt-large", "name": "GPT Large", "reasoning": ["off", "medium", "xhigh"] },
    ]));
    let s = c.session();
    let turn = c.talk(s, "Hello?");
    assert_eq!(turn["reply"], "Signed in.");
    assert_eq!(c.events("reply.delta").len(), 2);
    assert_eq!(c.events("thinking.delta").len(), 1);
    assert_eq!(c.ok("signin.out", json!({}))["signed_in"], false);
    assert_eq!(c.fails("chat.send", json!({ "session": s, "text": "Hi" })), "signed_out");
    // No token on the pipe, ever.
    assert!(!json!(c.log).to_string().contains(&token()));
}

#[test]
fn another_model_keeps_the_reasoning_level_only_if_it_knows_it() {
    let mock = chatgpt(0);
    let phone = codex_phone(&mock);
    let mut c = phone.wake(&[("CHELUS_CODEX_ISSUER", &mock.url)]);
    c.ok("hello", json!({ "protocol": 1 }));
    c.ok("signin.start", json!({}));
    c.event("signin.state");
    c.ok("model.list", json!({}));
    let mut set = |p: Value| {
        let m = c.ok("model.set", p)["model"].clone();
        (m["model"].as_str().unwrap().to_string(), m["reasoning"].as_str().unwrap().to_string())
    };
    let is = |m: &str, r: &str| (m.to_string(), r.to_string());
    assert_eq!(set(json!({ "reasoning": "high" })), is("gpt-small", "high"));
    assert_eq!(set(json!({ "model": "gpt-large" })), is("gpt-large", "medium"), "it has no high, so its own default");
    assert_eq!(set(json!({ "model": "gpt-small", "reasoning": "high" })), is("gpt-small", "high"));
    assert_eq!(set(json!({ "reasoning": "off" })), is("gpt-small", "off"));
    assert_eq!(set(json!({ "model": "gpt-large" })), is("gpt-large", "off"));
    assert_eq!(set(json!({ "model": "never-listed" })), is("never-listed", "off"), "nothing is known about it");
}

#[test]
fn a_sign_in_can_be_cancelled_and_started_over() {
    let mock = chatgpt(1000);
    let phone = codex_phone(&mock);
    let mut c = phone.wake(&[("CHELUS_CODEX_ISSUER", &mock.url)]);
    c.ok("hello", json!({ "protocol": 1 }));
    c.ok("signin.start", json!({}));
    c.ok("signin.start", json!({}));
    assert_eq!(c.ok("signin.cancel", json!({}))["cancelled"], true);
    assert_eq!(c.event("signin.state")["state"], "cancelled");
    c.listen(1300);
    assert_eq!(c.events("signin.state").len(), 1, "the one that was replaced ends without a word");
    assert_eq!(c.ok("signin.cancel", json!({}))["cancelled"], false);
}

#[test]
fn a_key_is_checked_before_it_is_kept_and_never_shown() {
    let mock = Mock::new(|r, _| {
        if r.path != "/models" {
            return say(&["Key works."]);
        }
        if r.head.contains(KEY) {
            Resp::Json(200, json!({ "data": [{ "id": "small" }, { "id": "large" }] }))
        } else {
            Resp::Json(401, json!({ "error": { "message": format!("Incorrect API key provided: {KEY}") } }))
        }
    });
    let phone = Phone::new();
    // An old key in the environment must not win over the one just typed.
    let mut c = phone.wake(&[("OPENAI_API_KEY", "sk-old-key-from-somewhere"), ("DEEPSEEK_API_KEY", "")]);
    c.ok("hello", json!({ "protocol": 1 }));
    let p = |key: &str| json!({ "provider": "openai", "key": key, "base_url": mock.url });
    assert_eq!(c.fails("key.check", p("sk-wrong")), "key_rejected");
    assert_eq!(c.fails("key.check", p("not a key")), "key_rejected");
    assert!(!json!(c.log).to_string().contains(KEY), "a service that repeats the key doesn't leak it");
    let ok = c.ok("key.check", p(KEY));
    assert_eq!((ok["ok"].as_bool(), ok["checked"].as_bool(), &ok["models"]), (Some(true), Some(true), &json!(["large", "small"])));
    assert!(!phone.path("cfg/openai.key").exists(), "checking keeps nothing");
    assert_eq!(c.fails("key.save", p(KEY)), "bad_request", "which model?");
    let mut save = p(KEY);
    save["model"] = json!("small");
    let saved = c.ok("key.save", save);
    assert_eq!((saved["model"]["ready"].as_bool(), saved["model"]["model"].as_str()), (Some(true), Some("small")));
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(fs::metadata(phone.path("cfg/openai.key")).unwrap().permissions().mode() & 0o777, 0o600);
    let s = c.session();
    assert_eq!(c.talk(s, "Hi")["reply"], "Key works.");
    assert!(mock.seen.lock().unwrap().last().unwrap().head.contains(KEY));
    assert_eq!(c.ok("model.set", json!({ "model": "large" }))["model"]["model"], "large");
    assert_eq!(c.fails("model.set", json!({ "reasoning": "lots" })), "bad_request");
    assert_eq!(c.fails("model.set", json!({})), "bad_request");
    let l = c.ok("model.list", json!({}));
    assert_eq!((l["current"].as_str(), l["models"].as_array().unwrap().len()), (Some("large"), 2));
    let (_, log) = c.close();
    assert!(!json!(log).to_string().contains(KEY));
}

#[test]
fn a_key_only_travels_encrypted_and_an_open_list_proves_nothing() {
    let mock = Mock::new(|_, _| Resp::Json(200, json!({ "data": [{ "id": "m" }] })));
    let phone = Phone::new();
    let mut c = phone.hello();
    for url in ["http://example.com/v1", "ftp://example.com", "nonsense", "http://8.8.8.8"] {
        assert_eq!(c.fails("key.check", json!({ "provider": "openai", "key": KEY, "base_url": url })), "bad_request", "{url}");
        assert_eq!(c.fails("key.save", json!({ "provider": "openai", "key": KEY, "base_url": url, "model": "m" })), "bad_request");
    }
    let r = c.ok("key.check", json!({ "provider": "openai", "key": KEY, "base_url": mock.url }));
    assert_eq!((r["ok"].as_bool(), r["checked"].as_bool()), (Some(true), Some(false)));
}
