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
  /model          pick or switch model and reasoning level
  /new            start a fresh conversation
  /learn [what]   turn something into a skill
  /memory         show what Chelus remembers
  /notes          the notes folder
  /approvals      manage tool grants (revoke ID, clear)
  /quit           exit (Ctrl-D works too)
Ctrl-C cancels the current reply.
More: chelus setup, chelus login --help, chelus skills --help";

#[derive(Parser)]
#[command(name = "chelus", version = VERSION, about = "Chelus: a small agent that lives on this phone.")]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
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
    /// Run the Telegram bot bridge (answers only the owner)
    Telegram,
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
    /// Interactive setup wizard (ChatGPT sign-in, API key, model & reasoning)
    Setup,
    /// Pick or switch the active model and reasoning effort
    Model,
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
    let key = match load_api_key(&s) {
        Ok(k) => k,
        Err(e) => {
            if std::io::IsTerminal::is_terminal(&io::stdin())
                && std::io::IsTerminal::is_terminal(&io::stdout())
            {
                s = crate::setup::run_wizard(&s)?;
                load_api_key(&s)?
            } else {
                return Err(e);
            }
        }
    };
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
        if line == "/model" {
            match crate::setup::pick_model_interactive(&s) {
                Ok(updated) => s = updated,
                Err(e) => eprintln!("{}", term::paint(term::stderr_is_tty(), &format!("[model] {e}"), &["red"])),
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
            let key = load_api_key(s).map_err(|e| cron::CronError(e.0))?;
            let client = ProviderClient::new(s.request_timeout);
            let mut runner = cron::Runner {
                s,
                api_key: &key,
                store: &store,
                client: &client,
                deliver: None,
                log: Box::new(|l| eprintln!("{l}")),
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
    let s = match load_settings() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[config] {e}");
            return EXIT_CONFIG;
        }
    };
    load_env_file(&s.config_dir);

    let res = match cli.command.unwrap_or(Commands::Chat { new: false, session: None }) {
        Commands::Chat { new, session } => cmd_chat(&s, new, session),
        Commands::Ask { new, session, allow_risky, text } => {
            cmd_ask(&s, new, session, allow_risky, text)
        }
        Commands::Telegram => crate::telegram::run(&s),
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
            } else {
                notes::owner_command(&s, "/note", &name.join(" "))
            };
            println!("{out}");
            Ok(EXIT_OK)
        }
        Commands::Setup => crate::setup::run_wizard(&s).map(|_| EXIT_OK),
        Commands::Model => crate::setup::pick_model_interactive(&s).map(|_| EXIT_OK),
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
            Ok(true) => println!("Signed out: removed {}", codex_auth::auth_path(s).display()),
            Ok(false) => println!("Not signed in (no token file found)."),
            Err(e) => {
                eprintln!("[login] {e}");
                return Ok(EXIT_CONFIG);
            }
        }
        return Ok(EXIT_OK);
    }
    if status {
        match codex_auth::load_tokens(s) {
            Ok(Some(tok)) => {
                println!(
                    "ChatGPT/Codex auth: {}\n{}",
                    codex_auth::auth_path(s).display(),
                    codex_auth::token_summary(&tok)
                );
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
