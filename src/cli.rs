use std::io::{self, BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Local};
use clap::{Parser, Subcommand};

use crate::agent::{Agent, LEARN_STEPS};
use crate::approval::{self, ApprovalRequest, Choice};
use crate::config::{load_api_key, load_env_file, load_settings, ConfigError, Settings, VERSION};
use crate::cron;
use crate::curator;
use crate::learn;
use crate::memory;
use crate::notes;
use crate::provider::ProviderClient;
use crate::review;
use crate::schedule;
use crate::skills;
use crate::store::Store;
use crate::term::{self, Spinner};
use crate::tools::jobs;

pub const EXIT_OK: i32 = 0;
pub const EXIT_PROVIDER: i32 = 1;
pub const EXIT_CONFIG: i32 = 2;
pub const EXIT_INTERRUPT: i32 = 130;

const CHAT_HINT: &str = "/help lists commands, /model switches model, /new starts fresh, Ctrl-C cancels, Ctrl-D quits";
const CHAT_HELP: &str = "Commands:
  /status         show provider, channels, and capabilities
  /model          pick or switch model and reasoning level
  /reasoning      change reasoning/thinking level
  /new            start a fresh conversation
  /skills         list skills and pending changes
  /pending        show changes waiting for approval
  /undo NAME      undo the last change to a skill
  /learn [what]   turn something into a skill
  /memory         show memory (or: /memory forget user|memory N)
  /notes          the notes folder (/notes check, /note NAME)
  /cron           scheduled jobs (/cron pause|resume|remove JOB)
  /approvals      manage tool grants (revoke ID, clear)
  /quit           exit (Ctrl-D works too)
Ctrl-C cancels the current reply.
More: chelus setup, chelus status, chelus config --help, chelus login --help";

#[derive(Parser)]
#[command(name = "chelus", version = VERSION, about = "Chelus: a small agent that lives on your device.")]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// The Android app's side door: JSON lines on stdin and stdout (docs/APP_PROTOCOL.md)
    #[command(hide = true)]
    App,
    /// Interactive chat (default; resumes the latest conversation)
    Chat {
        #[arg(long, conflicts_with = "session")]
        new: bool,
        #[arg(long)]
        session: Option<i64>,
    },
    /// One message, print the reply, exit
    Ask {
        #[arg(long, conflicts_with = "session")]
        new: bool,
        #[arg(long)]
        session: Option<i64>,
        #[arg(long)]
        allow_risky: bool,
        #[arg(required = true)]
        text: Vec<String>,
    },
    /// Run or configure the Telegram bot bridge (auto-sets up on TTY if needed)
    Telegram {
        /// Action: run (default), setup, or guests [list|add ID|remove ID]
        #[arg(default_value = "run")]
        action: String,
        rest: Vec<String>,
    },
    /// Show active provider, auth, channels, and out-of-the-box capabilities
    #[command(visible_alias = "doctor")]
    Status,
    /// Inspect or update config.toml settings: list, get, set, unset, path
    Config {
        #[arg(default_value = "list")]
        action: String,
        rest: Vec<String>,
    },
    /// Manage integration environment variables in ~/.config/chelus/env
    Env {
        #[arg(default_value = "list")]
        action: String,
        rest: Vec<String>,
    },
    /// Inspect or stop detached background shell jobs: list, log, kill
    Jobs {
        #[arg(default_value = "list")]
        action: String,
        job_id: Option<String>,
    },
    /// Show, locate, or reset Chelus's persona: show, path, reset
    Persona {
        #[arg(default_value = "show")]
        action: String,
    },
    /// List ordinary tool grants; revoke ID or clear
    Approvals {
        rest: Vec<String>,
    },
    /// List conversations
    Sessions,
    /// Print a conversation (default: latest)
    Show {
        session: Option<i64>,
    },
    /// Token usage and cache hits (default: latest conversation)
    Usage {
        session: Option<i64>,
    },
    /// List, review, undo and manage skills
    Skills {
        #[arg(default_value = "list")]
        action: String,
        name: Option<String>,
    },
    /// Scheduled jobs: list, add, pause, resume, remove, run, runs
    Cron {
        #[arg(default_value = "list")]
        action: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        repeat: Option<i64>,
        #[arg(long)]
        script: Option<String>,
        #[arg(long)]
        no_agent: bool,
        #[arg(long)]
        no_catch_up: bool,
        rest: Vec<String>,
    },
    /// Show what Chelus remembers, or forget an entry
    Memory {
        #[arg(default_value = "show")]
        action: String,
        rest: Vec<String>,
    },
    /// The notes folder: recent notes and broken links; or show one note
    Notes {
        #[arg(long)]
        check: bool,
        name: Vec<String>,
    },
    /// Interactive setup hub (provider, telegram, web, features, skills, env)
    Setup {
        /// Optional section: provider, telegram, web, features, skills, env, menu
        section: Option<String>,
    },
    /// Pick or switch the active model and reasoning effort
    Model,
    /// Change reasoning/thinking level for the active model
    Reasoning,
    /// Sign in with a ChatGPT account (Codex device-code OAuth; no API key needed)
    Login {
        /// Show current ChatGPT/Codex sign-in status
        #[arg(long)]
        status: bool,
        /// Import tokens from ~/.codex/auth.json (or a custom path)
        #[arg(long, num_args = 0..=1, default_missing_value = "")]
        import: Option<String>,
        /// Remove saved ChatGPT/Codex tokens
        #[arg(long)]
        logout: bool,
        /// Kept for compatibility (login now configures automatically on TTY)
        #[arg(long)]
        configure: bool,
        /// Save tokens without prompting for model/reasoning or updating config.toml
        #[arg(long)]
        no_configure: bool,
        /// Set model slug non-interactively (skips model picker)
        #[arg(long)]
        model: Option<String>,
        /// Set reasoning effort non-interactively (low|medium|high|xhigh|max|ultra|off)
        #[arg(long)]
        effort: Option<String>,
    },
}

