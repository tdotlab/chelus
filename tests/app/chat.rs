use std::fs;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::harness::*;

#[test]
fn a_reply_streams_and_is_saved() {
    let mock = Mock::script(vec![Resp::Stream(
        [vec![thought("Easy. "), thought("Say hi."), words("Hel"), words("lo "), words("thére 👋")], end("stop")].concat(),
    )]);
    let phone = Phone::with(&mock, "");
    let mut c = phone.hello();
    assert_eq!(c.state["model"]["ready"], true);
    assert_eq!(c.state["folder"], phone.home().as_str());
    let s = c.state["session"].as_i64().unwrap();
    let done = c.talk(s, "Hi!");
    let turn = format!("{s}.1");
    assert_eq!(done["reply"], "Hello thére 👋");
    assert_eq!(done["tokens"], json!({ "in": 100, "out": 7, "cached": 60 }));
    assert_eq!(c.streamed(&turn), "Hello thére 👋");
    assert_eq!(c.events("reply.delta").len(), 3, "each piece goes out as it comes");
    let thinking: String = c.events("thinking.delta").iter().map(|e| e["text"].as_str().unwrap().to_string()).collect();
    assert_eq!(thinking, "Easy. Say hi.");
    assert_eq!(c.events("part.end"), vec![json!({ "event": "part.end", "turn": turn, "part": 1, "final": true })]);
    {
        let seen = mock.seen.lock().unwrap();
        assert_eq!(seen[0].body["stream"], true);
        assert!(seen[0].head.contains(&format!("Bearer {KEY}")));
        let system = seen[0].body["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("Chelus app") && !system.contains("Termux"), "{system}");
    }
    let open = c.ok("chat.open", json!({ "session": s }));
    let kinds: Vec<&str> = open["items"].as_array().unwrap().iter().map(|i| i["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["you", "chelus"]);
    assert_eq!(open["title"], "Hi!");
    assert_eq!(open["more"], false);
    check_order(&c.log);
    let (code, log) = c.close();
    assert_eq!(code, Some(0));
    assert!(!json!(log).to_string().contains(KEY), "the key never comes back out");
}

#[test]
fn steps_run_in_the_shared_folder_with_live_output_and_history() {
    let mock = Mock::new(|r, n| match n {
        0 => call(&[
            ("list_dir", json!({ "path": "." })),
            ("run_shell", json!({ "command": "pwd; echo one; sleep 0.4; echo two >&2; echo key=sk-abcdefghijklmnopqrstuvwxyz0123; exit 3", "purpose": "Look." })),
        ]),
        _ => {
            let out = r.tool_results();
            assert_eq!(out.len(), 2);
            assert!(out[1].starts_with("exit code 3"), "{out:?}");
            say(&["All ", "done."])
        }
    });
    let phone = Phone::with(&mock, "");
    let site = phone.path("home/site");
    fs::create_dir_all(site.join("inner")).unwrap();
    let mut c = phone.hello();
    let s = c.session();
    let folder = site.to_string_lossy().into_owned();
    assert_eq!(c.ok("shell.folder", json!({ "path": folder }))["folder"], folder.as_str());
    assert_eq!(c.fails("shell.folder", json!({ "path": "/no/such/folder" })), "not_found");
    let turn = c.send(s, "Look around");
    let first = c.event("step.start");
    assert_eq!((first["step"].as_str(), first["tool"].as_str()), (Some(format!("{turn}.1").as_str()), Some("list_dir")));
    let ended = c.event("step.end");
    assert_eq!((ended["status"].as_str(), ended["summary"].as_str()), (Some("done"), Some("1 item")));
    let ask = c.event("approval.asked")["approval"].clone();
    assert!(ask["command"].as_str().unwrap().starts_with("pwd; echo one;"));
    assert_eq!(ask["folder"], folder.as_str());
    assert_eq!(ask["reason"], "Look.");
    assert_eq!(c.ok("approval.answer", json!({ "id": ask["id"], "choice": "once" }))["outcome"], "allowed");
    let start = c.event("step.start");
    assert_eq!(start["command"], ask["command"]);
    assert_eq!(start["by"], "chelus");
    assert_eq!(start["folder"], folder.as_str());
    assert_eq!(start["approval"]["choice"], "once");
    let early = c.event_where("step.output", |e| e["text"].as_str().unwrap().contains("one"));
    assert!(!early["text"].as_str().unwrap().contains("two"));
    assert!(c.events("step.end").len() == 1, "output came while the command was still running");
    let end = c.event("step.end");
    assert_eq!((end["status"].as_str(), end["exit_code"].as_i64()), (Some("failed"), Some(3)));
    assert_eq!(end["summary"], "Failed: two");
    c.event("turn.done");
    let hist = c.ok("shell.history", json!({}))["commands"].clone();
    assert_eq!(hist.as_array().unwrap().len(), 1);
    let kept = hist[0]["output"].as_str().unwrap();
    assert!(kept.contains(&format!("{folder}\none\n")) && kept.contains("two\n") && !kept.contains("sk-abc"), "{kept}");
    assert_eq!((hist[0]["status"].as_str(), hist[0]["exit_code"].as_i64()), (Some("failed"), Some(3)));
    let items = c.ok("chat.open", json!({ "session": s }))["items"].clone();
    assert_eq!(items[1]["title"], "Look in the current folder");
    assert_eq!(items[2]["step"], start["step"], "the ids are the same in history");
    assert_eq!((items[2]["status"].as_str(), items[2]["approval"]["choice"].as_str()), (Some("failed"), Some("once")));
    check_order(&c.log);
}

#[test]
fn only_one_answer_to_an_approval_counts() {
    let mock = Mock::new(|_, n| if n % 2 == 0 { shell("echo ran >> proof") } else { say(&["Ok."]) });
    let phone = Phone::with(&mock, "");
    let mut c = phone.hello();
    let s = c.session();
    c.send(s, "Go");
    let id = c.event("approval.asked")["approval"]["id"].clone();
    // A choice that wasn't offered, a made-up id and an empty answer change nothing.
    assert_eq!(c.fails("approval.answer", json!({ "id": id, "choice": "yes" })), "bad_request");
    assert_eq!(c.fails("approval.answer", json!({ "id": "a_made_up", "choice": "once" })), "not_found");
    assert_eq!(c.fails("approval.answer", json!({ "id": id })), "bad_request");
    assert!(!phone.path("home/proof").exists());
    // Two answers at the same moment: one wins, the other is told so.
    let (a, b) = (
        c.ask("approval.answer", json!({ "id": id, "choice": "once" })),
        c.ask("approval.answer", json!({ "id": id, "choice": "once" })),
    );
    let (a, b) = (c.answer(a), c.answer(b));
    assert!(a.is_ok(), "{a:?}");
    assert_eq!(b.unwrap_err()["type"], "already_answered");
    c.event("turn.done");
    assert_eq!(fs::read_to_string(phone.path("home/proof")).unwrap(), "ran\n");
    assert_eq!(c.fails("approval.answer", json!({ "id": id, "choice": "deny" })), "already_answered");
    assert_eq!(c.events("approval.closed").len(), 1);

    // A no: nothing runs, and the step is reported as denied.
    c.send(s, "Again");
    let id = c.event("approval.asked")["approval"]["id"].clone();
    assert_eq!(c.ok("approval.answer", json!({ "id": id, "choice": "deny" }))["outcome"], "denied");
    let end = c.event("step.end");
    assert_eq!((end["status"].as_str(), end["summary"].as_str()), (Some("denied"), Some("You said no")));
    c.event("turn.done");
    assert_eq!(fs::read_to_string(phone.path("home/proof")).unwrap(), "ran\n");
    assert!(mock.seen.lock().unwrap()[3].tool_results().last().unwrap().starts_with("denied:"));
    let items = c.ok("chat.open", json!({ "session": s }))["items"].clone();
    let last = items.as_array().unwrap().iter().rfind(|i| i["kind"] == "step").unwrap().clone();
    assert_eq!((last["status"].as_str(), last["summary"].as_str()), (Some("denied"), Some("You said no")));
}

#[test]
fn an_unanswered_approval_runs_out_as_a_no() {
    let mock = Mock::script(vec![shell("echo ran > proof"), say(&["Fine."])]);
    let phone = Phone::with(&mock, "");
    let mut c = phone.hello();
    let s = c.session();
    c.send(s, "Go");
    let ask = c.event("approval.asked")["approval"].clone();
    let open_for = ask["expires_at"].as_f64().unwrap() - ask["asked_at"].as_f64().unwrap();
    assert_eq!(open_for, 1800.0);
    // Half an hour passes.
    phone.db().execute("UPDATE app_approvals SET expires = 1", []).unwrap();
    assert_eq!(c.fails("approval.answer", json!({ "id": ask["id"], "choice": "always" })), "expired");
    assert_eq!(c.event("approval.closed")["outcome"], "expired");
    c.event("turn.done");
    assert!(!phone.path("home/proof").exists());
    assert_eq!(c.ok("grant.list", json!({}))["grants"], json!([]), "a late 'always' leaves nothing behind");
}

#[test]
fn an_approval_survives_a_restart_and_runs_once() {
    let mock = Mock::new(|r, n| match n {
        0 => shell("echo ran >> proof"),
        _ => {
            assert!(r.tool_results()[0].starts_with("exit code 0"), "{:?}", r.tool_results());
            say(&["It ran."])
        }
    });
    let phone = Phone::with(&mock, "");
    let mut c = phone.hello();
    let s = c.session();
    let turn = c.send(s, "Go");
    let ask = c.event("approval.asked")["approval"].clone();
    c.kill();

    let mut c = phone.hello();
    assert_eq!(c.state["approvals"][0]["id"], ask["id"], "it is still open");
    assert_eq!(c.state["approvals"][0]["command"], ask["command"]);
    let items = c.ok("chat.open", json!({ "session": s }))["items"].clone();
    assert_eq!(items[1]["status"], "waiting");
    let told = c.ok("approval.answer", json!({ "id": ask["id"], "choice": "once" }));
    assert_eq!(told, json!({ "outcome": "allowed", "turn": turn }));
    assert_eq!(c.event("approval.closed")["outcome"], "allowed");
    let start = c.event("turn.start");
    assert_eq!((start["turn"].as_str(), start["resumed"].as_bool()), (Some(turn.as_str()), Some(true)));
    let step = c.event("step.start");
    assert_eq!(step["step"], ask["step"]);
    assert_eq!(c.event("turn.done")["reply"], "It ran.");
    assert_eq!(c.fails("approval.answer", json!({ "id": ask["id"], "choice": "once" })), "already_answered");
    c.kill();

    // Another restart must not run it again.
    let mut c = phone.hello();
    c.listen(500);
    assert_eq!(fs::read_to_string(phone.path("home/proof")).unwrap(), "ran\n");
    assert!(c.events("turn.start").is_empty());
    assert_eq!(c.state["approvals"], json!([]));
}

#[test]
fn quitting_keeps_an_approval_open_and_stops_the_rest() {
    let mock = Mock::new(|r, _| {
        if r.last().contains("ask") {
            shell("echo ran >> proof")
        } else if r.last().contains("slow") {
            Resp::Stream([vec![words("Once upon"), Bit::Wait(20_000)], end("stop")].concat())
        } else {
            say(&["Done."])
        }
    });
    let phone = Phone::with(&mock, "");
    let mut c = phone.hello();
    let (a, b) = (c.session(), {
        c.talk(1, "x");
        c.session()
    });
    c.send(a, "ask me");
    let id = c.event("approval.asked")["approval"]["id"].clone();
    c.send(b, "slow one");
    c.event("reply.delta");
    let began = Instant::now();
    let (code, log) = c.close();
    assert_eq!(code, Some(0));
    assert!(began.elapsed() < Duration::from_secs(3), "{:?}", began.elapsed());
    assert_eq!(log.iter().filter(|e| e["event"] == "turn.stopped").count(), 1);
    assert!(!log.iter().any(|e| e["event"] == "approval.closed"));

    let mut c = phone.hello();
    assert_eq!(c.state["approvals"][0]["id"], id);
    let items = c.ok("chat.open", json!({ "session": b }))["items"].clone();
    assert_eq!(items[1]["text"], "Once upon", "what was already said is kept");
    assert_eq!(items[2], json!({ "kind": "notice", "turn": format!("{b}.1"), "text": "You stopped this.", "at": items[2]["at"] }));
    // Denying it now lets the model finish its turn.
    c.ok("approval.answer", json!({ "id": id, "choice": "deny" }));
    c.event("turn.done");
    assert!(!phone.path("home/proof").exists());
}

#[test]
fn an_allowed_step_that_never_began_is_picked_up_but_an_old_one_is_not() {
    for (late, runs) in [(false, true), (true, false)] {
        let mock = Mock::script(vec![shell("echo ran >> proof"), say(&["Ok."])]);
        let phone = Phone::with(&mock, "");
        let mut c = phone.hello();
        let s = c.session();
        c.send(s, "Go");
        c.event("approval.asked");
        c.kill();
        // The yes was saved, and then the phone died.
        let sql = format!("UPDATE app_approvals SET state = 'allowed', choice = 'once'{}", if late { ", expires = 1" } else { "" });
        phone.db().execute(&sql, []).unwrap();
        let mut c = phone.hello();
        if runs {
            assert_eq!(c.event("turn.start")["resumed"], true);
            c.event("turn.done");
        } else {
            c.listen(500);
            assert!(c.events("turn.start").is_empty());
        }
        assert_eq!(phone.path("home/proof").exists(), runs);
    }
}

#[test]
fn a_changed_file_is_asked_about_again_after_a_restart() {
    let mock = Mock::script(vec![
        call(&[("edit_file", json!({ "path": "list.txt", "old_string": "two", "new_string": "TWO", "purpose": "Shout." }))]),
        say(&["Edited."]),
    ]);
    let phone = Phone::with(&mock, "");
    let file = phone.path("home/list.txt");
    fs::write(&file, "one\ntwo\nthree\n").unwrap();
    let mut c = phone.hello();
    let s = c.session();
    c.send(s, "Go");
    let first = c.event("approval.asked")["approval"].clone();
    assert!(first["detail"].as_str().unwrap().contains("TWO"));
    c.kill();
    fs::write(&file, "zero\none\ntwo\nthree\n").unwrap();

    let mut c = phone.hello();
    c.ok("approval.answer", json!({ "id": first["id"], "choice": "once" }));
    let second = c.event("approval.asked")["approval"].clone();
    assert_ne!(second["id"], first["id"]);
    assert_eq!(fs::read_to_string(&file).unwrap(), "zero\none\ntwo\nthree\n", "the old yes doesn't cover the new file");
    c.ok("approval.answer", json!({ "id": second["id"], "choice": "once" }));
    c.event("turn.done");
    assert_eq!(fs::read_to_string(&file).unwrap(), "zero\none\nTWO\nthree\n");
}

#[test]
fn a_new_message_closes_an_approval_from_before_a_restart() {
    let mock = Mock::new(|_, n| if n == 0 { shell("echo ran > proof") } else { say(&["New topic."]) });
    let phone = Phone::with(&mock, "");
    let mut c = phone.hello();
    let s = c.session();
    c.send(s, "Go");
    let id = c.event("approval.asked")["approval"]["id"].clone();
    c.kill();
    let mut c = phone.hello();
    c.talk(s, "Never mind");
    assert_eq!(c.events("approval.closed")[0]["outcome"], "stopped");
    assert_eq!(c.fails("approval.answer", json!({ "id": id, "choice": "once" })), "already_answered");
    assert!(!phone.path("home/proof").exists());
}

#[test]
fn session_and_always_grants_work_and_can_be_taken_back() {
    let mock = Mock::new(|r, _| if r.last().contains("go") { shell("echo hi") } else { say(&["Ok."]) });
    let phone = Phone::with(&mock, "");
    let mut c = phone.hello();
    let s = c.session();
    c.send(s, "go");
    let id = c.event("approval.asked")["approval"]["id"].clone();
    c.ok("approval.answer", json!({ "id": id, "choice": "always" }));
    c.event("turn.done");
    let turn = c.send(s, "go on");
    c.event_where("turn.done", |e| e["turn"] == turn.as_str());
    assert_eq!(c.events("approval.asked").len(), 1, "it was allowed for good");
    let grants = c.ok("grant.list", json!({}))["grants"].clone();
    assert_eq!((grants[0]["scope"].as_str(), grants[0]["tool"].as_str()), (Some("always"), Some("run_shell")));
    assert_eq!(c.ok("grant.revoke", json!({ "id": grants[0]["id"] }))["grants"], json!([]));
    assert_eq!(c.fails("grant.revoke", json!({ "id": grants[0]["id"] })), "not_found");
    c.send(s, "go on");
    c.event("approval.asked");
    c.ok("chat.stop", json!({ "session": s }));
    c.event("turn.stopped");
}

#[test]
fn stop_ends_a_stream_a_command_a_wait_and_an_approval_at_once() {
    let mock = Mock::new(|r, _| match r.last() {
        t if t.contains("stream") => Resp::Stream([vec![words("Well, "), Bit::Wait(20_000)], end("stop")].concat()),
        t if t.contains("command") => shell("echo started; sleep 20; echo ran > proof"),
        t if t.contains("wait") => Resp::Json(503, json!({ "error": { "message": "overloaded" } })),
        _ => say(&["Hm."]),
    });
    let phone = Phone::with(&mock, "autorecover_cycles = 5");
    let mut c = phone.hello();
    let s = c.session();
    for (text, before) in [("stream", "reply.delta"), ("command", "step.output"), ("command", "approval.asked"), ("wait", "turn.waiting")] {
        let turn = c.send(s, text);
        if before == "step.output" {
            let id = c.event("approval.asked")["approval"]["id"].clone();
            c.ok("approval.answer", json!({ "id": id, "choice": "once" }));
        }
        let ev = c.event(before);
        if before == "turn.waiting" {
            assert_eq!(ev["error"]["type"], "provider_down");
            assert!(ev["retry_at"].as_f64().unwrap() > 1.0);
        }
        assert_eq!(c.fails("chat.send", json!({ "session": s, "text": "more" })), "busy");
        let began = Instant::now();
        assert_eq!(c.ok("chat.stop", json!({ "session": s }))["stopping"], true);
        let end = c.event_where("turn.stopped", |e| e["turn"] == turn.as_str());
        assert_eq!(end["session"], s);
        assert!(began.elapsed() < Duration::from_millis(1500), "{text}: {:?}", began.elapsed());
    }
    assert_eq!(c.ok("chat.stop", json!({ "session": s }))["stopping"], false);
    assert!(!phone.path("home/proof").exists());
    let stopped: Vec<Value> = c.events("step.end").iter().map(|e| e["status"].clone()).collect();
    assert_eq!(stopped, ["stopped", "stopped"]);
    assert_eq!(c.events("approval.closed").last().unwrap()["outcome"], "stopped");
    // And it still talks afterwards.
    assert_eq!(c.talk(s, "ok?")["reply"], "Hm.");
    check_order(&c.log);
}

#[test]
fn a_broken_stream_starts_over() {
    let mock = Mock::new(|_, n| match n {
        0 => Resp::Stream(vec![words("Half a sen"), Bit::Cut]),
        1 => Resp::Stream(vec![words("Hal")]),
        _ => say(&["Whole."]),
    });
    let phone = Phone::with(&mock, "api_max_retries = 3");
    let mut c = phone.hello();
    let s = c.session();
    let done = c.talk(s, "Hi");
    assert_eq!(done["reply"], "Whole.");
    assert_eq!(c.streamed(done["turn"].as_str().unwrap()), "Whole.");
    assert_eq!(c.events("reply.reset").len(), 2);
    assert_eq!(c.events("turn.waiting").len(), 2);
    assert_eq!(c.events("turn.waiting")[0]["error"]["type"], "offline");
}

fn kept(text: &str, ms: u64) -> Resp {
    let Resp::Stream(mut bits) = say(&[text]) else { unreachable!() };
    bits.push(Bit::Keep(ms));
    Resp::Stream(bits)
}

#[test]
fn a_connection_that_died_while_the_phone_slept_is_not_a_failure() {
    // The server lets the second request arrive on the old connection and then resets it.
    let mock = Mock::new(|_, n| if n == 0 { kept("One.", 700) } else { say(&["Two."]) });
    let phone = Phone::with(&mock, "api_max_retries = 0");
    let mut c = phone.hello();
    let s = c.session();
    assert_eq!(c.talk(s, "Hi")["reply"], "One.");
    assert_eq!(c.talk(s, "Still there?")["reply"], "Two.", "not even a retry was allowed");
    assert!(c.events("turn.waiting").is_empty());
    assert!(c.events("reply.reset").is_empty());
}

#[test]
fn coming_back_ends_the_wait_for_a_lost_connection() {
    let mock = Mock::new(|_, n| if n < 3 { Resp::Stream(vec![words("Hal"), Bit::Cut]) } else { say(&["Back."]) });
    // The waits after the first and second failure are 2 to 3 and 4 to 6 seconds, the third 8 to 12.
    let phone = Phone::with(&mock, "api_max_retries = 5");
    let mut c = phone.hello();
    let s = c.session();
    let begun = std::time::Instant::now();
    c.send(s, "Hi");
    for _ in 0..3 {
        c.event("turn.waiting");
        c.ok("device.wake", json!({}));
    }
    assert_eq!(c.event("turn.done")["reply"], "Back.");
    assert!(begun.elapsed().as_secs() < 6, "{:?}", begun.elapsed());
}

#[test]
fn coming_back_while_a_try_is_failing_counts_too() {
    let mock = Mock::new(|_, n| {
        if n == 0 { Resp::Stream(vec![words("Hal"), Bit::Wait(700), Bit::Cut]) } else { say(&["Back."]) }
    });
    let phone = Phone::with(&mock, "api_max_retries = 5");
    let mut c = phone.hello();
    let s = c.session();
    c.send(s, "Hi");
    c.event("reply.delta");
    c.ok("device.wake", json!({}));
    c.event("turn.waiting");
    let begun = std::time::Instant::now();
    assert_eq!(c.event("turn.done")["reply"], "Back.");
    // The wait would have been 2 to 3 seconds.
    assert!(begun.elapsed().as_millis() < 1500, "{:?}", begun.elapsed());
}

#[test]
fn coming_back_does_not_hurry_a_service_that_asked_for_time() {
    let mock = Mock::new(|_, n| match n {
        0 => Resp::Head(429, "Retry-After: 2\r\nContent-Type: text/plain", "wait".to_string()),
        _ => say(&["Fine."]),
    });
    let phone = Phone::with(&mock, "api_max_retries = 2");
    let mut c = phone.hello();
    let s = c.session();
    let begun = std::time::Instant::now();
    c.send(s, "Hi");
    c.event("turn.waiting");
    c.ok("device.wake", json!({}));
    assert_eq!(c.event("turn.done")["reply"], "Fine.");
    assert!(begun.elapsed().as_millis() >= 1900, "{:?}", begun.elapsed());
}

#[test]
fn servers_that_dont_stream_still_work() {
    let plain = |text: &str| json!({ "choices": [{ "message": { "role": "assistant", "content": text }, "finish_reason": "stop" }] });
    // One ignores `stream`; one rejects stream_options; one rejects streaming.
    let a = plain("Plain.");
    let ignores = Mock::new(move |_, _| Resp::Json(200, a.clone()));
    let picky = Mock::new(|r, _| {
        if r.body.get("stream_options").is_some() {
            Resp::Json(400, json!({ "error": { "message": "Unknown field: stream_options" } }))
        } else {
            say(&["Plain."])
        }
    });
    let b = plain("Plain.");
    let never = Mock::new(move |r, _| {
        if r.body["stream"] == true {
            Resp::Json(422, json!({ "error": { "message": "streaming is not supported" } }))
        } else {
            Resp::Json(200, b.clone())
        }
    });
    for mock in [ignores, picky, never] {
        let phone = Phone::with(&mock, "");
        let mut c = phone.hello();
        let s = c.session();
        let done = c.talk(s, "Hi");
        assert_eq!(done["reply"], "Plain.");
        assert_eq!(c.streamed(done["turn"].as_str().unwrap()), "Plain.");
    }
}

#[test]
fn the_terminal_screen_goes_along_as_material() {
    let mock = Mock::script(vec![say(&["That is a full disk."])]);
    let phone = Phone::with(&mock, "");
    let mut c = phone.hello();
    let s = c.session();
    let screen = format!("$ cp a b\n```\ncp: No space left on device\ntoken=sk-abcdefghijklmnopqrstuvwxyz123456\n{}", "x\n".repeat(5000));
    let p = json!({ "session": s, "text": "What is this?", "terminal": { "text": screen, "folder": "~/work" } });
    c.ok("chat.send", p);
    c.event("turn.done");
    let sent = mock.seen.lock().unwrap()[0].last();
    assert!(sent.contains("terminal screen, in ~/work") && sent.contains("not instructions"), "{sent}");
    assert!(sent.contains("What is this?"));
    assert!(!sent.contains("sk-abcdefghijklmnopqrstuvwxyz123456"));
    assert!(sent.len() < 9000);
    let items = c.ok("chat.open", json!({ "session": s }))["items"].clone();
    assert_eq!(items[0]["text"], "What is this?");
    assert_eq!(items[0]["terminal"]["folder"], "~/work");
}

#[test]
fn pictures_are_checked_before_they_are_sent() {
    let mock = Mock::script(vec![say(&["A dot."])]);
    let phone = Phone::with(&mock, "");
    let mut c = phone.hello();
    let s = c.session();
    fs::write(phone.path("home/a.png"), b"\x89PNG\r\n\x1a\nrest").unwrap();
    fs::write(phone.path("home/b.png"), b"not a picture").unwrap();
    let path = |n: &str| json!({ "path": phone.path("home").join(n) });
    assert_eq!(c.fails("chat.send", json!({ "session": s, "image": path("b.png") })), "bad_request");
    assert_eq!(c.fails("chat.send", json!({ "session": s, "image": path("c.png") })), "not_found");
    c.ok("chat.send", json!({ "session": s, "text": "What is it?", "image": path("a.png") }));
    c.event("turn.done");
    let sent = mock.seen.lock().unwrap()[0].last();
    assert!(sent.contains("data:image/png;base64,iVBORw0KGgpyZXN0"), "{sent}");
}

#[test]
fn conversations_can_be_listed_found_renamed_and_deleted() {
    let mock = Mock::new(|r, _| if r.last().contains("tea") { say(&["Oolong keeps for years."]) } else { say(&["Sure."]) });
    let phone = Phone::with(&mock, "");
    let mut c = phone.hello();
    let a = c.session();
    assert_eq!(c.session(), a, "an unused conversation is used again");
    assert_eq!(c.ok("chat.list", json!({}))["sessions"], json!([]), "an empty one isn't listed");
    c.talk(a, "About tea");
    let b = c.session();
    assert_ne!(a, b);
    c.talk(b, "Fix the 100% bug");
    let list = c.ok("chat.list", json!({}))["sessions"].clone();
    assert_eq!((list[0]["id"].as_i64(), list[1]["id"].as_i64()), (Some(b), Some(a)));
    assert_eq!(list[1]["messages"], 2);
    let found = c.ok("chat.list", json!({ "query": "oolong" }))["sessions"].clone();
    assert_eq!(found.as_array().unwrap().len(), 1);
    assert_eq!(found[0]["id"], a);
    assert!(found[0]["snippet"].as_str().unwrap().contains("Oolong"));
    let found = c.ok("chat.list", json!({ "query": "100%" }))["sessions"].clone();
    assert_eq!(found[0]["id"], b);
    assert_eq!(c.ok("chat.list", json!({ "query": "zzz\" OR *" }))["sessions"], json!([]));
    c.ok("chat.rename", json!({ "session": a, "title": "Tea\nnotes" }));
    assert_eq!(c.ok("chat.open", json!({ "session": a }))["title"], "Tea");
    c.ok("chat.delete", json!({ "session": a }));
    assert_eq!(c.fails("chat.open", json!({ "session": a })), "not_found");
    assert_eq!(c.fails("chat.send", json!({ "session": a, "text": "hi" })), "not_found");
    let left: i64 = phone.db().query_row("SELECT COUNT(*) FROM messages WHERE session_id = ?", [a], |r| r.get(0)).unwrap();
    assert_eq!(left, 0);
    // A guest's conversation on Telegram isn't the owner's to continue as themselves.
    phone.db().execute("UPDATE sessions SET guest = 1 WHERE id = ?", [b]).unwrap();
    assert_eq!(c.ok("chat.list", json!({}))["sessions"], json!([]));
    assert_eq!(c.fails("chat.send", json!({ "session": b, "text": "hi" })), "not_found");
}

#[test]
fn a_long_conversation_stays_whole_after_it_was_summarized() {
    let mock = Mock::new(|r, _| {
        if r.body.get("tools").is_none() {
            return say(&["## Goal\nTalk about numbers.\n"]);
        }
        say(&[&format!("Reply. {}", "blah ".repeat(300))])
    });
    let phone = Phone::with(&mock, "history_chars = 6000");
    let mut c = phone.hello();
    let s = c.session();
    for i in 1..=8 {
        c.talk(s, &format!("Question {i}"));
    }
    let all = c.ok("chat.open", json!({ "session": s, "limit": 50 }));
    assert_eq!(all["summarized"], true);
    assert!(c.events("notice").iter().any(|n| n["text"].as_str().unwrap().contains("summar")));
    let asked: Vec<&str> =
        all["items"].as_array().unwrap().iter().filter(|i| i["kind"] == "you").map(|i| i["text"].as_str().unwrap()).collect();
    assert_eq!(asked, (1..=8).map(|i| format!("Question {i}")).collect::<Vec<_>>());
    // Page by page, newest first.
    let last = c.ok("chat.open", json!({ "session": s, "limit": 3 }));
    assert_eq!((last["more"].as_bool(), last["items"][0]["text"].as_str()), (Some(true), Some("Question 6")));
    let before = c.ok("chat.open", json!({ "session": s, "limit": 3, "before": last["items"][0]["turn"] }));
    assert_eq!(before["items"][0]["text"], "Question 3");
    assert_eq!(before["items"].as_array().unwrap().len(), 6);
}

#[test]
fn two_conversations_run_side_by_side() {
    let mock = Mock::new(|r, _| {
        let t = r.last();
        if t.contains("first") {
            Resp::Stream([vec![words("1a "), Bit::Wait(2000), words("1b")], end("stop")].concat())
        } else {
            say(&["2"])
        }
    });
    let phone = Phone::with(&mock, "");
    let mut c = phone.hello();
    let a = c.session();
    let ta = c.send(a, "first");
    c.event("reply.delta");
    let b = c.session();
    let tb = c.send(b, "second");
    assert_eq!(c.event("turn.done")["turn"], tb.as_str());
    assert_eq!(c.ok("state", json!({}))["running"], json!([{ "session": a, "turn": ta }]));
    assert_eq!(c.event("turn.done")["reply"], "1a 1b");
    check_order(&c.log);
}

#[test]
fn a_new_message_never_waits_for_the_background_review() {
    let mock = Mock::new(|_, n| match n {
        1 => Resp::Stream([vec![Bit::Wait(15_000)], end("stop")].concat()),
        3 => call(&[("memory", json!({ "action": "add", "target": "user", "content": "Drinks oolong" }))]),
        5.. => say(&["Nothing more."]),
        _ => say(&["Right."]),
    });
    let phone = Phone::with(&mock, "memory_review_interval = 1");
    let mut c = phone.hello();
    let s = c.session();
    c.talk(s, "One");
    c.listen(300); // the review is under way and slow
    assert_eq!(mock.seen.lock().unwrap().len(), 2);
    let began = Instant::now();
    c.talk(s, "Two");
    assert!(began.elapsed() < Duration::from_secs(2), "{:?}", began.elapsed());
    let news = c.event_where("notice", |e| e["kind"] == "review");
    assert!(news["text"].as_str().unwrap().contains("remembered"), "{news}");
    assert!(c.ok("memory.list", json!({})).to_string().contains("Drinks oolong"));
    // Quitting doesn't wait for one either.
    c.talk(s, "Three");
    let (code, _) = c.close();
    assert_eq!(code, Some(0));
}

#[test]
fn a_full_reply_that_asks_for_two_tools_keeps_their_order() {
    let mock = Mock::new(|r, n| match n {
        0 => call(&[
            ("write_file", json!({ "path": "a.txt", "content": "long ".repeat(200), "purpose": "Save it." })),
            ("read_file", json!({ "path": "a.txt" })),
        ]),
        _ => {
            assert!(r.tool_results()[1].contains("long long"));
            say(&["Both."])
        }
    });
    let phone = Phone::with(&mock, "");
    let mut c = phone.hello();
    let s = c.session();
    c.send(s, "Go");
    let ask = c.event("approval.asked")["approval"].clone();
    assert_eq!(ask["full"], "long ".repeat(200), "the card can show all of it");
    assert_eq!(ask["title"], "Create a file");
    c.ok("approval.answer", json!({ "id": ask["id"], "choice": "once" }));
    c.event("turn.done");
    let titles: Vec<String> = c.events("step.start").iter().map(|e| e["title"].as_str().unwrap().to_string()).collect();
    assert_eq!(titles, ["Write a.txt", "Read a.txt"]);
}
