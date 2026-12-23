//! The Android app's side door: `chelus app` speaks one JSON object per line on stdin and stdout.
//! docs/APP_PROTOCOL.md describes every message.

mod approvals;
mod base;
mod chat;
mod errors;
mod jobs;
mod library;
mod packages;
mod setup;
mod view;

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{FromRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::config::{load_api_key, load_env_file, load_settings, Settings, VERSION};
use crate::fs_util::FileLock;
use crate::provider::ProviderClient;
use crate::store::Store;
use errors::{AppError, Reply};

const PROTOCOL: i64 = 1;
const LINE_MAX: u64 = 1024 * 1024;
/// How long a second Chelus waits for the first to finish going away.
const TAKE_OVER_S: u64 = 4;
const QUIT_S: u64 = 3;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct Turn {
    cancel: Arc<AtomicBool>,
    number: i64,
}

struct App {
    out: Mutex<File>,
    settings: Mutex<Arc<Settings>>,
    client: Mutex<Arc<ProviderClient>>,
    folder: Mutex<String>,
    turns: Mutex<HashMap<i64, Turn>>,
    turn_ended: Condvar,
    reviews: Mutex<HashMap<i64, Arc<AtomicBool>>>,
    bell: approvals::Bell,
    jobs: jobs::Desk,
    signin: Mutex<Option<Arc<AtomicBool>>>,
    /// The models last listed, with what each can do about reasoning.
    offered: Mutex<Vec<setup::Offer>>,
    plans: Mutex<Vec<packages::Plan>>,
    changing_packages: Mutex<()>,
    /// Turns that wait for an approval right now.
    asking: AtomicUsize,
    /// The app is closing: everything stops, but an open approval stays open for next time.
    quitting: AtomicBool,
}

/// What a request leads to. The answer always goes out before anything it starts.
enum Act {
    Now(Reply),
    Then(Value, Box<dyn FnOnce() + Send>),
    /// Slow work, answered from a thread of its own.
    Later(Box<dyn FnOnce() -> Reply + Send>),
}

fn params<'a>(p: &'a Value, key: &str) -> Result<&'a str, AppError> {
    p.get(key)
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| AppError::bad(format!("{key} is missing")))
}

fn maybe<'a>(p: &'a Value, key: &str) -> Option<&'a str> {
    p.get(key).and_then(Value::as_str).filter(|v| !v.trim().is_empty())
}

fn count(p: &Value, key: &str, default: i64, max: i64) -> i64 {
    p.get(key).and_then(Value::as_i64).unwrap_or(default).clamp(1, max)
}

fn session_of(p: &Value) -> Result<i64, AppError> {
    p.get("session")
        .and_then(Value::as_i64)
        .ok_or_else(|| AppError::bad("session is missing"))
}

fn db_error(e: impl std::fmt::Display) -> AppError {
    AppError::from_text(&format!("database error: {e}"), "internal")
}

/// The host part of the model's address, for messages.
fn host(s: &Settings) -> String {
    if s.is_codex() {
        return "ChatGPT".to_string();
    }
    match setup::host_of(&s.base_url) {
        h if h.is_empty() => "the model service".to_string(),
        h => h,
    }
}

impl App {
    fn new(out: File, s: Settings) -> Arc<Self> {
        Arc::new(Self {
            out: Mutex::new(out),
            client: Mutex::new(Arc::new(ProviderClient::new(s.request_timeout))),
            folder: Mutex::new(s.workdir.clone()),
            settings: Mutex::new(Arc::new(s)),
            turns: Mutex::default(),
            turn_ended: Condvar::new(),
            reviews: Mutex::default(),
            bell: approvals::Bell::default(),
            jobs: jobs::Desk::default(),
            signin: Mutex::new(None),
            offered: Mutex::new(Vec::new()),
            plans: Mutex::default(),
            changing_packages: Mutex::new(()),
            asking: AtomicUsize::new(0),
            quitting: AtomicBool::new(false),
        })
    }

    fn write(&self, v: &Value) {
        let mut line = v.to_string();
        line.push('\n');
        // If the app is gone, stdin ends too and that is what stops Chelus.
        let _ = lock(&self.out).write_all(line.as_bytes());
    }

