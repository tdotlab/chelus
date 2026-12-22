use std::fs;

use serde_json::{json, Value};

use crate::harness::*;

#[test]
fn memory_can_be_read_added_to_edited_and_cut() {
    let phone = Phone::new();
    let mut c = phone.hello();
    let empty = c.ok("memory.list", json!({}));
    assert_eq!((empty["memory"]["limit"].as_i64(), empty["memory"]["entries"].clone()), (Some(2200), json!([])));
    c.ok("memory.add", json!({ "target": "user", "text": "Likes short answers" }));
    let l = c.ok("memory.add", json!({ "target": "user", "text": "Works nights" }));
    let e = l["user"]["entries"].clone();
    assert_eq!((e[0]["text"].as_str(), e[1]["text"].as_str()), (Some("Likes short answers"), Some("Works nights")));
    let l = c.ok("memory.edit", json!({ "target": "user", "id": e[1]["id"], "text": "Works days now" }));
    assert_eq!(l["user"]["entries"][1]["text"], "Works days now");
    assert_eq!(c.fails("memory.edit", json!({ "target": "user", "id": e[1]["id"], "text": "Too late" })), "changed");
    let l = c.ok("memory.delete", json!({ "target": "user", "id": e[0]["id"] }));
    assert_eq!(l["user"]["entries"].as_array().unwrap().len(), 1);
    assert_eq!(c.fails("memory.delete", json!({ "target": "user", "id": e[0]["id"] })), "changed");
    assert_eq!(c.fails("memory.add", json!({ "target": "user", "text": "x".repeat(5000) })), "bad_request");
    assert_eq!(c.fails("memory.add", json!({ "target": "elsewhere", "text": "x" })), "bad_request");
    let file = fs::read_dir(phone.path("data/memories")).unwrap().flatten().find(|f| f.file_name() == "USER.md").unwrap();
    assert_eq!(fs::read_to_string(file.path()).unwrap().trim(), "Works days now");
}

#[test]
fn notes_can_be_written_found_saved_safely_and_binned() {
    let phone = Phone::new();
    let mut c = phone.hello();
    let saved = c.ok("note.save", json!({ "name": "Projects/Tea", "text": "# Tea\nOolong keeps for years.\n" }));
    assert_eq!(saved["name"], "Projects/Tea");
    c.ok("note.save", json!({ "name": "Bread", "text": "Flour, water, salt." }));
    assert!(c.call("note.save", json!({ "name": "Bread", "text": "again" })).is_err(), "without a rev it is a new note");
    let l = c.ok("note.list", json!({}));
    assert_eq!((l["total"].as_i64(), l["notes"].as_array().unwrap().len()), (Some(2), 2));
    let l = c.ok("note.list", json!({ "query": "oolong" }));
    assert_eq!(l["notes"].as_array().unwrap().len(), 1);
    assert!(l["notes"][0]["snippet"].as_str().unwrap().contains("Oolong"));
    let n = c.ok("note.read", json!({ "name": "Projects/Tea" }));
    assert_eq!(n["text"], "# Tea\nOolong keeps for years.\n");
    let newer = c.ok("note.save", json!({ "name": "Projects/Tea", "text": "# Tea\nPu-erh too.\n", "rev": n["rev"] }));
    assert_ne!(newer["rev"], n["rev"]);
    // Something else wrote to it meanwhile; the owner's stale copy must not win silently.
    assert_eq!(c.fails("note.save", json!({ "name": "Projects/Tea", "text": "old", "rev": n["rev"] })), "changed");
    assert_eq!(c.ok("note.read", json!({ "name": "Projects/Tea" }))["text"], "# Tea\nPu-erh too.\n");
    for bad in ["../../cfg/config", "/etc/passwd/../x", "a\u{0}b"] {
        assert!(c.call("note.save", json!({ "name": bad, "text": "x" })).is_err());
    }
    assert!(!phone.path("cfg/config.md").exists());
    c.ok("note.delete", json!({ "name": "Bread" }));
    assert!(phone.path("data/notes/.trash/Bread.md").exists());
    assert_eq!(c.fails("note.read", json!({ "name": "Bread" })), "not_found");
    assert_eq!(c.ok("state", json!({}))["counts"]["notes"], 1);
}