fn fmt_time(ts: f64) -> String {
    DateTime::from_timestamp(ts as i64, 0)
        .map(|dt| dt.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "?".to_string())
}

fn print_event(spin: &Spinner, kind: &str, text: &str) {
    let label = match kind {
        "tool" => "  > ",
        "result" => "    = ",
        "output" => "      ",
        "denied" => "  x denied: ",
        "retry" | "wait" | "notice" => "  ~ ",
        "guard" => "  ! ",
        "usage" => "  . ",
        "memory" => "  + remembered: ",
        "notes" => "  + note: ",
        _ => "  ",
    };
    let styles: &[&str] = match kind {
        "tool" => &["cyan"],
        "result" | "output" | "usage" => &["dim"],
        "denied" | "guard" => &["red"],
        "retry" | "wait" | "notice" => &["yellow"],
        "memory" | "notes" => &["green"],
        _ => &[],
    };
    let tty = term::stderr_is_tty();
    let cols = term::columns(tty);
    let body = if kind == "output" {
        if !tty {
            return;
        }
        let lines = term::preview(text, 6, cols.saturating_sub(label.len()));
        if lines.is_empty() {
            return;
        }
        lines.join("\n")
    } else {
        term::clean(text)
    };
    let wrapped = term::wrap(&body, cols, label, &" ".repeat(label.len()));
    let _guard = spin.pause();
    for line in wrapped.split('\n') {
        eprintln!("{}", term::paint(tty, line, styles));
    }
}

fn ask_permission(spin: &Spinner, req: ApprovalRequest) -> Choice {
    let _guard = spin.pause();
    let card = term::clean(&req.card()).replace('\n', "\n  ");
    println!("\n  {card}");
    let menu: Vec<&str> = req
        .choices
        .iter()
        .map(|c| match c {
            Choice::Once => "[o]nce",
            Choice::Session => "[s]ession",
            Choice::Always => "[a]lways",
            Choice::Deny => "[N]o",
        })
        .collect();
    print!("  ? {} ", menu.join("  "));
    let _ = io::stdout().flush();
    let mut line = String::new();
    if io::stdin().lock().read_line(&mut line).unwrap_or(0) == 0 {
        return Choice::Deny;
    }
    req.validate_choice(Choice::from_answer(&line))
}

fn pick_session(store: &Store, new: bool, session: Option<i64>) -> Result<i64, ConfigError> {
    if let Some(sid) = session {
        if !store.session_exists(sid) {
            return Err(ConfigError(format!(
                "no conversation #{sid} (see: chelus sessions)"
            )));
        }
        return Ok(sid);
    }
    if new {
        return store
            .new_session()
            .map_err(|e| ConfigError(format!("database error: {e}")));
    }
    match store.latest_session() {
        Some(sid) => Ok(sid),
        None => store
            .new_session()
            .map_err(|e| ConfigError(format!("database error: {e}"))),
    }
}

