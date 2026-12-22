use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tempfile::TempDir;

pub const KEY: &str = "sk-test-0123456789abcdef";
const PATIENCE: Duration = Duration::from_secs(20);

/// One thing the mock server does with an answer that is being written.
#[derive(Clone)]
pub enum Bit {
    Say(String),
    Wait(u64),
    /// Drops the connection in the middle of the answer.
    Cut,
    /// Finishes the answer and lets the client believe the connection stays open, then hangs up
    /// after this many milliseconds.
    Keep(u64),
}

#[derive(Clone)]
pub enum Resp {
    Json(u16, Value),
    Head(u16, &'static str, String),
    Stream(Vec<Bit>),
}

pub struct Req {
    pub path: String,
    pub head: String,
    pub body: Value,
}

impl Req {
    /// The last thing the model was told, as text.
    pub fn last(&self) -> String {
        let m = self.body["messages"].as_array().and_then(|a| a.last()).cloned().unwrap_or(Value::Null);
        match &m["content"] {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        }
    }

    pub fn tool_results(&self) -> Vec<String> {
        self.body["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["role"] == "tool")
            .map(|m| m["content"].as_str().unwrap_or("").to_string())
            .collect()
    }
}

pub struct Mock {
    pub url: String,
    pub seen: Arc<Mutex<Vec<Req>>>,
}

impl Mock {
    /// `answer` gets each request and how many came before it.
    pub fn new(answer: impl Fn(&Req, usize) -> Resp + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen: Arc<Mutex<Vec<Req>>> = Arc::default();
        let log = Arc::clone(&seen);
        let answer = Arc::new(answer);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (log, answer) = (Arc::clone(&log), Arc::clone(&answer));
                thread::spawn(move || {
                    let _ = serve(stream, &log, &*answer);
                });
            }
        });
        Self { url, seen }
    }

    /// Answers with these, in order; the last one repeats.
    pub fn script(list: Vec<Resp>) -> Self {
        Self::new(move |_, n| list[n.min(list.len() - 1)].clone())
    }

}