#[test]
fn skills_can_be_read_edited_deleted_and_brought_back() {
    let phone = Phone::new();
    let mut c = phone.hello();
    let text = "---\nname: tea-brewing\ndescription: Brew loose tea well.\n---\n# Tea\n\nHeat water to 90 degrees.\n\n## When to Use\n\nTea.\n\n## Procedure\n\n1. Pour.\n";
    c.ok("skill.save", json!({ "name": "tea-brewing", "text": text }));
    let l = c.ok("skill.list", json!({}))["skills"].clone();
    let tea = l.as_array().unwrap().iter().find(|s| s["name"] == "tea-brewing").unwrap().clone();
    assert_eq!((tea["description"].as_str(), tea["pinned"].as_bool()), (Some("Brew loose tea well."), Some(false)));
    let edited = text.replace("90", "85");
    c.ok("skill.save", json!({ "name": "tea-brewing", "text": edited }));
    assert_eq!(c.ok("skill.read", json!({ "name": "tea-brewing" }))["text"].as_str().unwrap().trim(), edited.trim());
    c.ok("skill.undo", json!({ "name": "tea-brewing" }));
    assert_eq!(c.ok("skill.read", json!({ "name": "tea-brewing" }))["text"].as_str().unwrap().trim(), text.trim());
    assert_eq!(c.fails("skill.save", json!({ "name": "tea-brewing", "text": "no header" })), "bad_request");
    c.ok("skill.delete", json!({ "name": "tea-brewing" }));
    assert_eq!(c.fails("skill.read", json!({ "name": "tea-brewing" })), "not_found");
    c.ok("skill.undo", json!({ "name": "tea-brewing" }));
    c.ok("skill.read", json!({ "name": "tea-brewing" }));
    assert_eq!(c.fails("skill.undo", json!({ "name": "nothing-here" })), "not_found");
}

#[test]
fn the_first_hello_brings_the_starter_skills_once() {
    let phone = Phone::new();
    let names = |c: &mut Chelus| -> Vec<String> {
        let l = c.ok("skill.list", json!({}));
        l["skills"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap().to_string()).collect()
    };
    let mut c = phone.hello();
    let first = names(&mut c);
    assert!(first.len() > 10);
    assert!(first.iter().any(|n| n == "notes") && first.iter().any(|n| n == "chelus-guide"));
    c.ok("skill.delete", json!({ "name": first[0] }));
    drop(c);
    assert_eq!(names(&mut phone.hello()), first[1..], "a deleted starter stays deleted");
}

#[test]
fn a_skill_change_asks_inside_its_step() {
    let text = "---\nname: hello\ndescription: Say hello.\n---\n# Hello\n\nSay it.\n";
    let mock = Mock::script(vec![
        call(&[("skill_manage", json!({ "action": "create", "name": "hello", "content": text, "purpose": "Keep it." }))]),
        say(&["Kept."]),
    ]);
    let phone = Phone::with(&mock, "");
    let mut c = phone.hello();
    let s = c.session();
    c.send(s, "Remember how");
    let start = c.event("step.start");
    let ask = c.event("approval.asked")["approval"].clone();
    assert_eq!((ask["step"].clone(), ask["tool"].as_str()), (start["step"].clone(), Some("skill_manage")));
    let labels: Vec<&Value> = ask["choices"].as_array().unwrap().iter().map(|c| &c["label"]).collect();
    assert_eq!(labels, ["Allow once", "Allow for this conversation", "Always for this skill", "Deny"]);
    c.ok("approval.answer", json!({ "id": ask["id"], "choice": "deny" }));
    c.event("turn.done");
    let ends = c.events("step.end");
    assert_eq!((ends.len(), ends[0]["status"].as_str()), (1, Some("denied")), "one step, one end");
    assert!(!phone.path("data/skills/hello").exists());
}

#[test]
fn suggested_changes_wait_for_the_owner() {
    let phone = Phone::new();
    let mut c = phone.hello();
    c.ok("memory.add", json!({ "target": "memory", "text": "The backup runs on Sunday" }));
    let put = |id: &str, text: &str| {
        let payload = json!({ "target": "memory", "ops": [{ "action": "add", "content": text }] }).to_string();
        phone
            .db()
            .execute(
                "INSERT INTO skill_pending (id, ts, session_id, origin, skill, gist, payload) VALUES (?, 1, NULL, 'memory_review', 'memory', ?, ?)",
                [id, "Remember the port", &payload],
            )
            .unwrap();
    };
    put("aa11", "The port is 8022");
    put("bb22", "Something wrong");
    let l = c.ok("change.list", json!({}))["changes"].clone();
    assert_eq!((l.as_array().unwrap().len(), l[0]["about"].as_str()), (2, Some("memory")));
    assert!(l.to_string().contains("8022"));
    assert_eq!(c.ok("state", json!({}))["counts"]["changes"], 2);
    c.ok("change.answer", json!({ "id": "aa11", "accept": true }));
    c.ok("change.answer", json!({ "id": "bb22", "accept": false }));
    let m = c.ok("memory.list", json!({})).to_string();
    assert!(m.contains("8022") && !m.contains("Something wrong"));
    assert_eq!(c.fails("change.answer", json!({ "id": "aa11", "accept": true })), "not_found");
    assert_eq!(c.fails("change.answer", json!({ "id": "aa11" })), "bad_request");
}