    fn event(&self, name: &str, mut v: Value) {
        v["event"] = json!(name);
        self.write(&v);
    }

    fn answer(&self, id: &Value, r: Reply) {
        self.write(&match r {
            Ok(v) => json!({ "id": id, "result": v }),
            Err(e) => json!({ "id": id, "error": e.json() }),
        });
    }

    fn quitting(&self) -> bool {
        self.quitting.load(Ordering::Relaxed)
    }

    fn settings(&self) -> Arc<Settings> {
        Arc::clone(&lock(&self.settings))
    }

    fn client(&self) -> Arc<ProviderClient> {
        Arc::clone(&lock(&self.client))
    }

    fn store(&self) -> Result<Store, AppError> {
        Store::open(&self.settings().db_path()).map_err(db_error)
    }

    /// Reads the settings again after they were changed.
    fn reload(&self) -> Result<Arc<Settings>, AppError> {
        let s = Arc::new(read_settings()?);
        *lock(&self.client) = Arc::new(ProviderClient::new(s.request_timeout));
        *lock(&self.settings) = Arc::clone(&s);
        Ok(s)
    }

    fn set_folder(&self, path: &str) -> Reply {
        let p = Path::new(path);
        if !p.is_absolute() || !p.is_dir() {
            return Err(AppError::not_found(format!("{path} is not a folder")));
        }
        *lock(&self.folder) = path.to_string();
        Ok(json!({ "folder": path }))
    }

    fn model(&self) -> Value {
        let s = self.settings();
        let mut v = json!({
            "provider": match crate::providers::of(&s) {
                _ if s.is_codex() => "codex",
                Some(p) => p.id,
                None => s.provider.as_str(),
            },
            "provider_name": crate::providers::label(&s),
            "model": s.model,
            "reasoning": setup::reasoning(&s),
            "ready": true,
        });
        if let Err(e) = load_api_key(&s) {
            v["ready"] = json!(false);
            v["problem"] = AppError::from_text(&e.0, "signed_out").json();
        }
        v
    }

    fn state(&self, store: &Store) -> Value {
        let s = self.settings();
        let gauge = |target: &str| match crate::memory::usage(&s, target) {
            Ok((used, limit, _)) => json!({ "used": used, "limit": limit }),
            Err(_) => Value::Null,
        };
        let running: Vec<Value> = lock(&self.turns)
            .iter()
            .map(|(sid, t)| json!({ "session": sid, "turn": format!("{sid}.{}", t.number) }))
            .collect();
        json!({
            "protocol": PROTOCOL,
            "chelus": VERSION,
            "home": std::env::var("HOME").unwrap_or_default(),
            "folder": *lock(&self.folder),
            "shell": shell_path(),
            "model": self.model(),
            "session": chat::first_session(store),
            "running": running,
            "approvals": chat::open_approvals(store),
            "next_job_at": store.cron_next_due(),
            "counts": {
                "notes": library::count_notes(&s),
                "skills": crate::skills::discover(&crate::skills::root(&s)).len(),
                "jobs": store.cron_jobs().len(),
                "changes": store.pending().len(),
            },
            "memory": gauge("memory"),
            "user": gauge("user"),
            "telegram": crate::manage::telegram_is_configured(&s.config_dir) == (true, true),
        })
    }
}

fn shell_path() -> String {
    let sh = crate::tools::jobs::pick_shell();
    if sh.starts_with('/') {
        return sh.to_string();
    }
    std::env::var_os("PATH")
        .and_then(|path| std::env::split_paths(&path).map(|d| d.join(sh)).find(|p| p.is_file()))
        .map_or_else(|| sh.to_string(), |p| p.to_string_lossy().into_owned())
}

fn read_settings() -> Result<Settings, AppError> {
    let mut s = load_settings().map_err(|e| AppError::new("bad_settings", e.0))?;
    if !s.notes_dir.trim().is_empty() {
        // The folder follows the terminal, but the notes stay where they are.
        s.notes_dir = s.notes_root().to_string_lossy().into_owned();
    }
    if !Path::new(&s.workdir).is_dir() {
        s.workdir = std::env::var("HOME").unwrap_or_else(|_| "/".to_string());
    }
    Ok(s)
}