fn cmd_chat(s_in: &Settings, new: bool, session: Option<i64>) -> Result<i32, ConfigError> {
    let mut s = s_in.clone();
    let mut ran_wizard = false;
    let key = match load_api_key(&s) {
        Ok(k) => k,
        Err(e) => {
            if std::io::IsTerminal::is_terminal(&io::stdin())
                && std::io::IsTerminal::is_terminal(&io::stdout())
            {
                s = crate::setup::run_wizard(&s)?;
                ran_wizard = true;
                load_api_key(&s)?
            } else {
                return Err(e);
            }
        }
    };
    if !ran_wizard {
        crate::manage::seed_starter_skills_once(&s, term::stdout_is_tty());
    }
    let s_ref = &s;
    let store = Store::open(&s_ref.db_path())
        .map_err(|e| ConfigError(format!("cannot open history database: {e}")))?;
    let client = ProviderClient::new(s_ref.request_timeout);
    let mut sid = pick_session(&store, new, session)?;
    let history = store.messages(sid).unwrap_or_default();
    let past = history.len();
    let tty = term::stdout_is_tty();
    let cols = term::columns(tty);
    let effort_tag = if s.thinking {
        format!(" ({})", s.reasoning_effort)
    } else {
        String::new()
    };
    let head = format!(
        "Chelus {VERSION} | {}{effort_tag} | conversation #{sid}{}",
        s.model,
        if past > 0 {
            format!(" (resumed, {past} messages)")
        } else {
            " (new)".to_string()
        }
    );
    println!("{}", term::paint(tty, &term::wrap(&head, cols, "", ""), &["bold"]));
    println!("{}", term::paint(tty, &term::wrap(CHAT_HINT, cols, "", ""), &["dim"]));

    let hist_path = s.data_dir.join("chat_history");
    let spin = Spinner::new();
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_c = Arc::clone(&cancel);
    let _ = ctrlc::set_handler(move || {
        cancel_c.store(true, Ordering::Relaxed);
    });

    let stdin = io::stdin();
    let mut line_buf = String::new();
    loop {
        cancel.store(false, Ordering::Relaxed);
        print!("{}", term::paint(tty, "you> ", &["bold", "green"]));
        let _ = io::stdout().flush();
        line_buf.clear();
        match stdin.lock().read_line(&mut line_buf) {
            Ok(0) => {
                println!();
                return Ok(EXIT_OK);
            }
            Ok(_) => {}
            Err(_) => return Ok(EXIT_INTERRUPT),
        }
        let line = line_buf.trim();
        if line.is_empty() {
            continue;
        }
        term::append_history(&hist_path, line);
        if matches!(line, "/quit" | "/exit") {
            return Ok(EXIT_OK);
        }
        if line == "/new" {
            sid = store.new_session().unwrap_or(sid);
            println!("{}", term::paint(tty, &format!("started conversation #{sid}"), &["dim"]));
            continue;
        }
        if line == "/help" {
            println!("{CHAT_HELP}");
            continue;
        }
        if line == "/status" {
            println!("{}", crate::manage::render_status(&s));
            continue;
        }
        if line == "/skills" {
            let _ = cmd_skills(&s, "list", None);
            continue;
        }
        if line == "/pending" {
            let _ = cmd_skills(&s, "pending", None);
            continue;
        }
        if let Some(target) = line.strip_prefix("/undo ") {
            let _ = cmd_skills(&s, "undo", Some(target.trim()));
            continue;
        }
        if line == "/cron" || line.starts_with("/cron ") {
            let parts: Vec<String> = line["/cron".len()..]
                .split_whitespace()
                .map(str::to_string)
                .collect();
            let act = parts.first().map(String::as_str).unwrap_or("list");
            let rest = if parts.len() > 1 { &parts[1..] } else { &[] };
            if matches!(act, "list" | "pause" | "resume" | "remove" | "runs") {
                let _ = cmd_cron(&s, act, None, None, None, false, false, rest);
            } else {
                println!("usage: /cron [list | pause|resume|remove JOB | runs [JOB]]");
            }
            continue;
        }
        if line == "/model" {
            match crate::setup::pick_model_interactive(&s) {
                Ok(updated) => s = updated,
                Err(e) => eprintln!("{}", term::paint(term::stderr_is_tty(), &format!("[model] {e}"), &["red"])),
            }
            continue;
        }
        if line == "/reasoning" {
            match crate::setup::pick_reasoning_interactive(&s) {
                Ok(updated) => s = updated,
                Err(e) => eprintln!("{}", term::paint(term::stderr_is_tty(), &format!("[reasoning] {e}"), &["red"])),
            }
            continue;
        }
        if line == "/approvals" || line.starts_with("/approvals ") {
            let rest = line.strip_prefix("/approvals").unwrap_or("").trim();
            println!("{}", approval::manage(&store, rest));
            continue;
        }
        if line == "/memory" {
            println!("{}", memory::owner_view(&s));
            continue;
        }
        if let Some(rest) = line.strip_prefix("/memory ") {
            let parts: Vec<&str> = rest.split_whitespace().collect();
            if parts.len() == 3 && parts[0] == "forget" {
                match memory::forget(&s, parts[1], parts[2]) {
                    Ok(m) => println!("{m}"),
                    Err(e) => eprintln!("[memory] {e}"),
                }
            } else {
                println!("usage: /memory  or  /memory forget user|memory N");
            }
            continue;
        }
        if line == "/notes" || line.starts_with("/notes ") || line.starts_with("/note ") {
            let mut it = line.splitn(2, |c: char| c.is_whitespace());
            let cmd = it.next().unwrap_or("/notes");
            let rest = it.next().unwrap_or("").trim();
            println!("{}", notes::owner_command(&s, cmd, rest));
            continue;
        }

        let mut api_text: Option<String> = None;
        let mut step_limit: Option<usize> = None;
        if line == "/learn" || line.starts_with("/learn ") || line.starts_with("/learn\t") || line.starts_with("/learn\n") {
            if s.is_local() {
                println!("{}", learn::LOCAL_REFUSAL);
                continue;
            }
            let arg = line["/learn".len()..].trim();
            api_text = Some(learn::build_prompt(&s, arg));
            step_limit = Some(LEARN_STEPS);
        }

        let done_jobs = jobs::collect(&s);
        for text in &done_jobs {
            println!("{text}");
        }
        if !done_jobs.is_empty() {
            let base = api_text.as_deref().unwrap_or(line);
            api_text = Some(format!(
                "[Background shell runs that ended since the owner's last message:\n\n{}]\n\n{base}",
                done_jobs.join("\n\n")
            ));
        }

        let mut approve_cb = |req: ApprovalRequest| ask_permission(&spin, req);
        let mut on_event = |kind: &str, text: &str| print_event(&spin, kind, text);
        let mut recover_cb = |secs: f64, cycle: usize, total: usize, err: &str| -> bool {
            let _g = spin.pause();
            eprintln!("  ~ {} unavailable ({err}); retrying in {secs:.0}s (try {cycle}/{total})", s.provider);
            std::thread::sleep(Duration::from_secs_f64(secs.max(0.0)));
            !cancel.load(Ordering::Relaxed)
        };

        spin.start("thinking");
        let (res, review_due, mem_review_due) = {
            let mut agent = Agent::new(&s, &key, &store, &client, sid, &mut approve_cb, &mut on_event);
            agent.cancel_flag = Some(Arc::clone(&cancel));
            agent.autorecover = Some(&mut recover_cb);
            let r = agent.run_turn(line, api_text.as_deref(), step_limit, None);
            (r, agent.review_due, agent.memory_review_due)
        };
        spin.stop();

        match res {
            Ok(reply) => {
                let cleaned = term::clean(&reply).trim().to_string();
                let wrapped = term::wrap(&cleaned, cols, "bot> ", "");
                let prefix = term::paint(tty, "bot>", &["bold", "cyan"]);
                let rest = wrapped.strip_prefix("bot>").unwrap_or(&wrapped);
                println!("{prefix}{rest}\n");
                if (review_due || mem_review_due) && !s.is_local() {
                    spin.start("reviewing");
                    let rr = review::run(&s, &key, &store, &client, sid, false, review_due, mem_review_due);
                    spin.stop();
                    if !rr.staged.is_empty() {
                        println!("  ~ {} change(s) wait for you: chelus skills pending", rr.staged.len());
                    }
                }
            }
            Err(e) => {
                if cancel.load(Ordering::Relaxed) {
                    println!("{}", term::paint(tty, "[cancelled]", &["dim"]));
                } else {
                    println!("{}", term::paint(tty, &format!("[error] {}", term::clean(&e.message)), &["red"]));
                }
            }
        }
    }
}

