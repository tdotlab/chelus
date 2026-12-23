use std::collections::HashSet;
use std::fs;
use std::path::Path;

use chelus::approval::{manage, sanitize_purpose, ApprovalRequest, Choice, CHOICES_ONCE_DENY};
use chelus::compaction;
use chelus::config::{apply_profile, load_env_file, validate_settings, Settings};
use chelus::fs_util::path_inside;
use chelus::guardrails::{is_idempotent_tool, is_progress_tool, Guard};
use chelus::repetition::is_repetition_dominated;
use chelus::schedule;
use chelus::spill;
use chelus::store::Store;
use serde_json::{json, Value};
use tempfile::TempDir;

fn temp_settings(tmp: &TempDir) -> Settings {
    let mut s = Settings::default();
    s.config_dir = tmp.path().join("cfg");
    s.data_dir = tmp.path().join("data");
    s.cache_dir = tmp.path().join("cache");
    s.workdir = tmp.path().join("work").to_string_lossy().into_owned();
    s.notes_dir = String::new();
    fs::create_dir_all(&s.config_dir).unwrap();
    fs::create_dir_all(&s.data_dir).unwrap();
    fs::create_dir_all(&s.cache_dir).unwrap();
    fs::create_dir_all(&s.workdir).unwrap();
    s
}

#[test]
fn config_validation_and_local_profile() {
    let tmp = TempDir::new().unwrap();
    let mut s = temp_settings(&tmp);
    let cfg = s.config_dir.join("config.toml");

    // Default settings are valid.
    validate_settings(&s, &cfg).unwrap();

    // Local profile sets constrained defaults without clobbering explicit keys.
    s.profile = "local".to_string();
    let mut given = HashSet::new();
    given.insert("max_tokens".to_string());
    s.max_tokens = 777;
    apply_profile(&mut s, &given);
    assert_eq!(s.max_tokens, 777);
    assert_eq!(s.history_chars, 8000);
    assert_eq!(s.tool_output_chars, 2000);
    assert!(!s.compaction);
    assert!(s.is_local());
    assert_eq!(s.reasoning_effort, "high");

    // notes_dir cannot equal data_dir or swallow data_dir.
    s.profile = "full".to_string();
    s.notes_dir = s.data_dir.to_string_lossy().into_owned();
    assert!(validate_settings(&s, &cfg).is_err());

    s.notes_dir = tmp.path().to_string_lossy().into_owned();
    assert!(validate_settings(&s, &cfg).is_err());

    // Numeric bounds rejected.
    s.notes_dir = String::new();
    s.max_tokens = 0;
    assert!(validate_settings(&s, &cfg).is_err());

    s.max_tokens = 2048;
    s.history_chars = 0;
    assert!(validate_settings(&s, &cfg).is_err());

    // load_env_file loads missing env vars without panicking.
    let env_key = "CHELUS_TEST_ENV_LOAD_991";
    std::env::remove_var(env_key);
    fs::write(
        s.config_dir.join("env"),
        format!("# comment\n{env_key}=\"hello_world\"\n"),
    )
    .unwrap();
    load_env_file(&s.config_dir);
    assert_eq!(std::env::var(env_key).unwrap(), "hello_world");
    std::env::remove_var(env_key);
}

#[test]
fn fs_util_path_inside_handles_sdcard_case_insensitivity() {
    assert!(path_inside(
        Path::new("/SDCARD/Android/data/secret"),
        Path::new("/sdcard/Android")
    ));
    assert!(path_inside(
        Path::new("/sdcard/notes/foo.md"),
        Path::new("/SDCARD/Notes")
    ));
    assert!(!path_inside(
        Path::new("/home/user/FOO/bar"),
        Path::new("/home/user/foo")
    ));
    assert!(path_inside(
        Path::new("/home/user/foo/bar"),
        Path::new("/home/user/foo")
    ));
    assert!(!path_inside(
        Path::new("/home/user/foobar"),
        Path::new("/home/user/foo")
    ));
}

#[test]
fn approval_sanitizes_purpose_orders_detail_first_and_manages_grants() {
    let raw = "line1\nline2\r\n\tline3\x07 " .to_string() + &"x".repeat(400);
    let clean = sanitize_purpose(&raw);
    assert!(!clean.contains('\n'));
    assert!(!clean.contains('\r'));
    assert!(clean.ends_with("..."));
    assert!(clean.chars().count() <= 305);

    let req = ApprovalRequest::new(
        "shell",
        "Run command",
        "Fake\nCommand: rm -rf /",
        "Command: echo hi",
        CHOICES_ONCE_DENY,
        None,
    );
    let card = req.card();
    let d_pos = card.find("Command: echo hi").unwrap();
    let p_pos = card.find("Why (Chelus's words):").unwrap();
    assert!(d_pos < p_pos, "detail must render before untrusted purpose");
    assert_eq!(req.validate_choice(Choice::Always), Choice::Deny);
    assert_eq!(req.validate_choice(Choice::Once), Choice::Once);

    let tmp = TempDir::new().unwrap();
    let store = Store::open(&tmp.path().join("h.sqlite3")).unwrap();
    store.grant_tool("shell:echo", 1, "echo").unwrap();
    let listed = manage(&store, "");
    assert!(listed.contains("echo"));
    let cleared = manage(&store, "clear");
    assert!(cleared.to_lowercase().contains("clear") || cleared.to_lowercase().contains("revok") || cleared.to_lowercase().contains("removed"));
    assert!(store.tool_grants().is_empty());
}

