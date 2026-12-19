use std::fs::{self, OpenOptions};
use std::io::{self, IsTerminal, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use regex::Regex;

pub const RESET: &str = "\x1b[0m";
pub const HISTORY_LINES: usize = 1000;
pub const PREVIEW_SCAN: usize = 8000;

fn ansi_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?s)\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)?|\x1b.?").unwrap()
    })
}

fn control_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[\x00-\x08\x0b-\x1f\x7f-\x9f]").unwrap())
}

pub fn clean(text: &str) -> String {
    let no_ansi = ansi_re().replace_all(text, "");
    control_re().replace_all(&no_ansi, "").into_owned()
}

pub fn stdout_is_tty() -> bool {
    io::stdout().is_terminal()
}

pub fn stderr_is_tty() -> bool {
    io::stderr().is_terminal()
}

pub fn color_on(is_tty: bool) -> bool {
    if std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()) {
        return false;
    }
    if std::env::var("TERM").ok().as_deref() == Some("dumb") {
        return false;
    }
    is_tty
}

fn style_code(name: &str) -> Option<&'static str> {
    match name {
        "bold" => Some("1"),
        "dim" => Some("2"),
        "red" => Some("31"),
        "green" => Some("32"),
        "yellow" => Some("33"),
        "cyan" => Some("36"),
        _ => None,
    }
}

pub fn paint(is_tty: bool, text: &str, styles: &[&str]) -> String {
    if text.is_empty() || styles.is_empty() || !color_on(is_tty) {
        return text.to_string();
    }
    let codes: Vec<&str> = styles.iter().filter_map(|s| style_code(s)).collect();
    if codes.is_empty() {
        return text.to_string();
    }
    format!("\x1b[{}m{text}{RESET}", codes.join(";"))
}

pub fn columns(is_tty: bool) -> usize {
    if !is_tty {
        return 0;
    }
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::ioctl(libc::STDERR_FILENO, libc::TIOCGWINSZ, &mut ws) };
    let cols = if rc == 0 && ws.ws_col > 0 {
        ws.ws_col as usize
    } else {
        80
    };
    cols.saturating_sub(1).max(20)
}

pub fn wrap(text: &str, cols: usize, first: &str, rest: &str) -> String {
    let width = if cols > 0 { cols.max(20) } else { usize::MAX / 4 };
    let mut out = Vec::new();
    let mut fenced = false;
    let mut lead = first;
    static BULLET_RE: OnceLock<Regex> = OnceLock::new();
    let bullet_re = BULLET_RE.get_or_init(|| Regex::new(r"^(\s*(?:[-*+]|\d{1,3}[.)])\s+)").unwrap());

    for raw in text.split('\n') {
        let line = raw.trim_end();
        let body = line.trim_start();
        if body.starts_with("```") {
            fenced = !fenced;
            out.push(format!("{lead}{line}").trim_end().to_string());
            lead = rest;
            continue;
        }
        let bullet = bullet_re.find(line).map(|m| m.as_str().len());
        if fenced
            || body.is_empty()
            || (bullet.is_none()
                && (line.starts_with("    ") || line.starts_with('\t') || body.starts_with('|')))
        {
            out.push(format!("{lead}{line}").trim_end().to_string());
            lead = rest;
            continue;
        }
        let sub_indent = match bullet {
            Some(n) => format!("{rest}{}", " ".repeat(n)),
            None => rest.to_string(),
        };
        let mut cur = lead.to_string();
        let mut cur_len = cur.chars().count();
        let mut first_word = true;
        if let Some(n) = bullet {
            let prefix = &line[..n];
            cur.push_str(prefix);
            cur_len += prefix.chars().count();
        }
        let tail = match bullet {
            Some(n) => &line[n..],
            None => line,
        };
        for word in tail.split_whitespace() {
            let wlen = word.chars().count();
            if !first_word && cur_len + 1 + wlen > width {
                out.push(cur);
                cur = sub_indent.clone();
                cur_len = cur.chars().count();
                cur.push_str(word);
                cur_len += wlen;
            } else {
                if !first_word {
                    cur.push(' ');
                    cur_len += 1;
                }
                cur.push_str(word);
                cur_len += wlen;
            }
            first_word = false;
        }
        out.push(cur);
        lead = rest;
    }
    out.join("\n")
}