fn cmd_ask(
    s: &Settings,
    new: bool,
    session: Option<i64>,
    allow_risky: bool,
    text: Vec<String>,
) -> Result<i32, ConfigError> {
    let key = load_api_key(s)?;
    crate::manage::seed_starter_skills_once(s, false);
    let store = Store::open(&s.db_path())
        .map_err(|e| ConfigError(format!("cannot open history database: {e}")))?;
    let client = ProviderClient::new(s.request_timeout);
    let sid = pick_session(&store, new, session)?;
    let spin = Spinner::new();
    let mut approve_cb = |_req: ApprovalRequest| {
        if allow_risky {
            Choice::Once
        } else {
            Choice::Deny
        }
    };
    let mut on_event = |kind: &str, detail: &str| print_event(&spin, kind, detail);
    let mut agent = Agent::new(s, &key, &store, &client, sid, &mut approve_cb, &mut on_event);
    agent.reusable_approvals = false;
    match agent.run_turn(&text.join(" "), None, None, None) {
        Ok(reply) => {
            println!("{reply}");
            Ok(EXIT_OK)
        }
        Err(e) => {
            eprintln!("[error] {e}");
            Ok(EXIT_PROVIDER)
        }
    }
}

fn cmd_sessions(s: &Settings) -> Result<i32, ConfigError> {
    let store = Store::open(&s.db_path())
        .map_err(|e| ConfigError(format!("cannot open history database: {e}")))?;
    let rows = store.list_sessions(20);
    if rows.is_empty() {
        println!("no conversations yet");
    } else {
        for (sid, updated, title, count) in rows {
            println!("#{sid:<4} {}  {count:>3} msgs  {title}", fmt_time(updated));
        }
    }
    Ok(EXIT_OK)
}

fn cmd_show(s: &Settings, session: Option<i64>) -> Result<i32, ConfigError> {
    let store = Store::open(&s.db_path())
        .map_err(|e| ConfigError(format!("cannot open history database: {e}")))?;
    let Some(sid) = session.or_else(|| store.latest_session()) else {
        println!("no such conversation");
        return Ok(EXIT_CONFIG);
    };
    if !store.session_exists(sid) {
        println!("no such conversation");
        return Ok(EXIT_CONFIG);
    }
    let arch = store.archived_count(sid);
    if arch > 0 {
        println!("[{arch} older messages were summarized; the summary rides with the first message below]");
    }
    for m in store.messages(sid).unwrap_or_default() {
        let role = m.get("role").and_then(serde_json::Value::as_str).unwrap_or("");
        if role == "tool" {
            let first: String = m
                .get("content")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(120)
                .collect();
            println!("  = {first}");
        } else if let Some(tcs) = m.get("tool_calls").and_then(serde_json::Value::as_array) {
            if !tcs.is_empty() {
                for tc in tcs {
                    let f = tc.get("function");
                    let n = f.and_then(|x| x.get("name")).and_then(serde_json::Value::as_str).unwrap_or("?");
                    let a: String = f
                        .and_then(|x| x.get("arguments"))
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("")
                        .chars()
                        .take(120)
                        .collect();
                    println!("  > {n} {a}");
                }
            } else {
                println!("bot> {}", m.get("content").and_then(serde_json::Value::as_str).unwrap_or(""));
            }
        } else {
            let who = if role == "user" { "you" } else { "bot" };
            println!("{who}> {}", m.get("content").and_then(serde_json::Value::as_str).unwrap_or(""));
        }
    }
    Ok(EXIT_OK)
}

fn cmd_usage(s: &Settings, session: Option<i64>) -> Result<i32, ConfigError> {
    let store = Store::open(&s.db_path())
        .map_err(|e| ConfigError(format!("cannot open history database: {e}")))?;
    let sid = session.or_else(|| store.latest_session());
    let mut rows = Vec::new();
    if let Some(id) = sid {
        rows.push((format!("conversation #{id}"), store.usage_totals(Some(id))));
    }
    rows.push(("all conversations".to_string(), store.usage_totals(None)));
    for (label, t) in rows {
        let rate = if t.prompt > 0 {
            format!("{}%", (100 * t.cache_hit) / t.prompt)
        } else {
            "-".to_string()
        };
        println!(
            "{label}: {} calls, {} tokens in ({} cached, {rate}), {} out",
            t.calls, t.prompt, t.cache_hit, t.completion
        );
    }
    Ok(EXIT_OK)
}

