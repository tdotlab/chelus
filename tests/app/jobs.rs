use std::time::Duration;

use serde_json::json;

use crate::harness::*;

fn add_job(phone: &Phone, args: &[&str]) -> String {
    let mut c = phone.command();
    let out = c.args(["cron", "add"]).args(args).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{text}{}", String::from_utf8_lossy(&out.stderr));
    text.lines().nth(1).unwrap().split_whitespace().next().unwrap().to_string()
}

fn make_due(phone: &Phone, seconds_ago: f64) {
    let at = chelus::store::now_secs() - seconds_ago;
    phone
        .db()
        .execute("UPDATE cron_jobs SET next_run_at = ?1, regular_next_run_at = ?1", [at])
        .unwrap();
}

#[test]
fn a_due_job_runs_when_the_alarm_goes_off() {
    let mock = Mock::new(|r, n| match n {
        0 => {
            assert!(r.last().contains("Check the disk"));
            shell("df -h /")
        }
        _ => say(&["Six gigabytes are free."]),
    });
    let phone = Phone::with(&mock, "");
    let id = add_job(&phone, &["--name", "Disk check", "every 6h", "Check the disk"]);
    let mut c = phone.hello();
    let next = c.event("job.next")["at"].as_f64().unwrap();
    assert_eq!(c.state["next_job_at"].as_f64().unwrap(), next);
    assert_eq!(c.state["counts"]["jobs"], 1);
    let job = c.ok("job.list", json!({}))["jobs"][0].clone();
    assert_eq!((job["id"].as_str(), job["name"].as_str(), job["state"].as_str()), (Some(id.as_str()), Some("Disk check"), Some("scheduled")));
    assert_eq!(job["last"], json!(null));
    make_due(&phone, 20.0);
    c.ok("job.check", json!({}));
    let start = c.event("job.start");
    assert_eq!((start["job"].as_str(), start["name"].as_str()), (Some(id.as_str()), Some("Disk check")));
    let done = c.event("job.done");
    assert_eq!((done["status"].as_str(), done["text"].as_str()), (Some("ok"), Some("Six gigabytes are free.")));
    assert_eq!((done["job"].as_str(), done["run"].as_i64()), (Some(id.as_str()), start["run"].as_i64()));
    assert!((20.0..40.0).contains(&done["late_seconds"].as_f64().unwrap()), "{done}");
    assert!(c.event("job.next")["at"].as_f64().unwrap() > next - 60.0, "a check always ends with job.next");
    // Nobody could be asked, so the command was refused, and nothing on the pipe says it ran.
    assert!(c.events("step.start").is_empty() && c.events("approval.asked").is_empty());
    let hist = c.ok("job.history", json!({ "job": id }))["runs"].clone();
    assert_eq!(hist[0]["text"], "Six gigabytes are free.");
    assert_eq!(c.ok("job.list", json!({}))["jobs"][0]["last"]["status"], "ok");
    // What the job said is context for the next message.
    let s = c.session();
    c.talk(s, "Thanks. How much was that?");
    assert!(mock.seen.lock().unwrap().last().unwrap().last().contains("Six gigabytes are free."));
}

#[test]
fn a_jobs_allowed_command_shows_in_the_terminal() {
    let mock = Mock::new(|r, _| {
        if r.last().contains("Say it") || r.last().contains("go") {
            shell("echo from the job")
        } else {
            say(&["Said."])
        }
    });
    let phone = Phone::with(&mock, "");
    let id = add_job(&phone, &["every 6h", "Say it"]);
    let mut c = phone.hello();
    let s = c.session();
    c.send(s, "go");
    let ask = c.event("approval.asked")["approval"]["id"].clone();
    c.ok("approval.answer", json!({ "id": ask, "choice": "always" }));
    c.event("turn.done");
    // The terminal is somewhere else now; the job still starts at home.
    std::fs::create_dir_all(phone.path("home/elsewhere")).unwrap();
    c.ok("shell.folder", json!({ "path": phone.path("home/elsewhere") }));
    assert_eq!(c.ok("job.run", json!({ "job": id })), json!({ "job": id, "queued": true }));
    let start = c.event_where("step.start", |e| e["by"] == "job");
    assert_eq!((start["job"].as_str(), start["command"].as_str()), (Some(id.as_str()), Some("echo from the job")));
    assert_eq!(start["folder"], phone.home().as_str());
    assert_eq!(c.event("step.output")["text"], "from the job\n");
    let done = c.event("job.done");
    assert_eq!(done["status"], "ok");
    let hist = c.ok("shell.history", json!({}))["commands"].clone();
    assert_eq!((hist[1]["by"].as_str(), hist[1]["job"].as_str()), (Some("job"), Some(id.as_str())));
    // Its conversation can be opened like any other.
    let sid = done["session"].as_i64().unwrap();
    assert_eq!(c.ok("chat.open", json!({ "session": sid }))["items"][1]["title"], "echo from the job");
    let list = c.ok("chat.list", json!({}))["sessions"].clone();
    assert!(list.as_array().unwrap().iter().any(|x| x["id"] == sid && x["origin"] == "cron"));
}