/// Takes the pipe away from stdin and stdout, so that nothing else can read or write it by accident:
/// not a stray print, and not a command Chelus starts.
fn take_pipe() -> std::io::Result<(File, File)> {
    let private = |fd: RawFd| -> std::io::Result<File> {
        let new = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 10) };
        if new < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_fd(new) })
    };
    let (input, output) = (private(0)?, private(1)?);
    let null = File::open("/dev/null")?;
    use std::os::fd::AsRawFd;
    if unsafe { libc::dup2(null.as_raw_fd(), 0) } < 0 || unsafe { libc::dup2(2, 1) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok((input, output))
}

/// Only one Chelus app process may use the data at a time.
fn only_one(s: &Settings) -> Result<FileLock, AppError> {
    let path = s.data_dir.join("app.lock");
    let until = Instant::now() + Duration::from_secs(TAKE_OVER_S);
    loop {
        match FileLock::try_acquire(&path) {
            Ok(Some(l)) => return Ok(l),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(100)),
            Ok(None) => return Err(AppError::new("busy", "Chelus is already running in another process.")),
            Err(e) => return Err(AppError::from_text(&format!("cannot use {}: {e}", path.display()), "internal")),
        }
    }
}

struct Ready {
    app: Arc<App>,
    store: Store,
    scheduler: Option<std::thread::JoinHandle<()>>,
    _lock: FileLock,
}

fn start(app: &Arc<App>, p: &Value) -> Result<Ready, AppError> {
    let wanted = p.get("protocol").and_then(Value::as_i64).unwrap_or(PROTOCOL);
    if wanted != PROTOCOL {
        return Err(AppError::new("unsupported", format!("This Chelus speaks protocol {PROTOCOL}, not {wanted}."))
            .with("protocol", json!(PROTOCOL)));
    }
    let s = app.reload()?;
    *lock(&app.folder) = s.workdir.clone();
    let _ = crate::fs_util::ensure_dir_0700(&s.data_dir);
    let guard = only_one(&s)?;
    // The app may be the first thing to run here, so it brings the starter skills too.
    crate::manage::seed_starter_skills_once(&s, false);
    let store = app.store()?;
    chat::prepare(&store).map_err(db_error)?;
    Ok(Ready { app: Arc::clone(app), store, scheduler: None, _lock: guard })
}

pub fn run() -> i32 {
    let (input, output) = match take_pipe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("[app] cannot use stdin and stdout: {e}");
            return 1;
        }
    };
    crate::agent::IN_APP.store(true, Ordering::Relaxed);
    let blank = Settings::default();
    load_env_file(&blank.config_dir);
    let app = App::new(output, blank);
    let mut ready: Option<Ready> = None;
    let mut reader = BufReader::with_capacity(8192, input);
    loop {
        let mut line = Vec::new();
        match (&mut reader).take(LINE_MAX + 1).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if line.len() as u64 > LINE_MAX && !line.ends_with(b"\n") {
            app.answer(&Value::Null, Err(AppError::bad("That line is longer than 1 MiB.")));
            if !skip_line(&mut reader) {
                break;
            }
            continue;
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let req: Value = match serde_json::from_slice(&line) {
            Ok(v @ Value::Object(_)) => v,
            _ => {
                app.answer(&Value::Null, Err(AppError::bad("That line isn't a JSON object.")));
                continue;
            }
        };
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(Value::as_str).unwrap_or("").to_string();
        let p = req.get("params").cloned().unwrap_or_else(|| json!({}));
        if method == "quit" {
            app.answer(&id, Ok(json!({})));
            break;
        }
        let act = match (method.as_str(), &mut ready) {
            ("base.unpack" | "base.check", _) => base_method(&app, &method, &p),
            ("hello", r) => {
                if r.is_none() {
                    match start(&app, &p) {
                        Ok(new) => *r = Some(new),
                        Err(e) => {
                            app.answer(&id, Err(e));
                            continue;
                        }
                    }
                }
                let r = r.as_mut().unwrap();
                if let Some(f) = maybe(&p, "folder") {
                    let _ = r.app.set_folder(f);
                }
                let after = if r.scheduler.is_none() { chat::after_hello(&r.app, &r.store) } else { Vec::new() };
                app.answer(&id, Ok(r.app.state(&r.store)));
                if r.scheduler.is_none() {
                    r.scheduler = jobs::start(&r.app);
                }
                after.into_iter().for_each(|f| f());
                continue;
            }
            (_, None) => Act::Now(Err(AppError::bad("Say hello first."))),
            (_, Some(r)) => handle(&r.app, &r.store, &method, p),
        };
        match act {
            Act::Now(r) => app.answer(&id, r),
            Act::Then(v, next) => {
                app.answer(&id, Ok(v));
                next();
            }
            Act::Later(work) => {
                let a = Arc::clone(&app);
                let own = id.clone();
                let spawned = std::thread::Builder::new()
                    .name("request".to_string())
                    .spawn(move || a.answer(&own, work()));
                if let Err(e) = spawned {
                    app.answer(&id, Err(AppError::new("internal", format!("cannot start a thread: {e}"))));
                }
            }
        }
    }
    close(&app);
    // Threads that wait for an approval are still there. Leaving at once ends them and keeps their
    // rows; an ordinary exit would first take apart things they still use.
    unsafe { libc::_exit(0) }
}

