use std::fs;
use std::net::TcpListener;

use serde_json::{json, Value};

use crate::harness::*;

fn failure_of(resp: Resp) -> Value {
    let mock = Mock::script(vec![resp]);
    let phone = Phone::with(&mock, "");
    let mut c = phone.hello();
    let s = c.session();
    c.send(s, "Hi");
    let e = c.event("turn.failed")["error"].clone();
    let items = c.ok("chat.open", json!({ "session": s }))["items"].clone();
    assert_eq!(items[1]["kind"], "notice", "{items}");
    assert!(!e.to_string().contains(KEY));
    e
}

#[test]
fn every_way_a_model_can_fail_has_its_own_type() {
    let err = |code: u16, m: &str| Resp::Json(code, json!({ "error": { "message": m } }));
    let cases = vec![
        (err(401, "bad key"), "key_rejected"),
        (err(402, "Insufficient Balance"), "no_credit"),
        (Resp::Json(429, json!({ "error": { "message": "quota", "code": "insufficient_quota" } })), "no_credit"),
        (err(429, "slow down"), "rate_limited"),
        (err(500, "oops"), "provider_down"),
        (err(404, "no such model"), "provider_refused"),
    ];
    std::thread::scope(|sc| {
        for (resp, kind) in cases {
            sc.spawn(move || assert_eq!(failure_of(resp)["type"], kind));
        }
        sc.spawn(|| {
            let e = failure_of(Resp::Head(429, "Retry-After: 90\r\nContent-Type: text/plain", "wait".to_string()));
            let wait = e["retry_at"].as_f64().unwrap() - chelus::store::now_secs();
            assert!((60.0..=91.0).contains(&wait), "{wait}");
        });
        sc.spawn(|| {
            // An error in the middle of a stream.
            let bits = vec![
                words("Well"),
                Bit::Say("data: {\"error\":{\"message\":\"overloaded\",\"code\":503}}\n\n".to_string()),
            ];
            assert_eq!(failure_of(Resp::Stream(bits))["type"], "provider_down");
        });
        sc.spawn(|| {
            // Nobody listens there.
            let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            let mock = Mock::script(vec![say(&["x"])]);
            let phone = Phone::with(&mock, "");
            let text = fs::read_to_string(phone.path("cfg/config.toml")).unwrap();
            phone.config(&text.replace(&mock.url, &format!("http://127.0.0.1:{port}")));
            let mut c = phone.hello();
            let s = c.session();
            c.send(s, "Hi");
            assert_eq!(c.event("turn.failed")["error"]["type"], "offline");
        });
        sc.spawn(|| {
            let mock = Mock::script(vec![Resp::Stream(vec![Bit::Wait(4000)])]);
            let phone = Phone::with(&mock, "request_timeout = 1.0");
            let mut c = phone.hello();
            let s = c.session();
            c.send(s, "Hi");
            assert_eq!(c.event("turn.failed")["error"]["type"], "timeout");
        });
    });
}

#[test]
fn a_phone_that_isnt_set_up_says_so() {
    let phone = Phone::new();
    let mut c = phone.hello();
    assert_eq!(c.state["model"]["ready"], false);
    assert_eq!(c.state["model"]["problem"]["type"], "signed_out");
    let s = c.state["session"].as_i64().unwrap();
    assert_eq!(c.fails("chat.send", json!({ "session": s, "text": "Hi" })), "signed_out");
}

#[test]
fn bad_requests_get_an_answer_and_the_pipe_lives_on() {
    let phone = Phone::new();
    let mut c = phone.wake(&[]);
    assert_eq!(c.fails("chat.list", json!({})), "bad_request", "hello comes first");
    assert_eq!(c.fails("hello", json!({ "protocol": 99 })), "unsupported");
    c.raw("this is not json");
    c.raw("[1,2]");
    c.raw("");
    c.raw(&format!("{{\"id\":7,\"method\":\"x\",\"pad\":\"{}\"}}", "y".repeat(1_100_000)));
    c.ok("hello", json!({ "protocol": 1 }));
    let lost: Vec<&Value> = c.log.iter().filter(|v| v["id"].is_null() && v.get("error").is_some()).collect();
    assert_eq!(lost.len(), 3);
    assert_eq!(c.fails("no.such", json!({})), "unsupported");
    assert_eq!(c.fails("chat.nothing", json!({})), "unsupported");
    assert_eq!(c.fails("chat.open", json!({})), "bad_request");
    assert_eq!(c.fails("chat.open", json!({ "session": 9999 })), "not_found");
    assert_eq!(c.fails("chat.send", json!({ "session": 1, "text": 5 })), "signed_out");
    c.raw("{\"id\":\"words\",\"method\":\"state\"}");
    while !c.log.iter().any(|v| v["id"] == "words") {
        assert!(c.take(std::time::Duration::from_secs(5)));
    }
    let id = c.ask("quit", json!({}));
    c.answer(id).unwrap();
}

#[test]
fn a_broken_settings_file_is_named() {
    let phone = Phone::new();
    phone.config("no_such_setting = 1");
    let mut c = phone.wake(&[]);
    let e = c.call("hello", json!({ "protocol": 1 })).unwrap_err();
    assert_eq!(e["type"], "bad_settings");
    assert!(e["message"].as_str().unwrap().contains("no_such_setting"));
    // Once it is fixed, the same process can go on.
    phone.config("");
    c.ok("hello", json!({ "protocol": 1 }));
}

#[test]
fn only_one_app_process_at_a_time() {
    let phone = Phone::new();
    let first = phone.hello();
    let mut second = phone.wake(&[]);
    assert_eq!(second.fails("hello", json!({ "protocol": 1 })), "busy");
    drop(first);
    second.ok("hello", json!({ "protocol": 1 }));
}