pub fn preview(output: &str, max_lines: usize, cols: usize) -> Vec<String> {
    let chars: Vec<char> = output.chars().collect();
    let truncated = chars.len() > PREVIEW_SCAN;
    let slice: String = chars.into_iter().take(PREVIEW_SCAN).collect();
    let cleaned = clean(&slice);
    let mut rows: Vec<String> = cleaned
        .split('\n')
        .skip(1)
        .map(|s| s.trim_end().to_string())
        .collect();
    while rows.first().is_some_and(String::is_empty) {
        rows.remove(0);
    }
    while rows.last().is_some_and(String::is_empty) {
        rows.pop();
    }
    let total = rows.len();
    let mut shown: Vec<String> = rows
        .into_iter()
        .take(max_lines)
        .map(|r| {
            if cols > 4 && r.chars().count() > cols {
                format!("{}...", r.chars().take(cols - 3).collect::<String>())
            } else {
                r
            }
        })
        .collect();
    if total > max_lines {
        shown.push(format!(
            "... {}{} more lines",
            total - max_lines,
            if truncated { "+" } else { "" }
        ));
    } else if truncated {
        shown.push("... more".to_string());
    }
    shown
}

pub fn load_history(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .map(|s| {
            let mut lines: Vec<String> = s.lines().map(str::to_string).collect();
            if lines.len() > HISTORY_LINES {
                lines.drain(..lines.len() - HISTORY_LINES);
            }
            lines
        })
        .unwrap_or_default()
}

pub fn append_history(path: &Path, line: &str) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{}", line.replace('\n', " "));
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
}

struct SpinState {
    stop: bool,
    paused: usize,
    shown: bool,
    label: String,
    began: Instant,
}

pub struct Spinner {
    shared: Arc<(Mutex<SpinState>, Condvar)>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl Default for Spinner {
    fn default() -> Self {
        Self::new()
    }
}

impl Spinner {
    pub fn new() -> Self {
        Self {
            shared: Arc::new((
                Mutex::new(SpinState {
                    stop: true,
                    paused: 0,
                    shown: false,
                    label: String::new(),
                    began: Instant::now(),
                }),
                Condvar::new(),
            )),
            handle: Mutex::new(None),
        }
    }

    pub fn start(&self, label: &str) {
        if !color_on(stderr_is_tty()) {
            return;
        }
        let mut handle = self.handle.lock().unwrap();
        if handle.is_some() {
            return;
        }
        {
            let mut st = self.shared.0.lock().unwrap();
            st.stop = false;
            st.label = label.to_string();
            st.began = Instant::now();
            Self::draw(&mut st);
        }
        let shared = Arc::clone(&self.shared);
        *handle = Some(thread::spawn(move || {
            let (lock, cvar) = &*shared;
            let interval = Duration::from_millis(200);
            loop {
                let mut st = lock.lock().unwrap();
                let res = cvar.wait_timeout(st, interval).unwrap();
                st = res.0;
                if st.stop {
                    break;
                }
                if st.paused == 0 {
                    Self::draw(&mut st);
                }
            }
        }));
    }

    pub fn stop(&self) {
        let handle = self.handle.lock().unwrap().take();
        if let Some(h) = handle {
            {
                let mut st = self.shared.0.lock().unwrap();
                st.stop = true;
                self.shared.1.notify_all();
            }
            let _ = h.join();
            let mut st = self.shared.0.lock().unwrap();
            Self::erase(&mut st);
        }
    }

    pub fn pause(&self) -> PauseGuard<'_> {
        let mut st = self.shared.0.lock().unwrap();
        st.paused += 1;
        Self::erase(&mut st);
        PauseGuard { spinner: self }
    }

    fn draw(st: &mut SpinState) {
        const FRAMES: &[u8] = b"|/-\\";
        let secs = st.began.elapsed().as_secs_f64();
        let idx = ((secs / 0.2) as usize) % FRAMES.len();
        let frame = FRAMES[idx] as char;
        let _ = write!(
            io::stderr(),
            "\r\x1b[K  {frame} {} {}s",
            st.label,
            secs as u64
        );
        let _ = io::stderr().flush();
        st.shown = true;
    }

    fn erase(st: &mut SpinState) {
        if st.shown {
            let _ = write!(io::stderr(), "\r\x1b[K");
            let _ = io::stderr().flush();
            st.shown = false;
        }
    }
}

pub struct PauseGuard<'a> {
    spinner: &'a Spinner,
}

impl Drop for PauseGuard<'_> {
    fn drop(&mut self) {
        let mut st = self.spinner.shared.0.lock().unwrap();
        st.paused = st.paused.saturating_sub(1);
    }
}
