use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use chelus::approval::{ApprovalRequest, Choice};
use chelus::config::Settings;
use chelus::notes::{self, Index};
use chelus::repetition::is_repetition_dominated;
use chelus::skills::guard;
use chelus::store::{recent_window, Store};
use chelus::tools::{search, ToolCtx};
use serde_json::{json, Value};

fn main() {
    let args: Vec<String> = env::args().collect();
    let mode = args.get(1).map(String::as_str).unwrap_or("micro");

    if mode == "vault" {
        let vault_dir = PathBuf::from(&args[2]);
        let data_dir = PathBuf::from(&args[3]);
        let _ = fs::create_dir_all(&data_dir);
        let s = Settings {
            config_dir: data_dir.clone(),
            data_dir: data_dir.clone(),
            cache_dir: data_dir.clone(),
            workdir: vault_dir.to_string_lossy().into_owned(),
            notes_dir: vault_dir.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let store = Store::open(&s.db_path()).unwrap();
        let sid = store.new_session().unwrap();
        let mut viewed = HashSet::new();
        let mut staged = Vec::new();
        let mut mem_fail = 0;
        let mut mem_notes = Vec::new();
        let mut note_changes = Vec::new();
        let mut edit_misses = HashMap::new();
        let history = Vec::new();
        let mut approve = |_: ApprovalRequest| Choice::Deny;
        let mut ev = |_: &str, _: &str| {};
        let mut ctx = ToolCtx {
            store: &store,
            session_id: sid,
            guest: false,
            actor: "foreground",
            viewed: &mut viewed,
            staged: &mut staged,
            memory_failures: &mut mem_fail,
            memory_notes: &mut mem_notes,
            note_changes: &mut note_changes,
            edit_misses: &mut edit_misses,
            live_history: &history,
            approve: &mut approve,
            on_event: &mut ev,
        };

        // Cold index + search
        let t0 = Instant::now();
        let mut idx = Index::open(&s).unwrap();
        idx.sync().unwrap();
        drop(idx);
        let _ = notes::handle_search(&s, &json!({"query": "calibration"}), &mut ctx).unwrap();
        let cold_ms = t0.elapsed().as_secs_f64() * 1000.0;

        // Warm search avg 20
        let queries = [
            "calibration", "battery", "termux", "backup", "schedule",
            "alpha", "gamma", "network", "sensor", "deploy",
            "sqlite", "telegram", "budget", "android", "router",
            "kernel", "latency", "thermal", "memory", "storage",
        ];
        let t1 = Instant::now();
        for q in queries {
            let _ = notes::handle_search(&s, &json!({"query": q}), &mut ctx).unwrap();
        }
        let warm_avg_ms = (t1.elapsed().as_secs_f64() * 1000.0) / queries.len() as f64;

        // Lint check
        let t2 = Instant::now();
        let issues = notes::lint(&s).unwrap();
        let lint_ms = t2.elapsed().as_secs_f64() * 1000.0;

        println!(
            "{}",
            json!({
                "cold_index_search_ms": cold_ms,
                "warm_search_avg_ms": warm_avg_ms,
                "lint_ms": lint_ms,
                "lint_count": issues.len()
            })
        );
        return;
    }

    // Microbenchmarks
    let repo_dir = args.get(2).cloned().unwrap_or_else(|| "/home/antigravity/tdotlab/chelus".to_string());
    let data_dir = PathBuf::from(args.get(3).map(String::as_str).unwrap_or("/tmp/chelus_bench_micro"));
    let _ = fs::create_dir_all(&data_dir);

    // 1. recent_window(200 msgs)
    let msgs: Vec<Value> = (0..200)
        .map(|i| {
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            json!({
                "role": role,
                "content": format!("Message {i}: discussing lightweight agent state on constrained Android hardware. {}", "x".repeat(160))
            })
        })
        .collect();
    let iters = 200;
    let t0 = Instant::now();
    let mut keep = 0usize;
    for _ in 0..iters {
        keep += recent_window(&msgs, 40_000).len();
    }
    let recent_ms = (t0.elapsed().as_secs_f64() * 1000.0) / iters as f64;

    // 2. is_repetition_dominated (50 KB repeat & 50 KB non-repeat)
    let rep_50k = "Repeating loop token output from small local model! ".repeat(1000);
    let mut nonrep_50k = String::with_capacity(55_000);
    let mut idx = 0u32;
    while nonrep_50k.len() < 51_000 {
        nonrep_50k.push_str(&format!(
            "log={idx} h={:x} v={:x} note=steady-signal\n",
            idx.wrapping_mul(2654435761u32),
            idx.wrapping_mul(40503u32)
        ));
        idx += 1;
    }
    let t1 = Instant::now();
    let mut r_hit = false;
    for _ in 0..20 {
        r_hit |= is_repetition_dominated(&rep_50k);
    }
    let rep_ms = (t1.elapsed().as_secs_f64() * 1000.0) / 20.0;

    let t2 = Instant::now();
    let mut nr_hit = false;
    for _ in 0..20 {
        nr_hit |= is_repetition_dominated(&nonrep_50k);
    }
    let nonrep_ms = (t2.elapsed().as_secs_f64() * 1000.0) / 20.0;

    // 3. skill_guard::scan on 100 KB doc
    let mut doc_100k = String::with_capacity(102_000);
    for i in 0..1000 {
        doc_100k.push_str(&format!(
            "## Section {i}\nUse the tool carefully and verify output hashes before updating local files ({:x}).\n",
            i * 97 + 13
        ));
    }
    let t3 = Instant::now();
    let mut findings = 0usize;
    for _ in 0..10 {
        findings += guard::scan(&doc_100k).len();
    }
    let guard_ms = (t3.elapsed().as_secs_f64() * 1000.0) / 10.0;

    // 4. search_files regex across repo
    let s = Settings {
        config_dir: data_dir.clone(),
        data_dir: data_dir.clone(),
        cache_dir: data_dir.clone(),
        workdir: repo_dir,
        ..Default::default()
    };
    let store = Store::open(&s.db_path()).unwrap();
    let sid = store.new_session().unwrap();
    let mut viewed = HashSet::new();
    let mut staged = Vec::new();
    let mut mem_fail = 0;
    let mut mem_notes = Vec::new();
    let mut note_changes = Vec::new();
    let mut edit_misses = HashMap::new();
    let history = Vec::new();
    let mut approve = |_: ApprovalRequest| Choice::Deny;
    let mut ev = |_: &str, _: &str| {};
    let mut ctx = ToolCtx {
        store: &store,
        session_id: sid,
        guest: false,
        actor: "foreground",
        viewed: &mut viewed,
        staged: &mut staged,
        memory_failures: &mut mem_fail,
        memory_notes: &mut mem_notes,
        note_changes: &mut note_changes,
        edit_misses: &mut edit_misses,
        live_history: &history,
        approve: &mut approve,
        on_event: &mut ev,
    };
    let t4 = Instant::now();
    let s_out = search::handle(
        &s,
        &json!({"pattern": "fn\\s+\\w+_\\w+|def\\s+\\w+_\\w+", "limit": 50}),
        &mut ctx,
    )
    .unwrap();
    let search_ms = t4.elapsed().as_secs_f64() * 1000.0;

    println!(
        "{}",
        json!({
            "recent_window_200_ms": recent_ms,
            "repetition_50k_repeat_ms": rep_ms,
            "repetition_50k_nonrepeat_ms": nonrep_ms,
            "skill_guard_100k_ms": guard_ms,
            "search_files_repo_ms": search_ms,
            "keep": keep,
            "r_hit": r_hit,
            "nr_hit": nr_hit,
            "findings": findings,
            "search_len": s_out.len()
        })
    );
}