fn cmd_skills(s: &Settings, action: &str, name: Option<&str>) -> Result<i32, ConfigError> {
    let store = Store::open(&s.db_path())
        .map_err(|e| ConfigError(format!("cannot open history database: {e}")))?;
    let base = skills::root(s);
    if matches!(action, "view" | "approve" | "reject" | "undo" | "pin" | "unpin" | "revoke")
        && name.is_none()
    {
        eprintln!("usage: chelus skills {action} NAME");
        return Ok(EXIT_CONFIG);
    }
    let res: Result<(), skills::SkillError> = (|| match action {
        "list" => {
            let found = skills::discover(&base);
            let usage_map: std::collections::HashMap<String, _> = store
                .usage_rows()
                .into_iter()
                .map(|r| (r.name.clone(), r))
                .collect();
            for k in &found {
                let mut tags = Vec::new();
                if let Some(u) = usage_map.get(&k.name) {
                    if let Some(ref cb) = u.created_by {
                        tags.push(cb.as_str());
                    }
                    if u.state != "active" {
                        tags.push(u.state.as_str());
                    }
                    if u.pinned != 0 {
                        tags.push("pinned");
                    }
                }
                let tag_s = if tags.is_empty() {
                    String::new()
                } else {
                    format!("  [{}]", tags.join(", "))
                };
                println!(
                    "{}/{}: {}{tag_s}",
                    if k.category.is_empty() { "general" } else { &k.category },
                    k.name,
                    k.description
                );
            }
            if found.is_empty() {
                println!("no skills yet (they live in {})", base.display());
            }
            for p in skills::archived_dirs(&base) {
                if let Some(n) = p.file_name() {
                    println!("archived: {}", n.to_string_lossy());
                }
            }
            Ok(())
        }
        "view" => {
            let sk = skills::require(&base, name.unwrap())?;
            println!("{}", skills::read_skill_file(&sk.path)?);
            Ok(())
        }
        "pending" => {
            let recs = store.pending();
            if recs.is_empty() {
                println!("no changes are waiting");
            }
            for r in recs {
                println!("{}\n", skills::tools::pending_card(&r, s));
            }
            Ok(())
        }
        "approve" => {
            println!("{}", skills::tools::apply_pending(s, &store, name.unwrap())?);
            Ok(())
        }
        "reject" => {
            println!("{}", skills::tools::reject_pending(&store, name.unwrap())?);
            Ok(())
        }
        "undo" => {
            println!("{}", skills::tools::undo(s, &store, name.unwrap())?);
            Ok(())
        }
        "pin" | "unpin" => {
            let n = name.unwrap();
            let _ = store.set_usage_state(n, None, Some(if action == "pin" { 1 } else { 0 }), None, None);
            println!(
                "{n}: {}",
                if action == "pin" {
                    "pinned (the curator leaves it alone)"
                } else {
                    "unpinned"
                }
            );
            Ok(())
        }
        "revoke" => {
            let n = name.unwrap();
            if store.revoke_skill(n) {
                println!("{n}: no longer always allowed");
            } else {
                println!("{n} had no standing approval");
            }
            Ok(())
        }
        "history" => {
            for r in store.revisions(name, 20) {
                let file_s = if r.file.is_empty() { "-" } else { &r.file };
                let u = if r.undone != 0 { "  (undone)" } else { "" };
                println!(
                    "{}  {:<20} {:<11} {:<24} by {}{u}",
                    fmt_time(r.ts),
                    r.skill,
                    r.action,
                    file_s,
                    r.actor
                );
            }
            Ok(())
        }
        "curate" => {
            println!("{}", curator::run_now(s, &store));
            Ok(())
        }
        "install-starters" => {
            let (installed, skipped) = crate::manage::install_starter_skills(s)
                .map_err(|e| skills::SkillError(e.0))?;
            if !installed.is_empty() {
                println!("Installed starter skills: {}", installed.join(", "));
            } else {
                println!("All starter skills are already installed.");
            }
            if !skipped.is_empty() {
                println!("Already present (kept untouched): {}", skipped.join(", "));
            }
            Ok(())
        }
        _ => Err(skills::SkillError(format!("unknown skills action '{action}'"))),
    })();
    if let Err(e) = res {
        eprintln!("[skills] {e}");
        return Ok(EXIT_CONFIG);
    }
    Ok(EXIT_OK)
}

#[allow(clippy::too_many_arguments)]
fn cmd_cron(
    s: &Settings,
    action: &str,
    name: Option<&str>,
    repeat: Option<i64>,
    script: Option<&str>,
    no_agent: bool,
    no_catch_up: bool,
    rest: &[String],
) -> Result<i32, ConfigError> {
    let store = Store::open(&s.db_path())
        .map_err(|e| ConfigError(format!("cannot open history database: {e}")))?;
    let res: Result<i32, cron::CronError> = (|| match action {
        "list" => {
            let jobs = store.cron_jobs();
            if jobs.is_empty() {
                println!("No scheduled jobs.");
            } else {
                for j in &jobs {
                    println!("{}", cron::describe_job(j));
                }
                println!("\nJobs run while the Telegram bridge is running (chelus telegram).");
            }
            Ok(EXIT_OK)
        }
        "add" => {
            let need = if no_agent { 1 } else { 2 };
            if rest.len() < need {
                eprintln!("[cron] usage: chelus cron add [--name N] [--repeat N] [--script FILE [--no-agent]] SCHEDULE PROMPT...");
                return Ok(EXIT_CONFIG);
            }
            let prompt = rest[1..].join(" ");
            let job = cron::create(s, &store, &rest[0], &prompt, name, repeat, !no_catch_up, script, no_agent)?;
            println!("Added:\n{}", cron::describe_job(&job));
            Ok(EXIT_OK)
        }
        "pause" => {
            if rest.len() != 1 {
                return Err(cron::CronError("usage: chelus cron pause JOB".to_string()));
            }
            println!("{}", cron::describe_job(&cron::pause(&store, &rest[0])?));
            Ok(EXIT_OK)
        }
        "resume" => {
            if rest.len() != 1 {
                return Err(cron::CronError("usage: chelus cron resume JOB".to_string()));
            }
            println!("{}", cron::describe_job(&cron::resume(&store, &rest[0])?));
            Ok(EXIT_OK)
        }
        "remove" => {
            if rest.len() != 1 {
                return Err(cron::CronError("usage: chelus cron remove JOB".to_string()));
            }
            println!("Removed: {}", cron::describe_job(&cron::remove(&store, &rest[0])?));
            Ok(EXIT_OK)
        }
        "runs" => {
            let job_id = if let Some(rf) = rest.first() {
                Some(cron::resolve(&store, rf)?.id)
            } else {
                None
            };
            for r in store.cron_runs(job_id.as_deref(), 20) {
                let when = schedule::describe(r.finished.or(Some(r.claimed)));
                let sess = r
                    .session_id
                    .map(|id| format!(", conversation #{id}"))
                    .unwrap_or_default();
                let err = r
                    .error
                    .as_deref()
                    .map(|e| format!("\n    {e}"))
                    .unwrap_or_default();
                println!(
                    "#{} {} {}: {} at {when}, delivery {}{sess}{err}",
                    r.id,
                    r.job_id,
                    r.kind,
                    r.status,
                    r.delivery.as_deref().unwrap_or("none")
                );
            }
            Ok(EXIT_OK)
        }
        "run" => {
            if rest.len() != 1 {
                return Err(cron::CronError("usage: chelus cron run JOB".to_string()));
            }
            let job = cron::resolve(&store, &rest[0])?;
            let key = if job.no_agent {
                String::new()
            } else {
                let k = load_api_key(s).map_err(|e| cron::CronError(e.0))?;
                crate::manage::seed_starter_skills_once(s, false);
                k
            };
            let client = ProviderClient::new(s.request_timeout);
            let mut runner = cron::Runner {
                s,
                api_key: &key,
                store: &store,
                client: &client,
                deliver: None,
                log: Box::new(|l| eprintln!("{l}")),
                watch: None,
            };
            let res = cron::run_now(&mut runner, &rest[0])?;
            if res.text.is_empty() {
                println!("(silent: the job had nothing to report)");
            } else {
                println!("{}", res.text);
            }
            Ok(if matches!(res.status.as_str(), "ok" | "silent") {
                EXIT_OK
            } else {
                EXIT_PROVIDER
            })
        }
        _ => Err(cron::CronError(format!("unknown cron action '{action}'"))),
    })();
    match res {
        Ok(code) => Ok(code),
        Err(e) => {
            eprintln!("[cron] {e}");
            Ok(EXIT_CONFIG)
        }
    }
}

