//! Scheduled jobs: one thread that wakes for them, and the requests about them.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use super::chat::Narrator;
use super::errors::{AppError, Reply};
use super::{count, lock, maybe, params, App};
use crate::config::load_api_key;
use crate::cron::{self, JobEvent, JobWatch, Runner};
use crate::curator;
use crate::store::{now_secs, CronJob, CronRun, Store};
use crate::tools::jobs as shell_jobs;

/// The clock may be set, or stand still while the phone sleeps, so look at it at least this often.
const LOOK_AGAIN_S: f64 = 300.0;
const BACKGROUND_LOOK_S: f64 = 5.0;

#[derive(Default)]
struct Bench {
    poked: bool,
    /// A background command has started, so there is something to look after.
    nudged: bool,
    asked: VecDeque<String>,
    /// The job that is running now.
    now: Option<String>,
    closed: bool,
}

#[derive(Default)]
pub struct Desk {
    bench: Mutex<Bench>,
    cond: Condvar,
    cancel: Arc<AtomicBool>,
}

impl Desk {
    pub fn close(&self) {
        lock(&self.bench).closed = true;
        self.cancel.store(true, Ordering::Relaxed);
        self.cond.notify_all();
    }

    pub fn idle(&self) -> bool {
        lock(&self.bench).now.is_none()
    }

    pub fn nudge(&self) {
        lock(&self.bench).nudged = true;
        self.cond.notify_all();
    }

    /// Look at the clock and the job list again.
    pub fn poke(&self) {
        lock(&self.bench).poked = true;
        self.cond.notify_all();
    }
}

pub fn start(app: &Arc<App>) -> Option<std::thread::JoinHandle<()>> {
    let app = Arc::clone(app);
    std::thread::Builder::new()
        .name("jobs".to_string())
        .spawn(move || keep_time(&app))
        .map_err(|e| eprintln!("[app] scheduled jobs are off: {e}"))
        .ok()
}

fn keep_time(app: &Arc<App>) {
    let desk = &app.jobs;
    let mut first = true;
    let mut told: Option<Option<f64>> = None;
    loop {
        let (poked, asked) = {
            let mut b = lock(&desk.bench);
            if b.closed {
                return;
            }
            b.nudged = false;
            (std::mem::take(&mut b.poked), std::mem::take(&mut b.asked))
        };
        let mut next = None;
        let mut wait = LOOK_AGAIN_S;
        // The database is only held open while there is something to do.
        if let Ok(store) = app.store() {
            let ready = work(app, &store, first, asked);
            first = false;
            next = store.cron_next_due();
            if let (Some(at), true) = (next, ready) {
                wait = wait.min((at - now_secs()).max(0.5));
            }
            if shell_jobs::any_running(&app.settings()) {
                wait = wait.min(BACKGROUND_LOOK_S);
            }
        }
        if app.quitting() {
            return;
        }
        if poked || told != Some(next) {
            told = Some(next);
            app.event("job.next", json!({ "at": next }));
        }
        let b = lock(&desk.bench);
        if !b.poked && !b.nudged && b.asked.is_empty() && !b.closed {
            let _ = desk.cond.wait_timeout(b, Duration::from_secs_f64(wait));
        }
    }
}

/// Runs what is due. Returns false when there is no model to run jobs with yet.
fn work(app: &Arc<App>, store: &Store, first: bool, asked: VecDeque<String>) -> bool {
    let s = app.settings();
    let key = load_api_key(&s);
    let client = app.client();
    let narrator: std::cell::RefCell<Option<Narrator<'_>>> = std::cell::RefCell::new(None);
    let on_event = |ev: JobEvent<'_>| match ev {
        JobEvent::Started { job, run } => {
            let desk = &app.jobs;
            let mut b = lock(&desk.bench);
            b.now = Some(job.id.clone());
            // A stop is for one run only.
            desk.cancel.store(b.closed, Ordering::Relaxed);
            drop(b);
            app.event("job.start", json!({ "job": job.id, "run": run, "name": job.name }));
        }
        JobEvent::Agent { job, session, event } => {
            let mut n = narrator.borrow_mut();
            n.get_or_insert_with(|| Narrator::new(app, store, &s, session, 1, Some(job.id.clone())))
                .on(event);
        }
        JobEvent::Finished { job, run } => {
            narrator.borrow_mut().take();
            lock(&app.jobs.bench).now = None;
            let runs = store.cron_runs(Some(&job.id), 50);
            if let Some(r) = runs.iter().find(|r| r.id == run) {
                app.event("job.done", run_view(r, &job.name, true));
            }
        }
    };
    let mut runner = Runner {
        s: &s,
        api_key: key.as_deref().unwrap_or(""),
        store,
        client: &client,
        // Every result reaches the app as an event, so it counts as delivered.
        deliver: Some(Box::new(|_| Some(0))),
        log: Box::new(|l| eprintln!("{l}")),
        watch: Some(JobWatch { cancel: Arc::clone(&app.jobs.cancel), on_event: Box::new(on_event) }),
    };
    if first {
        for r in cron::recover(&mut runner) {
            let name = store.cron_job(&r.job_id).map_or_else(|| r.job_id.clone(), |j| j.name);
            if let Some(r) = store.cron_runs(Some(&r.job_id), 50).iter().find(|x| x.id == r.id) {
                app.event("job.done", run_view(r, &name, true));
            }
        }
    }
    for id in asked {
        if app.quitting() {
            return true;
        }
        if let Err(e) = cron::run_now(&mut runner, &id) {
            eprintln!("[app] {e}");
        }
    }
    let ready = key.is_ok() && !s.is_local();
    if ready && !app.quitting() {
        cron::tick(&mut runner);
    }
    drop(runner);
    if app.quitting() {
        return ready;
    }
    for text in shell_jobs::collect(&s) {
        app.event("background.done", json!({ "text": text }));
        cron::add_note(store, &text);
    }
    let last: f64 = store
        .db
        .query_row("SELECT COALESCE(MAX(updated), 0) FROM sessions WHERE origin = ''", [], |r| r.get(0))
        .unwrap_or(0.0);
    if let Some(r) = curator::maybe_run(&s, store, (now_secs() - last).max(0.0), now_secs()) {
        if r.has_work {
            app.event("notice", json!({ "kind": "curator", "text": r.text }));
        }
    }
    ready
}