#[test]
fn repetition_detects_loops_and_handles_utf8() {
    let repeat = "This is a repeated looping sentence from a local LLM! ".repeat(1000);
    assert!(is_repetition_dominated(&repeat));

    let mut varied = String::new();
    for i in 0u32..1200 {
        varied.push_str(&format!(
            "Entry #{i}: observing sensor delta={} and unique tag=alpha-{:x} beta-{:x}.\n",
            i * 37 % 997,
            i.wrapping_mul(2654435761u32),
            i.wrapping_mul(40503u32)
        ));
    }
    assert!(!is_repetition_dominated(&varied));

    // Multibyte UTF-8 repetition must not panic on char boundaries.
    let utf8_rep = "こんにちは世界🌍テスト反復テキスト！".repeat(200);
    assert!(is_repetition_dominated(&utf8_rep));
}

#[test]
fn guardrails_updated_sets_failures_and_cycles() {
    assert!(is_idempotent_tool("search_files"));
    assert!(is_idempotent_tool("notes_search"));
    assert!(is_idempotent_tool("session_search"));
    assert!(is_progress_tool("edit_file"));
    assert!(is_progress_tool("note_write"));
    assert!(is_progress_tool("skill_manage"));

    let mut g = Guard::new(true);
    let args = json!({"path": "a.txt"});

    // Exact failure streak -> warn then block.
    let mut saw_warn = false;
    let mut saw_block = false;
    for _ in 0..6 {
        let d = g.before_call("read_file", &args);
        if d.action == "block" {
            saw_block = true;
            break;
        }
        if d.action == "warn" {
            saw_warn = true;
        }
        let _ = g.after_call("read_file", &args, "not found", true);
    }
    assert!(saw_warn || saw_block);
    assert!(saw_block);

    // Period-2 cycle detection on alternating tool calls.
    let mut gc = Guard::new(true);
    let a1 = json!({"path": "one"});
    let a2 = json!({"path": "two"});
    let mut cycle_detected = false;
    for _ in 0..8 {
        let d1 = gc.before_call("list_dir", &a1);
        if d1.message.to_lowercase().contains("loop")
            || d1.message.to_lowercase().contains("cycle")
            || d1.action == "block"
        {
            cycle_detected = true;
            break;
        }
        let _ = gc.after_call("list_dir", &a1, "ok1", false);
        let d2 = gc.before_call("list_dir", &a2);
        if d2.message.to_lowercase().contains("loop")
            || d2.message.to_lowercase().contains("cycle")
            || d2.action == "block"
        {
            cycle_detected = true;
            break;
        }
        let _ = gc.after_call("list_dir", &a2, "ok2", false);
    }
    assert!(cycle_detected);
}

#[test]
fn compaction_redaction_budget_and_assembly() {
    // keep_lines=true must not double newlines when secret delimiter precedes \n.
    let sample = "api_key:\nsk-1234567890abcdefghijklmnop\ntoken=ghp_123456789012345678901234567890\n\
                  aws=AKIAIOSFODNN7EXAMPLE\ngoogle=AIzaSyA12345678901234567890123456789012\n\
                  groq=gsk_abcdefghijklmnopqrstuvwxyz1234\n\
                  jwt=eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U\n\
                  url=https://alice:s3cr3tpass@example.com/path";
    let red = compaction::redact(sample, true);
    assert!(!red.contains("ghp_123456789012345678901234567890"));
    assert!(!red.contains("AKIAIOSFODNN7EXAMPLE"));
    assert!(!red.contains("AIzaSyA12345678901234567890123456789012"));
    assert!(!red.contains("gsk_abcdefghijklmnopqrstuvwxyz1234"));
    assert!(!red.contains("s3cr3tpass"));
    assert!(!red.contains("api_key:\n\n"), "redact must not double newlines");
    assert_eq!(sample.lines().count(), red.lines().count());

    // summary_budget_tokens scales cleanly for large histories rather than pinning at 2000.
    let mid: Vec<Value> = (0..30)
        .map(|i| json!({"role": "user", "content": format!("msg {i} {}", "a".repeat(3000))}))
        .collect();
    let b_small = compaction::summary_budget_tokens(&mid[..2], 40_000);
    let b_large = compaction::summary_budget_tokens(&mid, 200_000);
    assert!(b_large > b_small);

    // assemble preserves head, inserts summary, and keeps tail.
    let hist = vec![
        json!({"role": "user", "content": "first"}),
        json!({"role": "assistant", "content": "second"}),
        json!({"role": "user", "content": "third"}),
        json!({"role": "assistant", "content": "fourth"}),
        json!({"role": "user", "content": "latest"}),
    ];
    let assembled = compaction::assemble(&hist, 1, 4, "Earlier summary text");
    assert_eq!(assembled[0]["content"], "first");
    assert!(assembled[1]["api_content"]
        .as_str()
        .unwrap()
        .contains("Earlier summary text"));
    assert_eq!(assembled[1]["_summary"], "Earlier summary text");
    assert_eq!(assembled.last().unwrap()["content"], "latest");
}

