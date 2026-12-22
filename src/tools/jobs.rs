use std::collections::{HashMap, HashSet};
use std::io::{self, Read};
use std::os::unix::io::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use regex::Regex;

use crate::config::Settings;
use crate::fs_util::{atomic_write_bytes, ensure_dir_0700, read_file_bounded};

pub const LIMIT_S: u64 = 1800;
pub const HEAD_BYTES: usize = 65_536;
pub const LOG_BYTES: usize = 262_144;
pub const SLACK_BYTES: usize = 32_768;
pub const KEEP_S: u64 = 7 * 86_400;
pub const KEEP_JOBS: usize = 30;
pub const MAX_RUNNING: usize = 3;
pub const NOTICE_LINES: usize = 15;
pub const NOTICE_CHARS: usize = 1200;

#[derive(Debug, Clone)]
pub struct JobError(pub String);

impl std::fmt::Display for JobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for JobError {}

pub fn jobs_dir(s: &Settings) -> PathBuf {
    s.data_dir.join("shell_jobs")
}

fn short(text: &str, max_chars: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = flat.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{}...", head.chars().take(max_chars.saturating_sub(3)).collect::<String>())
    } else {
        head
    }
}

pub fn pick_shell() -> &'static str {
    for cand in ["/data/data/com.termux/files/usr/bin/bash", "bash", "sh", "/system/bin/sh"] {
        if cand.starts_with('/') {
            if Path::new(cand).is_file() {
                return cand;
            }
        } else if which_exists(cand) {
            return cand;
        }
    }
    "sh"
}