fn run_view(r: &CronRun, name: &str, whole: bool) -> Value {
    let mut v = json!({
        "run": r.id, "job": r.job_id, "name": name, "status": r.status, "due_at": r.slot,
        "started_at": r.claimed, "finished_at": r.finished,
        "late_seconds": r.slot.map_or(0.0, |s| (r.claimed - s).max(0.0).round()),
        "session": r.session_id,
    });
    if whole {
        v["text"] = json!(r.output.as_deref().unwrap_or(""));
    }
    if let Some(e) = r.error.as_deref().filter(|e| !e.is_empty()) {
        v["error"] = AppError::from_text(e, "failed").json();
    }
    v
}

fn job_view(store: &Store, j: &CronJob) -> Value {
    let last = store.cron_runs(Some(&j.id), 1);
    json!({
        "id": j.id, "name": j.name, "prompt": j.prompt, "script": j.script,
        "schedule": j.schedule.get("display").and_then(Value::as_str).unwrap_or(""),
        "state": j.state,
        "next_at": if j.state == "scheduled" { j.next_run_at } else { None },
        "last": last.first().map(|r| run_view(r, &j.name, false)),
    })
}

pub fn handle(app: &Arc<App>, store: &Store, method: &str, p: &Value) -> Reply {
    let find = || -> Result<CronJob, AppError> {
        cron::resolve(store, params(p, "job")?).map_err(|e| AppError::not_found(e.0))
    };
    let wrong = |e: cron::CronError| AppError::bad(e.0);
    let changed = |j: CronJob| {
        app.jobs.poke();
        Ok(json!({ "job": job_view(store, &j) }))
    };
    match method {
        "job.list" => Ok(json!({
            "jobs": store.cron_jobs().iter().map(|j| job_view(store, j)).collect::<Vec<_>>()
        })),
        "job.pause" => changed(cron::pause(store, &find()?.id).map_err(wrong)?),
        "job.resume" => changed(cron::resume(store, &find()?.id).map_err(wrong)?),
        "job.remove" => changed(cron::remove(store, &find()?.id).map_err(wrong)?),
        "job.run" => {
            let j = find()?;
            if !j.no_agent {
                load_api_key(&app.settings()).map_err(|e| AppError::from_text(&e.0, "signed_out"))?;
            }
            let mut b = lock(&app.jobs.bench);
            if b.now.as_ref() == Some(&j.id) || b.asked.contains(&j.id) {
                return Err(AppError::new("busy", "That job is already running."));
            }
            b.asked.push_back(j.id.clone());
            drop(b);
            app.jobs.cond.notify_all();
            Ok(json!({ "job": j.id, "queued": true }))
        }
        "job.stop" => {
            let j = find()?;
            let mut b = lock(&app.jobs.bench);
            let queued = b.asked.len();
            b.asked.retain(|a| *a != j.id);
            let running = b.now.as_ref() == Some(&j.id);
            if running {
                app.jobs.cancel.store(true, Ordering::Relaxed);
            }
            Ok(json!({ "stopping": running || b.asked.len() != queued }))
        }
        "job.history" => {
            let one = maybe(p, "job").map(|_| find()).transpose()?;
            let names: std::collections::HashMap<String, String> =
                store.cron_jobs().into_iter().map(|j| (j.id, j.name)).collect();
            let runs: Vec<Value> = store
                .cron_runs(one.as_ref().map(|j| j.id.as_str()), count(p, "limit", 50, 500))
                .iter()
                .map(|r| run_view(r, names.get(&r.job_id).unwrap_or(&r.job_id), true))
                .collect();
            Ok(json!({ "runs": runs }))
        }
        "job.check" => {
            app.jobs.poke();
            Ok(json!({ "next_at": store.cron_next_due() }))
        }
        _ => Err(AppError::new("unsupported", format!("There is no method called '{method}'."))),
    }
}