#[test]
fn jobs_can_be_paused_stopped_and_removed() {
    let mock = Mock::new(|_, _| Resp::Stream([vec![Bit::Wait(20_000)], end("stop")].concat()));
    let phone = Phone::with(&mock, "");
    let id = add_job(&phone, &["every 6h", "Take your time"]);
    let mut c = phone.hello();
    assert_eq!(c.ok("job.pause", json!({ "job": id }))["job"]["state"], "paused");
    assert_eq!(c.event_where("job.next", |e| e["at"].is_null())["at"], json!(null));
    assert_eq!(c.fails("job.pause", json!({ "job": id })), "bad_request");
    assert_eq!(c.ok("job.resume", json!({ "job": id }))["job"]["state"], "scheduled");
    c.ok("job.run", json!({ "job": id }));
    c.event("job.start");
    assert_eq!(c.fails("job.run", json!({ "job": id })), "busy");
    assert_eq!(c.ok("job.list", json!({}))["jobs"][0]["last"]["status"], "running");
    let began = std::time::Instant::now();
    assert_eq!(c.ok("job.stop", json!({ "job": id }))["stopping"], true);
    let done = c.event("job.done");
    assert!(began.elapsed() < Duration::from_secs(2));
    assert_eq!((done["status"].as_str(), done["error"]["type"].as_str()), (Some("failed"), Some("stopped")));
    c.ok("job.remove", json!({ "job": id }));
    assert_eq!(c.ok("job.list", json!({}))["jobs"], json!([]));
    assert_eq!(c.fails("job.run", json!({ "job": id })), "not_found");
}

#[test]
fn a_job_the_phone_died_in_and_one_without_a_connection_say_so() {
    let mock = Mock::new(|_, n| match n {
        0 => Resp::Stream([vec![Bit::Wait(20_000)], end("stop")].concat()),
        _ => Resp::Json(401, json!({ "error": { "message": "bad key" } })),
    });
    let phone = Phone::with(&mock, "");
    let id = add_job(&phone, &["every 6h", "Work"]);
    let mut c = phone.hello();
    c.ok("job.run", json!({ "job": id }));
    c.event("job.start");
    while mock.seen.lock().unwrap().is_empty() {
        c.listen(20);
    }
    c.kill();
    let mut c = phone.hello();
    let done = c.event("job.done");
    assert_eq!(done["status"], "unknown");
    c.ok("job.run", json!({ "job": id }));
    let done = c.event_where("job.done", |e| e["status"] == "failed");
    assert_eq!(done["error"]["type"], "key_rejected");
}

#[test]
fn a_background_command_reports_when_it_ends() {
    let mock = Mock::new(|r, _| {
        if r.last().contains("go") {
            call(&[("run_shell", json!({ "command": "echo slow thing", "background": true, "purpose": "x" }))])
        } else {
            say(&["Started."])
        }
    });
    let phone = Phone::with(&mock, "");
    let mut c = phone.hello();
    let s = c.session();
    c.send(s, "go");
    let id = c.event("approval.asked")["approval"]["id"].clone();
    c.ok("approval.answer", json!({ "id": id, "choice": "once" }));
    assert_eq!(c.event("step.end")["summary"], "Running in the background");
    // It may well end before the turn does.
    let done = c.event("background.done");
    assert!(done["text"].as_str().unwrap().contains("slow thing"), "{done}");
}