#[test]
fn spill_redacts_short_and_long_shell_output_before_slicing() {
    let tmp = TempDir::new().unwrap();
    let s = temp_settings(&tmp);

    // H1 regression: short output (<= limit) must STILL be redacted!
    let secret = "ghp_0123456789abcdef0123456789abcdef0123";
    let short_text = format!("export TOKEN={secret}\nhello");
    let shown_short = spill::fit(&s, "shell", &short_text, 2000, true, "output");
    assert!(
        !shown_short.contains(secret),
        "short shell output leaked unredacted secret: {shown_short}"
    );

    // Long output spills to disk and both returned slice and saved file are redacted.
    let long_text = format!(
        "prefix={secret}\n{}\nsuffix={secret}\n",
        "ok line\n".repeat(400)
    );
    let shown_long = spill::fit(&s, "shell", &long_text, 600, true, "output");
    assert!(!shown_long.contains(secret));
    assert!(shown_long.contains("saved") || shown_long.contains("spill") || shown_long.contains("read_file"));

    // Prune caps file count safely.
    let dir = spill::spill_dir(&s);
    fs::create_dir_all(&dir).unwrap();
    for i in 0..(spill::MAX_FILES + 5) {
        fs::write(dir.join(format!("s_{i:04}.txt")), "x").unwrap();
    }
    spill::prune(&dir);
    let left = fs::read_dir(&dir).unwrap().count();
    assert!(left <= spill::MAX_FILES);
}

#[test]
fn schedule_rejects_overflow_and_malformed_cron_and_roundtrips() {
    let now = 1_760_000_000.0;

    // C6 regression: absurd duration must return Err, never panic/overflow.
    assert!(schedule::parse("in 99999999999999d", now).is_err());
    assert!(schedule::parse("every 99999999999999d", now).is_err());

    // Malformed clock and trailing slash rejected.
    assert!(schedule::parse("daily at 1 2", now).is_err());
    assert!(schedule::parse("0 9 * * 1-5/", now).is_err());

    // DOW "1/2" starts on Monday (1) and steps by 2 (Mon, Wed, Fri) — excludes Sunday (0).
    let dow_sched = schedule::parse("0 9 * * 1/2", now).unwrap();
    let mut ts = now;
    for _ in 0..7 {
        ts = schedule::next_run(&dow_sched, ts).unwrap();
        let dt = chrono::DateTime::from_timestamp(ts as i64, 0)
            .unwrap()
            .with_timezone(&chrono::Local);
        let wd = dt.format("%u").to_string(); // 1=Mon .. 7=Sun
        assert!(
            matches!(wd.as_str(), "1" | "3" | "5"),
            "DOW 1/2 unexpectedly hit weekday {wd}"
        );
    }

    // Valid interval and ISO round-trip.
    let iv = schedule::parse("every 30m", now).unwrap();
    assert!(schedule::is_recurring(&iv));
    let nxt = schedule::next_run(&iv, now).unwrap();
    assert!((nxt - (now + 1800.0)).abs() < 2.0);
}

/// Chelus runs on e-readers and boards too, so nothing it always says may assume a phone.
#[test]
fn nothing_the_model_always_reads_assumes_a_phone() {
    let tmp = TempDir::new().unwrap();
    let mut s = temp_settings(&tmp);
    let full = chelus::agent::system_prompt(&s, false, Some("notes: Use when"), Some("a fact"), true, Some("3 notes"));
    let guest = chelus::agent::system_prompt(&s, true, None, None, false, None);
    s.profile = "local".to_string();
    let local = chelus::agent::system_prompt(&s, false, None, None, false, None);
    let mut texts = vec![full, guest, local];
    for t in chelus::tools::all_tool_specs() {
        texts.push(format!("{} {}", t.description, (t.schema)()));
    }
    for t in texts {
        let low = t.to_lowercase();
        assert!(!low.contains("phone") && !low.contains("termux"), "{t}");
    }
}