fn skip_line(r: &mut impl BufRead) -> bool {
    loop {
        let (n, end) = match r.fill_buf() {
            Ok([]) | Err(_) => return false,
            Ok(b) => match b.iter().position(|c| *c == b'\n') {
                Some(i) => (i + 1, true),
                None => (b.len(), false),
            },
        };
        r.consume(n);
        if end {
            return true;
        }
    }
}

/// Stops what is running, lets it save itself, and leaves open approvals open.
fn close(app: &Arc<App>) {
    app.quitting.store(true, Ordering::SeqCst);
    app.jobs.close();
    if let Some(c) = lock(&app.signin).take() {
        c.store(true, Ordering::Relaxed);
    }
    for c in lock(&app.reviews).values() {
        c.store(true, Ordering::Relaxed);
    }
    for t in lock(&app.turns).values() {
        t.cancel.store(true, Ordering::Relaxed);
    }
    app.bell.ring();
    let until = Instant::now() + Duration::from_secs(QUIT_S);
    while Instant::now() < until {
        if lock(&app.turns).len() <= app.asking.load(Ordering::SeqCst) && app.jobs.idle() && lock(&app.reviews).is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // Never leave the package manager halfway.
    drop(lock(&app.changing_packages));
}

fn base_method(app: &Arc<App>, method: &str, p: &Value) -> Act {
    let named = maybe(p, "prefix").map(PathBuf::from).or_else(base::prefix);
    let Some(prefix) = named else {
        return Act::Now(Err(AppError::bad("prefix is missing")));
    };
    if method == "base.check" {
        let problems = base::check(&prefix);
        return Act::Now(Ok(json!({ "ok": problems.is_empty(), "problems": problems })));
    }
    let archive = match params(p, "archive") {
        Ok(a) => PathBuf::from(a),
        Err(e) => return Act::Now(Err(e)),
    };
    let replace = p.get("replace").and_then(Value::as_bool).unwrap_or(false);
    let app = Arc::clone(app);
    Act::Later(Box::new(move || {
        let Ok(_busy) = app.changing_packages.try_lock() else {
            return Err(AppError::new("busy", "The Linux tools are already being changed."));
        };
        let mut told = Instant::now() - Duration::from_secs(1);
        base::unpack(&archive, &prefix, replace, &mut |done, total| {
            if done == total || told.elapsed() >= Duration::from_millis(100) {
                told = Instant::now();
                app.event("base.progress", json!({ "done": done, "total": total }));
            }
        })
    }))
}

fn handle(app: &Arc<App>, store: &Store, method: &str, p: Value) -> Act {
    let area = method.split('.').next().unwrap_or("");
    match area {
        "state" => Act::Now(Ok(app.state(store))),
        "chat" | "approval" | "grant" | "shell" => chat::handle(app, store, method, p),
        "job" => Act::Now(jobs::handle(app, store, method, &p)),
        "storage" | "package" => package_method(app, method, p),
        "signin" | "key" | "model" | "provider" => setup::handle(app, method, p),
        "memory" | "note" | "skill" | "change" => library::handle(app, method, p),
        "device" if method == "device.wake" => {
            crate::stream::wake();
            Act::Now(Ok(json!({})))
        }
        "device" if method == "device.battery" => {
            let mut v = serde_json::Map::new();
            if let Some(n) = p.get("percent").and_then(Value::as_f64) {
                v.insert("percentage".to_string(), json!(n));
            }
            if let Some(c) = p.get("charging").and_then(Value::as_bool) {
                v.insert("status".to_string(), json!(if c { "CHARGING" } else { "DISCHARGING" }));
            }
            if let Some(t) = p.get("temperature").and_then(Value::as_f64) {
                v.insert("temperature".to_string(), json!(t));
            }
            *lock(&crate::tools::APP_BATTERY) = (!v.is_empty()).then_some(Value::Object(v));
            Act::Now(Ok(json!({})))
        }
        _ => unknown(method),
    }
}

fn unknown(method: &str) -> Act {
    Act::Now(Err(AppError::new("unsupported", format!("There is no method called '{}'.", view::clip(method, 60)))))
}

fn package_method(app: &Arc<App>, method: &str, p: Value) -> Act {
    let app = Arc::clone(app);
    let method = method.to_string();
    if !matches!(
        method.as_str(),
        "storage.sizes" | "storage.clear" | "package.plan" | "package.apply" | "package.list"
    ) {
        return unknown(&method);
    }
    Act::Later(Box::new(move || {
        let s = app.settings();
        let busy = || AppError::new("busy", "The package manager is already working.");
        match method.as_str() {
            "storage.sizes" => {
                let own = p.get("app").and_then(Value::as_u64).unwrap_or(0);
                let home = std::env::var("HOME").unwrap_or_else(|_| "/".to_string());
                packages::sizes(&s, own, Path::new(&home))
            }
            "package.list" => packages::list(),
            "storage.clear" => {
                if p.get("what").and_then(Value::as_str) != Some("downloads") {
                    return Err(AppError::bad("what must be downloads"));
                }
                let _one = app.changing_packages.try_lock().map_err(|_| busy())?;
                packages::clear(&s)
            }
            "package.plan" => {
                let names: Vec<String> = p
                    .get("names")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(|v| v.as_str().unwrap_or("").to_string())
                    .collect();
                let action = p.get("action").and_then(Value::as_str).unwrap_or("install");
                let lean = p.get("lean").and_then(Value::as_bool).unwrap_or(true);
                let _one = app.changing_packages.try_lock().map_err(|_| busy())?;
                let plan = packages::plan(action, &names, lean)?;
                let v = plan.view(&s);
                let mut plans = lock(&app.plans);
                plans.retain(|o| o.id != plan.id);
                plans.push(plan);
                let extra = plans.len().saturating_sub(8);
                plans.drain(..extra);
                Ok(v)
            }
            _ => {
                let id = params(&p, "plan")?;
                let _one = app.changing_packages.try_lock().map_err(|_| busy())?;
                // A plan is good for one go, so a double tap can't run it twice.
                let plan = {
                    let mut plans = lock(&app.plans);
                    let at = plans.iter().position(|o| o.id == id);
                    at.map(|i| plans.remove(i))
                }
                .ok_or_else(|| AppError::not_found("That plan isn't open any more. Look at it again."))?;
                let mut joiner = crate::agent::Utf8Joiner::default();
                let mut changed = None;
                let done = packages::apply(&s, &plan, &mut changed, &mut |bytes| {
                    let text = joiner.feed(bytes);
                    if !text.is_empty() {
                        app.event("package.output", json!({ "plan": plan.id, "text": text }));
                    }
                });
                // The new plan went out with the error, so it can be answered straight away.
                lock(&app.plans).extend(changed);
                done
            }
        }
    }))
}