fn which_exists(bin: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_var) {
        let p = dir.join(bin);
        if p.is_file() {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct JobMeta {
    pub id: String,
    pub command: String,
    #[serde(default)]
    pub purpose: String,
    pub cwd: String,
    pub started: f64,
    #[serde(default = "default_limit")]
    pub limit: u64,
    pub pid: Option<u32>,
    #[serde(default)]
    pub start_time: Option<u64>,
}

fn default_limit() -> u64 {
    LIMIT_S
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct JobDone {
    pub code: Option<i32>,
    pub reason: String,
    #[serde(default)]
    pub error: String,
    pub ended: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct JobStatus {
    pub meta: JobMeta,
    pub state: String, // "running" | "done"
    pub done: Option<JobDone>,
}

impl JobStatus {
    pub fn describe(&self) -> String {
        if self.state == "running" {
            let elapsed = (crate::store::now_secs() - self.meta.started).max(0.0) as u64;
            return format!("running ({elapsed}s so far)");
        }
        let Some(d) = &self.done else {
            return "ended".to_string();
        };
        match d.reason.as_str() {
            "exit" => {
                if let Some(c) = d.code {
                    format!("finished (exit code {c})")
                } else {
                    "finished".to_string()
                }
            }
            "timeout" => format!("stopped after {}s time limit", self.meta.limit),
            "killed" => "stopped".to_string(),
            "lost" => "ended without a result (device restarted or worker lost)".to_string(),
            _ => {
                if d.error.is_empty() {
                    format!("failed ({})", d.reason)
                } else {
                    format!("failed ({})", short(&d.error, 120))
                }
            }
        }
    }
}

fn is_valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 16 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn load_job_meta(path: &Path) -> Option<JobMeta> {
    let raw = read_file_bounded(path, 64 * 1024).ok()?;
    serde_json::from_slice(&raw).ok()
}

fn load_job_done(dir: &Path, id: &str) -> Option<JobDone> {
    let path = dir.join(format!("{id}.done"));
    let raw = read_file_bounded(&path, 16 * 1024).ok()?;
    serde_json::from_slice(&raw).ok()
}

fn status_from_meta(dir: &Path, meta: JobMeta, now: f64) -> JobStatus {
    if let Some(done) = load_job_done(dir, &meta.id) {
        return JobStatus {
            meta,
            state: "done".to_string(),
            done: Some(done),
        };
    }
    let lock_path = dir.join(format!("{}.lock", meta.id));
    let locked = crate::fs_util::FileLock::is_locked(&lock_path);
    let age = now - meta.started;
    let young = age < 30.0 && age >= -5.0;
    let alive = locked
        || (meta.pid.is_some_and(|p| crate::fs_util::pid_alive(p, meta.start_time))
            && age < (meta.limit + 300) as f64);
    if (young && meta.pid.is_none()) || alive {
        return JobStatus {
            meta,
            state: "running".to_string(),
            done: None,
        };
    }
    JobStatus {
        meta,
        state: "done".to_string(),
        done: Some(JobDone {
            code: None,
            reason: "lost".to_string(),
            error: String::new(),
            ended: None,
        }),
    }
}

/// O(N) directory scan of all jobs, sorted newest first.
pub fn all_jobs(s: &Settings) -> Vec<JobStatus> {
    let dir = jobs_dir(s);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let now = crate::store::now_secs();
    let mut out = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|e| e.to_str()) else {
            continue;
        };
        if !is_valid_id(stem) {
            continue;
        }
        if let Some(meta) = load_job_meta(&path) {
            out.push(status_from_meta(&dir, meta, now));
        }
    }
    out.sort_by(|a, b| {
        b.meta
            .started
            .partial_cmp(&a.meta.started)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

pub fn any_running(s: &Settings) -> bool {
    all_jobs(s).iter().any(|j| j.state == "running")
}

fn resolve_job(s: &Settings, reference: &str) -> Result<JobStatus, JobError> {
    let needle = reference.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return Err(JobError("missing job id".to_string()));
    }
    let matches: Vec<JobStatus> = all_jobs(s)
        .into_iter()
        .filter(|j| j.meta.id.starts_with(&needle))
        .collect();
    match matches.len() {
        0 => Err(JobError(format!("no background job matching '{reference}'"))),
        1 => Ok(matches.into_iter().next().unwrap()),
        _ => Err(JobError(format!(
            "'{reference}' matches multiple jobs: {}",
            matches
                .iter()
                .map(|j| j.meta.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

pub fn prune(s: &Settings) {
    let dir = jobs_dir(s);
    let now = crate::store::now_secs();
    let jobs = all_jobs(s);
    let mut finished_seen = 0usize;
    for j in jobs {
        if j.state != "done" {
            continue;
        }
        finished_seen += 1;
        let ended = j.done.as_ref().and_then(|d| d.ended).unwrap_or(j.meta.started);
        let too_old = now - ended > KEEP_S as f64;
        if finished_seen > KEEP_JOBS || too_old {
            for ext in ["json", "pid", "log", "done", "killed", "told", "lock"] {
                let _ = std::fs::remove_file(dir.join(format!("{}.{ext}", j.meta.id)));
            }
        }
    }
}

pub fn start(s: &Settings, command: &str, purpose: &str) -> Result<String, JobError> {
    let dir = jobs_dir(s);
    ensure_dir_0700(&dir).map_err(|e| JobError(format!("cannot create jobs dir: {e}")))?;
    prune(s);
    let running = all_jobs(s).iter().filter(|j| j.state == "running").count();
    if running >= MAX_RUNNING {
        return Err(JobError(format!(
            "already running {running} background jobs (max {MAX_RUNNING}). Check shell_jobs(action='list') or wait for one to finish."
        )));
    }
    let mut id_bytes = [0u8; 3];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut id_bytes);
    let id = hex::encode(id_bytes);
    let meta = JobMeta {
        id: id.clone(),
        command: command.to_string(),
        purpose: short(purpose, 300),
        cwd: s.workdir.clone(),
        started: crate::store::now_secs(),
        limit: LIMIT_S,
        pid: None,
        start_time: None,
    };
    let meta_path = dir.join(format!("{id}.json"));
    let meta_bytes = serde_json::to_vec(&meta).map_err(|e| JobError(e.to_string()))?;
    atomic_write_bytes(&meta_path, &meta_bytes, 0o600, false)
        .map_err(|e| JobError(format!("cannot write job metadata: {e}")))?;

    let exe = std::env::current_exe()
        .map_err(|e| JobError(format!("cannot locate chelus binary: {e}")))?;
    let mut cmd = Command::new(exe);
    cmd.args(["__job-worker", &dir.to_string_lossy(), &id])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            // Audit fix: remove phantom metadata file if spawn fails.
            let _ = std::fs::remove_file(&meta_path);
            return Err(JobError(format!("failed to start background worker: {e}")));
        }
    };
    let pid = child.id();
    let mut updated_meta = meta;
    updated_meta.pid = Some(pid);
    updated_meta.start_time = crate::fs_util::proc_start_time(pid);
    if let Ok(bytes) = serde_json::to_vec(&updated_meta) {
        let _ = atomic_write_bytes(&meta_path, &bytes, 0o600, false);
    }
    // Reap worker in background thread if this process stays alive (prevents zombies).
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(format!(
        "started background job {id} (limit {LIMIT_S}s). It runs detached and will send a message when it finishes. Do not poll it in a loop; use shell_jobs(action='log', id='{id}') if the owner asks for progress."
    ))
}

pub fn list(s: &Settings) -> String {
    let jobs = all_jobs(s);
    if jobs.is_empty() {
        return "No background jobs.".to_string();
    }
    jobs.into_iter()
        .take(10)
        .map(|j| {
            format!(
                "{}: {}: {}",
                j.meta.id,
                j.describe(),
                short(&j.meta.command, 80)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn read_log(s: &Settings, id: &str) -> String {
    let path = jobs_dir(s).join(format!("{id}.log"));
    let Ok(bytes) = read_file_bounded(&path, LOG_BYTES + SLACK_BYTES + 4096) else {
        return String::new();
    };
    String::from_utf8_lossy(&bytes).into_owned()
}

pub fn log(s: &Settings, reference: &str) -> Result<String, JobError> {
    let j = resolve_job(s, reference)?;
    let raw = read_log(s, &j.meta.id);
    let body = if raw.is_empty() {
        "(no output yet)".to_string()
    } else {
        crate::compaction::redact(&raw, true)
    };
    Ok(format!(
        "Job {}, {}.\nCommand: {}\nOutput:\n{body}",
        j.meta.id,
        j.describe(),
        short(&j.meta.command, 300)
    ))
}

pub fn kill(s: &Settings, reference: &str) -> Result<String, JobError> {
    let j = resolve_job(s, reference)?;
    if j.state != "running" {
        return Ok(format!("Job {} is already {}.", j.meta.id, j.describe()));
    }
    let dir = jobs_dir(s);
    let pid_path = dir.join(format!("{}.pid", j.meta.id));
    // Audit fix H3: verify .pid exists and parses cleanly BEFORE writing .killed marker.
    let pid_text = std::fs::read_to_string(&pid_path)
        .map_err(|_| JobError(format!("job {} is still starting; try again in a second", j.meta.id)))?;
    let pgid: i32 = pid_text
        .trim()
        .parse()
        .map_err(|_| JobError(format!("job {} has invalid pid metadata", j.meta.id)))?;
    if pgid <= 1 {
        return Err(JobError(format!("job {} has unsafe pgid", j.meta.id)));
    }
    let _ = atomic_write_bytes(&dir.join(format!("{}.killed", j.meta.id)), b"", 0o600, false);
    unsafe {
        let rc = libc::killpg(pgid, libc::SIGKILL);
        if rc != 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::ESRCH) {
                return Err(JobError(format!("could not stop job {}: {err}", j.meta.id)));
            }
        }
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if dir.join(format!("{}.done", j.meta.id)).exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let updated = resolve_job(s, &j.meta.id).unwrap_or(j);
    Ok(format!("Job {}: {}.", updated.meta.id, updated.describe()))
}

fn format_notice(s: &Settings, j: &JobStatus) -> String {
    let mut lines = vec![
        format!("[background job {}] {}.", j.meta.id, j.describe()),
        format!("Command: {}", short(&j.meta.command, 120)),
    ];
    if !j.meta.purpose.is_empty() {
        lines.push(format!("Why: {}", short(&j.meta.purpose, 200)));
    }
    let raw = read_log(s, &j.meta.id);
    if !raw.trim().is_empty() {
        let redacted = crate::compaction::redact(&raw, true);
        let tail_lines: Vec<&str> = redacted.lines().collect();
        let start = tail_lines.len().saturating_sub(NOTICE_LINES);
        let mut snippet = tail_lines[start..].join("\n");
        let chars: Vec<char> = snippet.chars().collect();
        if chars.len() > NOTICE_CHARS {
            snippet = format!(
                "...{}",
                chars[chars.len() - NOTICE_CHARS..].iter().collect::<String>()
            );
        }
        lines.push(format!("Last output:\n{snippet}"));
    }
    lines.join("\n")
}

fn claim_told(dir: &Path, id: &str) -> bool {
    let path = dir.join(format!("{id}.told"));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .is_ok()
}

pub fn collect(s: &Settings) -> Vec<String> {
    let dir = jobs_dir(s);
    let mut jobs = all_jobs(s);
    jobs.reverse(); // oldest first
    let mut out = Vec::new();
    for j in jobs {
        if j.state != "done" {
            continue;
        }
        if claim_told(&dir, &j.meta.id) {
            out.push(format_notice(s, &j));
        }
    }
    prune(s);
    out
}

pub fn notify<F, N, L>(s: &Settings, mut send: F, mut note: N, mut log: L)
where
    F: FnMut(&str) -> bool,
    N: FnMut(&str),
    L: FnMut(&str),
{
    for msg in collect(s) {
        if send(&msg) {
            note(&msg);
        } else {
            log("[jobs] could not deliver background job notice");
        }
    }
}

struct RingLog {
    path: PathBuf,
    head: Vec<u8>,
    tail: Vec<u8>,
    dropped: usize,
    dirty_since_flush: usize,
}

impl RingLog {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            head: Vec::new(),
            tail: Vec::new(),
            dropped: 0,
            dirty_since_flush: 0,
        }
    }

    fn push(&mut self, chunk: &[u8]) {
        if self.head.len() < HEAD_BYTES {
            let need = HEAD_BYTES - self.head.len();
            let take = need.min(chunk.len());
            self.head.extend_from_slice(&chunk[..take]);
            let rest = &chunk[take..];
            if !rest.is_empty() {
                self.tail.extend_from_slice(rest);
            }
        } else {
            self.tail.extend_from_slice(chunk);
        }
        self.dirty_since_flush += chunk.len();
        let keep = LOG_BYTES.saturating_sub(HEAD_BYTES);
        if self.tail.len() > keep + SLACK_BYTES {
            let cut = self.tail.len() - keep;
            self.tail.drain(..cut);
            self.dropped += cut;
            let _ = self.flush();
        } else if self.dirty_since_flush >= 16_384 {
            let _ = self.flush();
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.dirty_since_flush = 0;
        let mut buf = Vec::with_capacity(self.head.len() + self.tail.len() + 96);
        buf.extend_from_slice(&self.head);
        if self.dropped > 0 {
            buf.extend_from_slice(
                format!("\n[... {} bytes of output dropped here ...]\n", self.dropped).as_bytes(),
            );
        }
        buf.extend_from_slice(&self.tail);
        // Audit fix: atomic replace eliminates torn reads by concurrent `shell_jobs log`.
        atomic_write_bytes(&self.path, &buf, 0o600, false)
    }
}

struct WorkerGuard {
    done_path: PathBuf,
    child_pgid: Option<i32>,
    finished: bool,
}

impl Drop for WorkerGuard {
    fn drop(&mut self) {
        if let Some(pgid) = self.child_pgid {
            if pgid > 1 {
                unsafe {
                    libc::killpg(pgid, libc::SIGKILL);
                }
            }
        }
        if !self.finished {
            let done = JobDone {
                code: None,
                reason: "error".to_string(),
                error: "worker exited unexpectedly".to_string(),
                ended: Some(crate::store::now_secs()),
            };
            if let Ok(bytes) = serde_json::to_vec(&done) {
                let _ = atomic_write_bytes(&self.done_path, &bytes, 0o600, false);
            }
        }
    }
}

/// Entry point for the detached `chelus __job-worker <dir> <id>` process.
pub fn run_worker(dir_str: &str, id: &str) -> i32 {
    if !is_valid_id(id) {
        return 2;
    }
    let dir = Path::new(dir_str);
    let _lock = crate::fs_util::FileLock::acquire(&dir.join(format!("{id}.lock"))).ok();
    let meta_path = dir.join(format!("{id}.json"));
    let Some(meta) = load_job_meta(&meta_path) else {
        return 2;
    };
    let done_path = dir.join(format!("{id}.done"));
    let pid_path = dir.join(format!("{id}.pid"));
    let killed_path = dir.join(format!("{id}.killed"));
    let mut guard = WorkerGuard {
        done_path: done_path.clone(),
        child_pgid: None,
        finished: false,
    };

    let shell = pick_shell();
    let mut cmd = Command::new(shell);
    cmd.args(["-c", &meta.command])
        .current_dir(&meta.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child: Child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let done = JobDone {
                code: None,
                reason: "error".to_string(),
                error: e.to_string(),
                ended: Some(crate::store::now_secs()),
            };
            if let Ok(bytes) = serde_json::to_vec(&done) {
                let _ = atomic_write_bytes(&done_path, &bytes, 0o600, false);
            }
            guard.finished = true;
            return 1;
        }
    };
    let child_pid = child.id() as i32;
    guard.child_pgid = Some(child_pid);
    // Audit fix H3: atomic .pid write.
    let _ = atomic_write_bytes(&pid_path, child_pid.to_string().as_bytes(), 0o600, false);

    let mut log = RingLog::new(dir.join(format!("{id}.log")));
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    set_nonblocking(stdout.as_ref().map(|s| s.as_raw_fd()));
    set_nonblocking(stderr.as_ref().map(|s| s.as_raw_fd()));

    let deadline = Instant::now() + Duration::from_secs(meta.limit);
    let mut exited_at: Option<Instant> = None;
    let mut exit_code: Option<i32> = None;
    let mut reason = "exit".to_string();
    let mut error = String::new();
    let mut buf = [0u8; 8192];

    loop {
        let now = Instant::now();
        if now >= deadline && exited_at.is_none() {
            reason = "timeout".to_string();
            unsafe {
                libc::killpg(child_pid, libc::SIGKILL);
            }
            break;
        }
        if let Some(ex) = exited_at {
            if now.duration_since(ex) >= Duration::from_secs(2) {
                // Audit fix H3: kill lingering grandchildren holding pipes open.
                unsafe {
                    libc::killpg(child_pid, libc::SIGKILL);
                }
                break;
            }
        }

        let mut fds = Vec::new();
        if let Some(ref o) = stdout {
            fds.push(libc::pollfd {
                fd: o.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
        if let Some(ref e) = stderr {
            fds.push(libc::pollfd {
                fd: e.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
        if fds.is_empty() && exited_at.is_some() {
            break;
        }
        if !fds.is_empty() {
            unsafe {
                libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, 250);
            }
        } else {
            std::thread::sleep(Duration::from_millis(100));
        }
        drain_pipe(&mut stdout, &mut buf, &mut log);
        drain_pipe(&mut stderr, &mut buf, &mut log);

        if exited_at.is_none() {
            match child.try_wait() {
                Ok(Some(status)) => {
                    exit_code = status.code();
                    exited_at = Some(Instant::now());
                }
                Ok(None) => {}
                Err(e) => {
                    reason = "error".to_string();
                    error = e.to_string();
                    break;
                }
            }
        }
    }

    let _ = log.flush();
    // Ensure process group is dead and reaped.
    unsafe {
        libc::killpg(child_pid, libc::SIGKILL);
    }
    if exit_code.is_none() {
        if let Ok(st) = child.wait() {
            exit_code = st.code();
        }
    } else {
        let _ = child.wait();
    }
    guard.child_pgid = None;
    if reason == "exit" && killed_path.exists() {
        reason = "killed".to_string();
    }
    let done = JobDone {
        code: exit_code,
        reason,
        error,
        ended: Some(crate::store::now_secs()),
    };
    if let Ok(bytes) = serde_json::to_vec(&done) {
        let _ = atomic_write_bytes(&done_path, &bytes, 0o600, false);
    }
    guard.finished = true;
    0
}

fn set_nonblocking(fd: Option<i32>) {
    if let Some(fd) = fd {
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL, 0);
            if flags >= 0 {
                libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
            }
        }
    }
}

fn drain_pipe<R: Read>(pipe: &mut Option<R>, buf: &mut [u8], log: &mut RingLog) {
    let mut eof = false;
    if let Some(r) = pipe.as_mut() {
        loop {
            match r.read(buf) {
                Ok(0) => {
                    eof = true;
                    break;
                }
                Ok(n) => log.push(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(_) => {
                    eof = true;
                    break;
                }
            }
        }
    }
    if eof {
        *pipe = None;
    }
}

/// Suppress unused import warnings for shared helper types if not yet used.
#[allow(dead_code)]
fn _unused(_: Arc<HashMap<String, HashSet<String>>>, _: Option<Regex>) {}