pub fn run() -> i32 {
    let cli = Cli::parse();
    if matches!(cli.command, Some(Commands::App)) {
        // Before anything is read: the app may start this to unpack its Linux base first.
        return crate::app::run();
    }
    let is_setup = matches!(cli.command, Some(Commands::Setup { .. }));
    let s = match load_settings() {
        Ok(s) => s,
        Err(e) => {
            if is_setup {
                Settings::default()
            } else {
                eprintln!("[config] {e}");
                return EXIT_CONFIG;
            }
        }
    };
    load_env_file(&s.config_dir);

    let res = match cli.command.unwrap_or(Commands::Chat { new: false, session: None }) {
        Commands::App => Ok(crate::app::run()),
        Commands::Chat { new, session } => cmd_chat(&s, new, session),
        Commands::Ask { new, session, allow_risky, text } => {
            cmd_ask(&s, new, session, allow_risky, text)
        }
        Commands::Telegram { action, rest } => cmd_telegram(&s, &action, &rest),
        Commands::Status => {
            println!("{}", crate::manage::render_status(&s));
            Ok(EXIT_OK)
        }
        Commands::Config { action, rest } => cmd_config(&s, &action, &rest),
        Commands::Env { action, rest } => cmd_env(&s, &action, &rest),
        Commands::Jobs { action, job_id } => {
            crate::manage::jobs_cli(&s, &action, job_id.as_deref()).map(|out| {
                println!("{out}");
                EXIT_OK
            })
        }
        Commands::Persona { action } => match action.as_str() {
            "path" => {
                println!("{}", crate::manage::persona_path_for(&s).display());
                Ok(EXIT_OK)
            }
            "reset" => crate::manage::persona_reset(&s).map(|msg| {
                println!("{msg}");
                EXIT_OK
            }),
            "show" => {
                println!("{}", crate::manage::persona_show(&s));
                Ok(EXIT_OK)
            }
            other => Err(ConfigError(format!("unknown persona action '{other}'"))),
        },
        Commands::Approvals { rest } => {
            Store::open(&s.db_path())
                .map(|st| {
                    println!("{}", approval::manage(&st, &rest.join(" ")));
                    EXIT_OK
                })
                .map_err(|e| ConfigError(format!("cannot open history database: {e}")))
        }
        Commands::Sessions => cmd_sessions(&s),
        Commands::Show { session } => cmd_show(&s, session),
        Commands::Usage { session } => cmd_usage(&s, session),
        Commands::Skills { action, name } => cmd_skills(&s, &action, name.as_deref()),
        Commands::Cron {
            action,
            name,
            repeat,
            script,
            no_agent,
            no_catch_up,
            rest,
        } => cmd_cron(&s, &action, name.as_deref(), repeat, script.as_deref(), no_agent, no_catch_up, &rest),
        Commands::Memory { action, rest } => match action.as_str() {
            "show" => {
                println!("{}", memory::owner_view(&s));
                Ok(EXIT_OK)
            }
            "forget" => {
                if rest.len() != 2 {
                    eprintln!("usage: chelus memory forget user|memory N");
                    Ok(EXIT_CONFIG)
                } else {
                    match memory::forget(&s, &rest[0], &rest[1]) {
                        Ok(m) => {
                            println!("{m}");
                            Ok(EXIT_OK)
                        }
                        Err(e) => {
                            eprintln!("[memory] {e}");
                            Ok(EXIT_CONFIG)
                        }
                    }
                }
            }
            "path" => {
                println!("{}", memory::root(&s).display());
                Ok(EXIT_OK)
            }
            _ => {
                eprintln!("unknown memory action '{action}'");
                Ok(EXIT_CONFIG)
            }
        },
        Commands::Notes { check, name } => {
            let out = if check {
                notes::owner_command(&s, "/notes", "check")
            } else if name.is_empty() {
                notes::owner_command(&s, "/notes", "")
            } else {
                notes::owner_command(&s, "/note", &name.join(" "))
            };
            println!("{out}");
            Ok(EXIT_OK)
        }
        Commands::Setup { section } => {
            crate::manage::run_setup_hub(&s, section.as_deref()).map(|_| EXIT_OK)
        }
        Commands::Model => crate::setup::pick_model_interactive(&s).map(|_| EXIT_OK),
        Commands::Reasoning => crate::setup::pick_reasoning_interactive(&s).map(|_| EXIT_OK),
        Commands::Login {
            status,
            import,
            logout,
            configure,
            no_configure,
            model,
            effort,
        } => cmd_login(
            &s,
            status,
            import.as_deref(),
            logout,
            configure,
            no_configure,
            model.as_deref(),
            effort.as_deref(),
        ),
    };

    match res {
        Ok(code) => code,
        Err(e) => {
            eprintln!("[config] {e}");
            EXIT_CONFIG
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn cmd_login(
    s: &Settings,
    status: bool,
    import: Option<&str>,
    logout: bool,
    configure: bool,
    no_configure: bool,
    preset_model: Option<&str>,
    preset_effort: Option<&str>,
) -> Result<i32, ConfigError> {
    use crate::codex_auth;
    if logout {
        match codex_auth::remove_tokens(s) {
            Ok(true) => {
                println!("Signed out: removed {}", codex_auth::auth_path(s).display());
                if s.is_codex() {
                    println!("Note: config.toml still has provider = \"{}\"; run `chelus setup` to switch providers.", s.provider);
                }
            }
            Ok(false) => println!("Not signed in (no token file found)."),
            Err(e) => {
                eprintln!("[login] {e}");
                return Ok(EXIT_CONFIG);
            }
        }
        return Ok(EXIT_OK);
    }
    if status {
        if std::env::var("CHELUS_CODEX_ACCESS_TOKEN")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
        {
            println!("ChatGPT/Codex auth: using CHELUS_CODEX_ACCESS_TOKEN from environment.");
            return Ok(EXIT_OK);
        }
        match codex_auth::load_tokens(s) {
            Ok(Some(tok)) => {
                println!(
                    "ChatGPT/Codex auth: {}\n{}",
                    codex_auth::auth_path(s).display(),
                    codex_auth::token_summary(&tok)
                );
                if !s.is_codex() {
                    println!("  (active provider in config.toml is currently {:?})", s.provider);
                }
                return Ok(EXIT_OK);
            }
            Ok(None) => {
                println!("Not signed in to ChatGPT/Codex. Run `chelus setup` or `chelus login` (or `chelus login --import`).");
                return Ok(EXIT_PROVIDER);
            }
            Err(e) => {
                eprintln!("[login] {e}");
                return Ok(EXIT_CONFIG);
            }
        }
    }
    let tty = term::stdout_is_tty();
    let check = if term::color_on(tty) { "✓" } else { "OK" };
    let tokens = if let Some(raw_path) = import {
        let p_opt = if raw_path.trim().is_empty() {
            None
        } else {
            Some(std::path::Path::new(raw_path))
        };
        match codex_auth::import_codex_cli_tokens(s, p_opt) {
            Ok(t) => {
                println!(
                    "{} Imported ChatGPT/Codex tokens into {}.",
                    term::paint(tty, check, &["bold", "green"]),
                    codex_auth::auth_path(s).display()
                );
                t
            }
            Err(e) => {
                eprintln!("[login] {e}");
                return Ok(EXIT_CONFIG);
            }
        }
    } else {
        match codex_auth::login_interactive(s, None) {
            Ok(t) => {
                println!(
                    "{} {}",
                    term::paint(tty, check, &["bold", "green"]),
                    term::paint(tty, "Signed in to ChatGPT!", &["bold"])
                );
                t
            }
            Err(e) => {
                eprintln!("[login] {e}");
                return Ok(EXIT_PROVIDER);
            }
        }
    };
    println!(
        "{}\n",
        term::wrap(&codex_auth::token_summary(&tokens), term::columns(tty), "  ", "  ")
    );

    let should_configure =
        !no_configure && (configure || preset_model.is_some() || preset_effort.is_some() || tty);
    if should_configure {
        let codex_settings = Settings {
            provider: "codex".to_string(),
            base_url: codex_auth::CODEX_BASE_URL.to_string(),
            model: if s.is_codex() {
                s.model.clone()
            } else {
                String::new()
            },
            ..s.clone()
        };
        let (model, thinking, effort) = if !tty && preset_model.is_none() {
            (codex_auth::CODEX_DEFAULT_MODEL.to_string(), true, "medium".to_string())
        } else {
            crate::setup::pick_codex_model_and_effort(
                &codex_settings,
                &tokens.access_token,
                preset_model,
                preset_effort,
            )?
        };
        crate::setup::write_config_updates(
            s,
            &[
                ("provider", toml::Value::String("codex".to_string())),
                ("base_url", toml::Value::String(codex_auth::CODEX_BASE_URL.to_string())),
                ("model", toml::Value::String(model)),
                ("thinking", toml::Value::Boolean(thinking)),
                ("reasoning_effort", toml::Value::String(effort)),
            ],
            &["profile"],
        )?;
        let updated = load_settings()?;
        crate::setup::print_ready_summary(
            &updated,
            Some("Run `chelus` to start chatting, or `/model` anytime to switch."),
        );
    } else if !s.is_codex() {
        println!(
            "Run `chelus setup` or `chelus model` to pick a model and update {}.",
            s.config_dir.join("config.toml").display()
        );
    }
    Ok(EXIT_OK)
}

fn cmd_telegram(s_in: &Settings, action: &str, rest: &[String]) -> Result<i32, ConfigError> {
    match action {
        "setup" => {
            crate::manage::setup_telegram(s_in)?;
            Ok(EXIT_OK)
        }
        "guests" => {
            let sub = rest.first().map(String::as_str).unwrap_or("list");
            match sub {
                "list" => {
                    let guests = crate::manage::telegram_guests_list(&s_in.config_dir);
                    if guests.is_empty() {
                        println!("No Telegram guests configured.");
                    } else {
                        for g in guests {
                            println!("{g}");
                        }
                    }
                    Ok(EXIT_OK)
                }
                "add" if rest.len() == 2 => {
                    let guests = crate::manage::telegram_guests_add(&s_in.config_dir, &rest[1])?;
                    let joined = guests
                        .iter()
                        .map(i64::to_string)
                        .collect::<Vec<_>>()
                        .join(", ");
                    println!("Telegram guests: {joined}");
                    Ok(EXIT_OK)
                }
                "remove" if rest.len() == 2 => {
                    let (removed, _) =
                        crate::manage::telegram_guests_remove(&s_in.config_dir, &rest[1])?;
                    if removed {
                        println!("Removed {}.", rest[1]);
                    } else {
                        println!("Guest {} was not in the list.", rest[1]);
                    }
                    Ok(EXIT_OK)
                }
                _ => {
                    eprintln!("usage: chelus telegram guests [list | add USER_ID | remove USER_ID]");
                    Ok(EXIT_CONFIG)
                }
            }
        }
        "run" => {
            let mut s = s_in.clone();
            let mut ran_wizard = false;
            if std::io::IsTerminal::is_terminal(&io::stdin())
                && std::io::IsTerminal::is_terminal(&io::stdout())
            {
                let (tok_ok, id_ok) = crate::manage::telegram_is_configured(&s.config_dir);
                if !(tok_ok && id_ok) {
                    println!("Telegram isn't configured yet — let's set it up now.");
                    crate::manage::setup_telegram(&s)?;
                }
                if load_api_key(&s).is_err() {
                    println!("Model provider isn't configured yet — let's set it up now.");
                    s = crate::setup::run_wizard(&s)?;
                    ran_wizard = true;
                }
            }
            if !ran_wizard {
                crate::manage::seed_starter_skills_once(&s, false);
            }
            crate::telegram::run(&s)
        }
        other => Err(ConfigError(format!(
            "unknown telegram action '{other}' (expected run, setup, or guests)"
        ))),
    }
}

fn cmd_config(s: &Settings, action: &str, rest: &[String]) -> Result<i32, ConfigError> {
    match action {
        "path" => {
            println!("{}", s.config_dir.join("config.toml").display());
            Ok(EXIT_OK)
        }
        "list" => {
            println!("{}", crate::manage::config_list(s));
            Ok(EXIT_OK)
        }
        "get" => {
            if rest.len() != 1 {
                eprintln!("usage: chelus config get KEY");
                return Ok(EXIT_CONFIG);
            }
            println!("{}", crate::manage::config_get(s, &rest[0])?);
            Ok(EXIT_OK)
        }
        "set" => {
            if rest.len() < 2 {
                eprintln!("usage: chelus config set KEY VALUE");
                return Ok(EXIT_CONFIG);
            }
            let val = rest[1..].join(" ");
            let updated = crate::manage::config_set(s, &rest[0], &val)?;
            println!("{} = {}", rest[0], crate::manage::config_get(&updated, &rest[0])?);
            Ok(EXIT_OK)
        }
        "unset" => {
            if rest.len() != 1 {
                eprintln!("usage: chelus config unset KEY");
                return Ok(EXIT_CONFIG);
            }
            let updated = crate::manage::config_unset(s, &rest[0])?;
            println!(
                "{} reset to default ({})",
                rest[0],
                crate::manage::config_get(&updated, &rest[0])?
            );
            Ok(EXIT_OK)
        }
        other => Err(ConfigError(format!("unknown config action '{other}'"))),
    }
}

fn cmd_env(s: &Settings, action: &str, rest: &[String]) -> Result<i32, ConfigError> {
    match action {
        "path" => {
            println!("{}", crate::manage::env_path(&s.config_dir).display());
            Ok(EXIT_OK)
        }
        "list" => {
            let keys = crate::manage::env_list(&s.config_dir);
            if keys.is_empty() {
                println!(
                    "No variables saved in {}.",
                    crate::manage::env_path(&s.config_dir).display()
                );
            } else {
                for k in keys {
                    println!("{k}");
                }
            }
            Ok(EXIT_OK)
        }
        "set" => {
            if rest.is_empty() {
                eprintln!("usage: chelus env set KEY [VALUE]");
                return Ok(EXIT_CONFIG);
            }
            let key = &rest[0];
            let val = if rest.len() >= 2 {
                rest[1..].join(" ")
            } else if std::io::IsTerminal::is_terminal(&io::stdin())
                && std::io::IsTerminal::is_terminal(&io::stdout())
            {
                crate::setup::prompt_secret(term::stdout_is_tty(), &format!("Value for {key} (hidden)"))?
            } else {
                eprintln!("usage: chelus env set KEY VALUE");
                return Ok(EXIT_CONFIG);
            };
            let path = crate::manage::env_set(&s.config_dir, key, &val)?;
            println!("Saved {key} in {} (0600).", path.display());
            Ok(EXIT_OK)
        }
        "unset" => {
            if rest.len() != 1 {
                eprintln!("usage: chelus env unset KEY");
                return Ok(EXIT_CONFIG);
            }
            if crate::manage::env_unset(&s.config_dir, &rest[0])? {
                println!("Removed {}.", rest[0]);
            } else {
                println!("{} was not set.", rest[0]);
            }
            Ok(EXIT_OK)
        }
        other => Err(ConfigError(format!("unknown env action '{other}'"))),
    }
}