fn serve(
    mut stream: TcpStream,
    log: &Mutex<Vec<Req>>,
    answer: &(dyn Fn(&Req, usize) -> Resp + Send + Sync),
) -> std::io::Result<()> {
    let mut r = BufReader::new(stream.try_clone()?);
    let mut head = String::new();
    loop {
        let mut line = String::new();
        if r.read_line(&mut line)? == 0 {
            return Ok(());
        }
        if line == "\r\n" {
            break;
        }
        head.push_str(&line);
    }
    let len = head
        .lines()
        .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0)))
        .unwrap_or(0usize);
    let mut raw = vec![0u8; len];
    r.read_exact(&mut raw)?;
    let mut first = head.split_whitespace();
    let req = Req {
        path: first.nth(1).unwrap_or("").to_string(),
        body: serde_json::from_slice(&raw).unwrap_or_else(|_| json!(String::from_utf8_lossy(&raw))),
        head,
    };
    let resp = {
        let mut seen = log.lock().unwrap();
        let resp = answer(&req, seen.len());
        seen.push(req);
        resp
    };
    match resp {
        Resp::Json(code, v) => {
            let body = v.to_string();
            write!(stream, "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
        }
        Resp::Head(code, extra, body) => {
            write!(stream, "HTTP/1.1 {code} X\r\n{extra}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
        }
        Resp::Stream(bits) => {
            let after = if bits.iter().any(|b| matches!(b, Bit::Keep(_))) { "keep-alive" } else { "close" };
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: {after}\r\n\r\n")?;
            for b in bits {
                match b {
                    Bit::Keep(ms) => {
                        write!(stream, "0\r\n\r\n")?;
                        stream.flush()?;
                        thread::sleep(Duration::from_millis(ms));
                        // Closing with the next request unread answers it with a reset.
                        return Ok(());
                    }
                    Bit::Say(s) => write!(stream, "{:x}\r\n{s}\r\n", s.len())?,
                    Bit::Wait(ms) => thread::sleep(Duration::from_millis(ms)),
                    Bit::Cut => return Ok(()),
                }
                stream.flush()?;
            }
            write!(stream, "0\r\n\r\n")
        }
    }
}

// ---- Answers the way models write them

fn chunk(delta: Value, finish: Value) -> Bit {
    let v = json!({ "id": "c", "object": "chat.completion.chunk", "choices": [{ "index": 0, "delta": delta, "finish_reason": finish }] });
    Bit::Say(format!("data: {v}\n\n"))
}

pub fn words(text: &str) -> Bit {
    chunk(json!({ "content": text }), Value::Null)
}

pub fn thought(text: &str) -> Bit {
    chunk(json!({ "reasoning_content": text }), Value::Null)
}

pub fn end(reason: &str) -> Vec<Bit> {
    let usage = json!({ "choices": [], "usage": { "prompt_tokens": 100, "completion_tokens": 7, "prompt_cache_hit_tokens": 60 } });
    vec![chunk(json!({}), json!(reason)), Bit::Say(format!("data: {usage}\n\ndata: [DONE]\n\n"))]
}

/// A streamed reply, one bit per piece.
pub fn say(pieces: &[&str]) -> Resp {
    let mut bits: Vec<Bit> = pieces.iter().map(|p| words(p)).collect();
    bits.extend(end("stop"));
    Resp::Stream(bits)
}

/// A streamed tool call whose arguments arrive in two halves.
pub fn call(calls: &[(&str, Value)]) -> Resp {
    let mut bits = Vec::new();
    for (i, (name, args)) in calls.iter().enumerate() {
        let args = args.to_string();
        let mut cut = args.len() / 2;
        while !args.is_char_boundary(cut) {
            cut += 1;
        }
        bits.push(chunk(
            json!({ "tool_calls": [{ "index": i, "id": format!("call_{i}_{:x}", rand::random::<u32>()), "type": "function",
                "function": { "name": name, "arguments": "" } }] }),
            Value::Null,
        ));
        for half in [&args[..cut], &args[cut..]] {
            bits.push(chunk(json!({ "tool_calls": [{ "index": i, "function": { "arguments": half } }] }), Value::Null));
        }
    }
    bits.extend(end("tool_calls"));
    Resp::Stream(bits)
}

pub fn shell(command: &str) -> Resp {
    call(&[("run_shell", json!({ "command": command, "purpose": "Because the test asks." }))])
}

// ---- A phone: its folders, and Chelus running in them

pub struct Phone {
    pub dir: TempDir,
}

impl Phone {
    pub fn new() -> Self {
        let dir = TempDir::new().unwrap();
        for d in ["home", "cfg", "data", "cache"] {
            fs::create_dir_all(dir.path().join(d)).unwrap();
        }
        Self { dir }
    }

    /// A phone that is set up to use `mock` with a key.
    pub fn with(mock: &Mock, more: &str) -> Self {
        let p = Self::new();
        let mut text = format!(
            "provider = \"openai\"\nbase_url = \"{}\"\nmodel = \"test-model\"\napi_key_file = \"openai.key\"\napi_key_env = \"\"\n{more}\n",
            mock.url
        );
        for quick in ["api_max_retries", "autorecover_cycles"] {
            if !more.contains(quick) {
                text.push_str(&format!("{quick} = 0\n"));
            }
        }
        p.config(&text);
        fs::write(p.path("cfg/openai.key"), KEY).unwrap();
        p
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    pub fn home(&self) -> String {
        self.path("home").to_string_lossy().into_owned()
    }

    pub fn config(&self, text: &str) {
        fs::write(self.path("cfg/config.toml"), text).unwrap();
    }

    pub fn db(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.path("data/history.sqlite3")).unwrap()
    }

    pub fn command(&self) -> Command {
        // CHELUS_TEST_PROGRAM="qemu-arm target/…/chelus" tries a build for another processor.
        let other = std::env::var("CHELUS_TEST_PROGRAM").unwrap_or_default();
        let mut words = other.split_whitespace();
        let mut c = Command::new(words.next().unwrap_or(env!("CARGO_BIN_EXE_chelus")));
        c.args(words);
        c.env_clear()
            .env("PATH", std::env::var("PATH").unwrap())
            .env("HOME", self.home())
            .env("CHELUS_CONFIG_DIR", self.path("cfg"))
            .env("CHELUS_DATA_DIR", self.path("data"))
            .env("CHELUS_CACHE_DIR", self.path("cache"))
            .current_dir(self.path("home"));
        c
    }

    /// Starts Chelus without saying hello.
    pub fn wake(&self, env: &[(&str, &str)]) -> Chelus {
        let mut c = self.command();
        c.arg("app").envs(env.iter().copied());
        Chelus::start(c)
    }

    pub fn hello(&self) -> Chelus {
        let mut c = self.wake(&[]);
        c.state = c.ok("hello", json!({ "protocol": 1, "app": "test", "folder": self.home() }));
        c
    }
}

pub struct Chelus {
    child: Child,
    input: Option<ChildStdin>,
    lines: Receiver<Value>,
    next: i64,
    /// Everything that arrived, in order.
    pub log: Vec<Value>,
    /// How much of the log `event` has looked past.
    mark: usize,
    /// What hello said.
    pub state: Value,
}

impl Chelus {
    fn start(mut c: Command) -> Self {
        let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, lines) = channel();
        thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                // Nothing but the protocol may ever be on the pipe.
                let v = serde_json::from_str(&line).unwrap_or_else(|_| json!({ "NOT PROTOCOL": line }));
                if tx.send(v).is_err() {
                    return;
                }
            }
        });
        Self { input: child.stdin.take(), child, lines, next: 0, log: Vec::new(), mark: 0, state: Value::Null }
    }

    pub fn raw(&mut self, line: &str) {
        let i = self.input.as_mut().unwrap();
        i.write_all(line.as_bytes()).unwrap();
        i.write_all(b"\n").unwrap();
        i.flush().unwrap();
    }

    /// Waits for one more line. False when nothing came in time.
    pub fn take(&mut self, wait: Duration) -> bool {
        match self.lines.recv_timeout(wait) {
            Ok(v) => {
                assert!(v.get("NOT PROTOCOL").is_none(), "stray output on the pipe: {v}");
                self.log.push(v);
                true
            }
            Err(_) => false,
        }
    }

    pub fn ask(&mut self, method: &str, params: Value) -> i64 {
        self.next += 1;
        let id = self.next;
        self.raw(&json!({ "id": id, "method": method, "params": params }).to_string());
        id
    }

    pub fn answer(&mut self, id: i64) -> Result<Value, Value> {
        let until = Instant::now() + PATIENCE;
        loop {
            if let Some(v) = self.log.iter().find(|v| v["id"] == id && v.get("event").is_none()) {
                return match v.get("error") {
                    Some(e) => Err(e.clone()),
                    None => Ok(v["result"].clone()),
                };
            }
            assert!(Instant::now() < until && self.take(PATIENCE), "no answer to {id}; log:\n{}", self.show());
        }
    }

    pub fn call(&mut self, method: &str, params: Value) -> Result<Value, Value> {
        let id = self.ask(method, params);
        self.answer(id)
    }

    pub fn ok(&mut self, method: &str, params: Value) -> Value {
        self.call(method, params).unwrap_or_else(|e| panic!("{method} failed: {e}"))
    }

    /// The error type a request fails with.
    pub fn fails(&mut self, method: &str, params: Value) -> String {
        match self.call(method, params) {
            Ok(v) => panic!("{method} should fail, but: {v}"),
            Err(e) => {
                assert!(e["message"].as_str().is_some_and(|m| !m.is_empty()), "no message: {e}");
                e["type"].as_str().unwrap().to_string()
            }
        }
    }

    /// The next event with this name after the last one looked at.
    pub fn event(&mut self, name: &str) -> Value {
        self.event_where(name, |_| true)
    }

    pub fn event_where(&mut self, name: &str, fits: impl Fn(&Value) -> bool) -> Value {
        let until = Instant::now() + PATIENCE;
        loop {
            while self.mark < self.log.len() {
                self.mark += 1;
                let v = &self.log[self.mark - 1];
                if v["event"] == name && fits(v) {
                    return v.clone();
                }
            }
            assert!(Instant::now() < until && self.take(PATIENCE), "no {name} event; log:\n{}", self.show());
        }
    }

    fn show(&self) -> String {
        self.log.iter().map(|v| format!("{v}\n")).collect()
    }

    pub fn events(&self, name: &str) -> Vec<Value> {
        self.log.iter().filter(|v| v["event"] == name).cloned().collect()
    }

    /// Keeps listening for a moment.
    pub fn listen(&mut self, ms: u64) {
        let until = Instant::now() + Duration::from_millis(ms);
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            self.take(left);
        }
    }

    pub fn session(&mut self) -> i64 {
        self.ok("chat.new", json!({}))["session"].as_i64().unwrap()
    }

    pub fn send(&mut self, session: i64, text: &str) -> String {
        self.ok("chat.send", json!({ "session": session, "text": text }))["turn"].as_str().unwrap().to_string()
    }

    /// Sends a message and waits for the turn to end well.
    pub fn talk(&mut self, session: i64, text: &str) -> Value {
        let turn = self.send(session, text);
        self.event_where("turn.done", |e| e["turn"] == turn.as_str())
    }

    /// The text as it was streamed, with resets applied.
    pub fn streamed(&self, turn: &str) -> String {
        let mut parts: Vec<(i64, String)> = Vec::new();
        for v in self.log.iter().filter(|v| v["turn"] == turn) {
            let p = v["part"].as_i64().unwrap_or(0);
            match v["event"].as_str() {
                Some("reply.delta") => {
                    let t = v["text"].as_str().unwrap();
                    match parts.last_mut() {
                        Some((n, s)) if *n == p => s.push_str(t),
                        _ => parts.push((p, t.to_string())),
                    }
                }
                Some("reply.reset") => parts.retain(|(n, _)| *n != p),
                _ => {}
            }
        }
        parts.into_iter().map(|(_, s)| s).collect::<Vec<_>>().join("|")
    }

    /// The app goes away without a word, as when Android ends it.
    pub fn kill(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// Closes the pipe and waits. Returns the exit code and what still came.
    pub fn close(mut self) -> (Option<i32>, Vec<Value>) {
        drop(self.input.take());
        let until = Instant::now() + PATIENCE;
        let code = loop {
            if let Some(st) = self.child.try_wait().unwrap() {
                break st.code();
            }
            assert!(Instant::now() < until, "Chelus didn't end");
            thread::sleep(Duration::from_millis(10));
        };
        while self.take(Duration::from_millis(100)) {}
        (code, std::mem::take(&mut self.log))
    }
}

impl Drop for Chelus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Checks every rule the protocol makes about turns, on a whole log.
pub fn check_order(log: &[Value]) {
    let ends = ["turn.done", "turn.stopped", "turn.failed"];
    let mut open: Vec<&str> = Vec::new();
    for v in log {
        let (Some(ev), Some(turn)) = (v["event"].as_str(), v["turn"].as_str()) else {
            continue;
        };
        if ev == "turn.start" {
            assert!(!open.contains(&turn), "{turn} started twice");
            open.push(turn);
        } else if ends.contains(&ev) {
            assert!(open.contains(&turn), "{turn} ended without running");
            open.retain(|t| *t != turn);
        } else if ev != "approval.closed" && ev != "notice" && v["by"] != "job" && v.get("job").is_none() && !v["step"].is_string() {
            assert!(open.contains(&turn), "{ev} outside its turn: {v}");
        }
    }
}
