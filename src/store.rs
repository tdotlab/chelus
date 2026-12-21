use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::fs_util::pid_alive;

pub const LEASE_TTL_S: f64 = 600.0;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS sessions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    created REAL NOT NULL,
    updated REAL NOT NULL,
    title TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    turn INTEGER NOT NULL,
    body TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS messages_session ON messages(session_id, id);
CREATE TABLE IF NOT EXISTS usage (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id INTEGER NOT NULL,
    ts REAL NOT NULL,
    prompt INTEGER NOT NULL DEFAULT 0,
    completion INTEGER NOT NULL DEFAULT 0,
    cache_hit INTEGER NOT NULL DEFAULT 0,
    cache_miss INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS skill_revisions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    ts REAL NOT NULL,
    skill TEXT NOT NULL,
    file TEXT NOT NULL,
    actor TEXT NOT NULL,
    action TEXT NOT NULL,
    before TEXT,
    after TEXT,
    undone INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS skill_revisions_skill ON skill_revisions(skill, id);
CREATE TABLE IF NOT EXISTS skill_pending (
    id TEXT PRIMARY KEY,
    ts REAL NOT NULL,
    session_id INTEGER,
    origin TEXT NOT NULL,
    skill TEXT NOT NULL,
    gist TEXT NOT NULL,
    payload TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS skill_grants (
    skill TEXT NOT NULL,
    session_id INTEGER NOT NULL,
    PRIMARY KEY (skill, session_id)
);
CREATE TABLE IF NOT EXISTS tool_grants (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    action_key TEXT NOT NULL,
    session_id INTEGER NOT NULL,
    tool TEXT NOT NULL,
    UNIQUE(action_key, session_id)
);
CREATE TABLE IF NOT EXISTS skill_usage (
    name TEXT PRIMARY KEY,
    created_by TEXT,
    created REAL,
    use_count INTEGER NOT NULL DEFAULT 0,
    view_count INTEGER NOT NULL DEFAULT 0,
    patch_count INTEGER NOT NULL DEFAULT 0,
    last_used REAL,
    last_viewed REAL,
    last_patched REAL,
    state TEXT NOT NULL DEFAULT 'active',
    pinned INTEGER NOT NULL DEFAULT 0,
    archived_at REAL
);
CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT
);
CREATE TABLE IF NOT EXISTS cron_jobs (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    prompt TEXT NOT NULL,
    schedule TEXT NOT NULL,
    repeat_times INTEGER,
    repeat_done INTEGER NOT NULL DEFAULT 0,
    catch_up INTEGER NOT NULL DEFAULT 1,
    state TEXT NOT NULL DEFAULT 'scheduled',
    next_run_at REAL,
    last_run_at REAL,
    last_status TEXT,
    last_error TEXT,
    failure_streak INTEGER NOT NULL DEFAULT 0,
    retries INTEGER NOT NULL DEFAULT 0,
    script TEXT,
    no_agent INTEGER NOT NULL DEFAULT 0,
    created REAL NOT NULL,
    finished_at REAL
);
CREATE TABLE IF NOT EXISTS cron_runs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    job_id TEXT NOT NULL,
    slot REAL,
    kind TEXT NOT NULL,
    status TEXT NOT NULL,
    pid INTEGER,
    claimed REAL NOT NULL,
    finished REAL,
    session_id INTEGER,
    error TEXT,
    delivery TEXT,
    output TEXT,
    UNIQUE (job_id, slot)
);
CREATE INDEX IF NOT EXISTS cron_runs_job ON cron_runs(job_id, id);
"#;

const MIGRATIONS: &[(&str, &[(&str, &str)])] = &[
    (
        "messages",
        &[
            ("active", "INTEGER NOT NULL DEFAULT 1"),
            ("ts", "REAL"),
            // 1 for a row that history summarizing copied from an earlier one.
            ("copied", "INTEGER NOT NULL DEFAULT 0"),
        ],
    ),
    (
        "sessions",
        &[
            ("lease_holder", "TEXT"),
            ("lease_expires", "REAL NOT NULL DEFAULT 0"),
            ("compact_retry_at", "REAL NOT NULL DEFAULT 0"),
            ("skills_index", "TEXT"),
            ("skills_noted", "TEXT NOT NULL DEFAULT ''"),
            ("review_steps", "INTEGER NOT NULL DEFAULT 0"),
            ("memory_snapshot", "TEXT"),
            ("memory_turns", "INTEGER NOT NULL DEFAULT 0"),
            ("guest", "INTEGER NOT NULL DEFAULT 0"),
            ("notes_shape", "TEXT"),
            ("origin", "TEXT NOT NULL DEFAULT ''"),
        ],
    ),
    (
        "cron_jobs",
        &[
            ("retries", "INTEGER NOT NULL DEFAULT 0"),
            ("script", "TEXT"),
            ("no_agent", "INTEGER NOT NULL DEFAULT 0"),
            ("regular_next_run_at", "REAL"),
        ],
    ),
    ("cron_runs", &[("start_time", "INTEGER")]),
];

pub fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

#[derive(Debug, Clone)]
pub struct SessionBusy(pub String);

impl fmt::Display for SessionBusy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for SessionBusy {}

#[derive(Debug, Clone)]
pub struct UsageTotals {
    pub calls: i64,
    pub prompt: i64,
    pub completion: i64,
    pub cache_hit: i64,
    pub cache_miss: i64,
}

#[derive(Debug, Clone)]
pub struct SkillRevision {
    pub id: i64,
    pub ts: f64,
    pub skill: String,
    pub file: String,
    pub actor: String,
    pub action: String,
    pub before: Option<String>,
    pub after: Option<String>,
    pub undone: i64,
}

#[derive(Debug, Clone)]
pub struct PendingRecord {
    pub id: String,
    pub ts: f64,
    pub session_id: Option<i64>,
    pub origin: String,
    pub skill: String,
    pub gist: String,
    pub payload: Value,
}

#[derive(Debug, Clone)]
pub struct ToolGrant {
    pub id: i64,
    pub session_id: i64,
    pub tool: String,
    pub action_key: String,
}

#[derive(Debug, Clone)]
pub struct SkillUsageRow {
    pub name: String,
    pub created_by: Option<String>,
    pub created: Option<f64>,
    pub use_count: i64,
    pub view_count: i64,
    pub patch_count: i64,
    pub last_used: Option<f64>,
    pub last_viewed: Option<f64>,
    pub last_patched: Option<f64>,
    pub state: String,
    pub pinned: i64,
    pub archived_at: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct CronJob {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub schedule: Value,
    pub repeat_times: Option<i64>,
    pub repeat_done: i64,
    pub catch_up: bool,
    pub state: String,
    pub next_run_at: Option<f64>,
    pub regular_next_run_at: Option<f64>,
    pub last_run_at: Option<f64>,
    pub last_status: Option<String>,
    pub last_error: Option<String>,
    pub failure_streak: i64,
    pub retries: i64,
    pub script: Option<String>,
    pub no_agent: bool,
    pub created: f64,
    pub finished_at: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct CronRun {
    pub id: i64,
    pub job_id: String,
    pub slot: Option<f64>,
    pub kind: String,
    pub status: String,
    pub pid: Option<i64>,
    pub start_time: Option<i64>,
    pub claimed: f64,
    pub finished: Option<f64>,
    pub session_id: Option<i64>,
    pub error: Option<String>,
    pub delivery: Option<String>,
    pub output: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SearchHit {
    pub id: i64,
    pub session_id: i64,
    pub role: String,
    pub text: String,
    pub snippet: String,
    pub ts: f64,
    pub rank: f64,
}

#[derive(Debug, Clone)]
pub struct SearchMsg {
    pub id: i64,
    pub role: String,
    pub text: String,
    pub ts: f64,
}

#[derive(Debug, Clone)]
pub struct SessionInfo {
    pub id: i64,
    pub created: f64,
    pub updated: f64,
    pub title: String,
    pub guest: bool,
}

#[derive(Debug, Clone)]
pub struct RecentSession {
    pub id: i64,
    pub created: f64,
    pub updated: f64,
    pub title: String,
    pub count: i64,
}

pub struct Store {
    pub path: PathBuf,
    pub db: Connection,
    pub fts: bool,
}

impl Store {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;",
        )?;
        db.execute_batch(SCHEMA)?;
        let mut store = Self {
            path: path.to_path_buf(),
            db,
            fts: false,
        };
        store.migrate()?;
        store.fts = store.init_fts();
        Ok(store)
    }

    pub fn is_locked_err(err: &rusqlite::Error) -> bool {
        match err {
            rusqlite::Error::SqliteFailure(e, _) => {
                matches!(
                    e.code,
                    rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                )
            }
            _ => false,
        }
    }

    fn migrate(&self) -> rusqlite::Result<()> {
        let tx = self.db.unchecked_transaction()?;
        for (table, cols) in MIGRATIONS {
            let mut stmt = tx.prepare(&format!("PRAGMA table_info({table})"))?;
            let existing: HashSet<String> = stmt
                .query_map([], |r| r.get::<_, String>(1))?
                .filter_map(Result::ok)
                .collect();
            for (name, decl) in *cols {
                if !existing.contains(*name) {
                    tx.execute(&format!("ALTER TABLE {table} ADD COLUMN {name} {decl}"), [])?;
                }
            }
        }
        tx.commit()
    }

    /// Audit fix: stream FTS5 backfill in batches so large histories don't spike RAM.
    fn init_fts(&self) -> bool {
        let existed: bool = self
            .db
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE name = 'messages_fts'",
                [],
                |_| Ok(true),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false);
        let res = self.db.execute(
            "CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING \
             fts5(text, tokenize = 'unicode61 remove_diacritics 2')",
            [],
        );
        if res.is_err() {
            return false;
        }
        if !existed {
            let _ = self.backfill_fts();
        }
        true
    }

    fn backfill_fts(&self) -> rusqlite::Result<()> {
        let mut seen: HashSet<(i64, String, String)> = HashSet::new();
        let mut last_id: i64 = 0;
        loop {
            let batch: Vec<(i64, i64, String)> = {
                let mut stmt = self.db.prepare(
                    "SELECT id, session_id, body FROM messages WHERE id > ? ORDER BY id LIMIT 500",
                )?;
                let rows = stmt
                    .query_map([last_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .filter_map(Result::ok)
                    .collect();
                rows
            };
            if batch.is_empty() {
                break;
            }
            let tx = self.db.unchecked_transaction()?;
            let mut ins = tx.prepare("INSERT INTO messages_fts (rowid, text) VALUES (?, ?)")?;
            for (mid, sid, body) in batch {
                last_id = mid;
                if let Ok(m) = serde_json::from_str::<Value>(&body) {
                    let text = search_text(&m);
                    if !text.is_empty() {
                        let role = m
                            .get("role")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        if seen.insert((sid, role, text.clone())) {
                            ins.execute(params![mid, text])?;
                        }
                    }
                }
            }
            drop(ins);
            tx.commit()?;
        }
        Ok(())
    }

    pub fn begin_immediate(&self) -> rusqlite::Result<()> {
        self.db.execute_batch("BEGIN IMMEDIATE")
    }

    pub fn commit(&self) -> rusqlite::Result<()> {
        self.db.execute_batch("COMMIT")
    }

    pub fn rollback(&self) {
        let _ = self.db.execute_batch("ROLLBACK");
    }

    // ---- sessions & messages ----

    pub fn new_session(&self) -> rusqlite::Result<i64> {
        let now = now_secs();
        self.db.execute(
            "INSERT INTO sessions (created, updated) VALUES (?, ?)",
            params![now, now],
        )?;
        Ok(self.db.last_insert_rowid())
    }

    pub fn latest_session(&self) -> Option<i64> {
        self.db
            .query_row(
                "SELECT id FROM sessions WHERE origin = '' ORDER BY updated DESC, id DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
    }

    pub fn session_exists(&self, session_id: i64) -> bool {
        self.db
            .query_row(
                "SELECT 1 FROM sessions WHERE id = ?",
                [session_id],
                |_| Ok(true),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false)
    }

    pub fn list_sessions(&self, limit: i64) -> Vec<(i64, f64, String, i64)> {
        let Ok(mut stmt) = self.db.prepare(
            "SELECT s.id, s.updated, s.title, COUNT(m.id)
             FROM sessions s LEFT JOIN messages m ON m.session_id = s.id AND m.active = 1
             GROUP BY s.id ORDER BY s.updated DESC, s.id DESC LIMIT ?",
        ) else {
            return Vec::new();
        };
        stmt.query_map([limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .map(|iter| iter.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    pub fn messages(&self, session_id: i64) -> rusqlite::Result<Vec<Value>> {
        let mut stmt = self.db.prepare(
            "SELECT body FROM messages WHERE session_id = ? AND active = 1 ORDER BY id",
        )?;
        let rows = stmt
            .query_map([session_id], |r| r.get::<_, String>(0))?
            .filter_map(Result::ok)
            .filter_map(|b| serde_json::from_str::<Value>(&b).ok())
            .collect();
        Ok(rows)
    }

    pub fn last_turn(&self, session_id: i64) -> rusqlite::Result<i64> {
        self.db.query_row(
            "SELECT COALESCE(MAX(turn), 0) FROM messages WHERE session_id = ?",
            [session_id],
            |r| r.get(0),
        )
    }

    pub fn append(&self, session_id: i64, turn: i64, rows: &[Value]) -> rusqlite::Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let now = now_secs();
        let tx = self.db.unchecked_transaction()?;
        let mut first_user = String::new();
        for m in rows {
            let storable = storable_msg(m);
            let body = serde_json::to_string(&storable).unwrap_or_else(|_| "{}".to_string());
            tx.execute(
                "INSERT INTO messages (session_id, turn, body, ts) VALUES (?, ?, ?, ?)",
                params![session_id, turn, body, now],
            )?;
            let rowid = tx.last_insert_rowid();
            let text = search_text(m);
            if self.fts && !text.is_empty() {
                tx.execute(
                    "INSERT INTO messages_fts (rowid, text) VALUES (?, ?)",
                    params![rowid, text],
                )?;
            }
            if first_user.is_empty() && m.get("role").and_then(Value::as_str) == Some("user") {
                if let Some(c) = m.get("content").and_then(Value::as_str) {
                    first_user = c.chars().take(60).collect();
                }
            }
        }
        tx.execute(
            "UPDATE sessions SET updated = ?, title = CASE WHEN title = '' THEN ? ELSE title END WHERE id = ?",
            params![now_secs(), first_user, session_id],
        )?;
        tx.commit()
    }

    pub fn append_turn(&self, session_id: i64, rows: &[Value]) -> rusqlite::Result<()> {
        let next = self.last_turn(session_id)? + 1;
        self.append(session_id, next, rows)
    }

    pub fn replace_active(&self, session_id: i64, rows: &[Value]) -> rusqlite::Result<()> {
        let turn = self.last_turn(session_id)?;
        let tx = self.db.unchecked_transaction()?;
        tx.execute(
            "UPDATE messages SET active = 0 WHERE session_id = ? AND active = 1",
            [session_id],
        )?;
        let mut ins = tx.prepare(
            "INSERT INTO messages (session_id, turn, body, ts, copied) VALUES (?, ?, ?, ?, 1)",
        )?;
        let now = now_secs();
        for m in rows {
            let body = serde_json::to_string(&storable_msg(m)).unwrap_or_else(|_| "{}".to_string());
            ins.execute(params![session_id, turn, body, now])?;
        }
        drop(ins);
        tx.commit()
    }

    /// A conversation as it was lived: every message once, with its turn and time, also after the
    /// history was summarized for the model.
    pub fn transcript(&self, session_id: i64) -> Vec<(i64, Value, Option<f64>)> {
        let copies = |cond: &str| -> i64 {
            self.db
                .query_row(
                    &format!("SELECT COUNT(*) FROM messages WHERE session_id = ? AND {cond}"),
                    [session_id],
                    |r| r.get(0),
                )
                .unwrap_or(0)
        };
        // Histories summarized before `copied` existed can only be shown as the model sees them.
        let keep = if copies("active = 0") > 0 && copies("copied = 1") == 0 {
            "active = 1"
        } else {
            "copied = 0"
        };
        let Ok(mut stmt) = self.db.prepare(&format!(
            "SELECT turn, body, ts FROM messages WHERE session_id = ? AND {keep} ORDER BY id"
        )) else {
            return Vec::new();
        };
        stmt.query_map([session_id], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<f64>>(2)?))
        })
        .map(|it| {
            it.filter_map(Result::ok)
                .filter_map(|(t, b, ts)| Some((t, serde_json::from_str(&b).ok()?, ts)))
                .collect()
        })
        .unwrap_or_default()
    }

    /// Deletes a conversation for good, its search index rows included.
    pub fn delete_session(&self, session_id: i64) -> rusqlite::Result<bool> {
        let tx = self.db.unchecked_transaction()?;
        if self.fts {
            tx.execute(
                "DELETE FROM messages_fts WHERE rowid IN (SELECT id FROM messages WHERE session_id = ?)",
                [session_id],
            )?;
        }
        for table in ["messages", "usage", "skill_grants", "tool_grants"] {
            tx.execute(&format!("DELETE FROM {table} WHERE session_id = ?"), [session_id])?;
        }
        let n = tx.execute("DELETE FROM sessions WHERE id = ?", [session_id])?;
        tx.commit()?;
        Ok(n == 1)
    }

    pub fn archived_count(&self, session_id: i64) -> i64 {
        self.db
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE session_id = ? AND active = 0",
                [session_id],
                |r| r.get(0),
            )
            .unwrap_or(0)
    }

    // ---- compaction cooldown ----

    pub fn compact_retry_at(&self, session_id: i64) -> f64 {
        self.db
            .query_row(
                "SELECT compact_retry_at FROM sessions WHERE id = ?",
                [session_id],
                |r| r.get::<_, f64>(0),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(0.0)
    }

    pub fn set_compact_retry_at(&self, session_id: i64, when: f64) -> rusqlite::Result<()> {
        self.db.execute(
            "UPDATE sessions SET compact_retry_at = ? WHERE id = ?",
            params![when, session_id],
        )?;
        Ok(())
    }

    // ---- turn lease ----

    pub fn acquire_lease(&self, session_id: i64, holder: &str, ttl: f64) -> Result<(), SessionBusy> {
        let now = now_secs();
        let updated = self
            .db
            .execute(
                "UPDATE sessions SET lease_holder = ?, lease_expires = ?
                 WHERE id = ? AND (lease_holder IS NULL OR lease_holder = ?)",
                params![holder, now + ttl, session_id, holder],
            )
            .map_err(|e| SessionBusy(format!("database error acquiring lease: {e}")))?;
        if updated == 1 {
            return Ok(());
        }
        let row: Option<(Option<String>, f64)> = self
            .db
            .query_row(
                "SELECT lease_holder, lease_expires FROM sessions WHERE id = ?",
                [session_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| SessionBusy(format!("database error reading lease: {e}")))?;
        let Some((other_opt, expires)) = row else {
            return Err(SessionBusy(format!("no conversation #{session_id}")));
        };
        let other = other_opt.unwrap_or_default();
        let pid = holder_pid(&other);
        let dead = pid.is_some_and(|p| !pid_alive(p, None)) || (pid.is_none() && expires < now);
        if dead {
            let reclaimed = self
                .db
                .execute(
                    "UPDATE sessions SET lease_holder = ?, lease_expires = ?
                     WHERE id = ? AND lease_holder = ? AND lease_expires = ?",
                    params![holder, now + ttl, session_id, other, expires],
                )
                .unwrap_or(0);
            if reclaimed == 1 {
                return Ok(());
            }
        }
        Err(SessionBusy(format!(
            "conversation #{session_id} is busy with a turn in another Chelus process ({other}); \
             wait, stop that process, or start a new conversation"
        )))
    }

    pub fn renew_lease(&self, session_id: i64, holder: &str, ttl: f64) -> Result<(), SessionBusy> {
        let updated = self
            .db
            .execute(
                "UPDATE sessions SET lease_expires = ? WHERE id = ? AND lease_holder = ?",
                params![now_secs() + ttl, session_id, holder],
            )
            .map_err(|e| {
                SessionBusy(format!(
                    "could not verify turn ownership; stopping this turn: {e}"
                ))
            })?;
        if updated != 1 {
            return Err(SessionBusy(format!(
                "conversation #{session_id} lost turn ownership; no further actions were run"
            )));
        }
        Ok(())
    }

    pub fn release_lease(&self, session_id: i64, holder: &str) {
        let _ = self.db.execute(
            "UPDATE sessions SET lease_holder = NULL, lease_expires = 0 WHERE id = ? AND lease_holder = ?",
            params![session_id, holder],
        );
    }

    // ---- usage ----

    pub fn log_usage(&self, session_id: i64, usage: &Value) -> rusqlite::Result<()> {
        let num = |k: &str| -> i64 {
            usage
                .get(k)
                .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
                .unwrap_or(0)
        };
        self.db.execute(
            "INSERT INTO usage (session_id, ts, prompt, completion, cache_hit, cache_miss)
             VALUES (?, ?, ?, ?, ?, ?)",
            params![
                session_id,
                now_secs(),
                num("prompt_tokens"),
                num("completion_tokens"),
                num("prompt_cache_hit_tokens"),
                num("prompt_cache_miss_tokens"),
            ],
        )?;
        Ok(())
    }

    pub fn usage_totals(&self, session_id: Option<i64>) -> UsageTotals {
        let row = match session_id {
            None => self.db.query_row(
                "SELECT COUNT(*), COALESCE(SUM(prompt),0), COALESCE(SUM(completion),0), \
                 COALESCE(SUM(cache_hit),0), COALESCE(SUM(cache_miss),0) FROM usage",
                [],
                |r| {
                    Ok(UsageTotals {
                        calls: r.get(0)?,
                        prompt: r.get(1)?,
                        completion: r.get(2)?,
                        cache_hit: r.get(3)?,
                        cache_miss: r.get(4)?,
                    })
                },
            ),
            Some(sid) => self.db.query_row(
                "SELECT COUNT(*), COALESCE(SUM(prompt),0), COALESCE(SUM(completion),0), \
                 COALESCE(SUM(cache_hit),0), COALESCE(SUM(cache_miss),0) FROM usage WHERE session_id = ?",
                [sid],
                |r| {
                    Ok(UsageTotals {
                        calls: r.get(0)?,
                        prompt: r.get(1)?,
                        completion: r.get(2)?,
                        cache_hit: r.get(3)?,
                        cache_miss: r.get(4)?,
                    })
                },
            ),
        };
        row.unwrap_or(UsageTotals {
            calls: 0,
            prompt: 0,
            completion: 0,
            cache_hit: 0,
            cache_miss: 0,
        })
    }

    // ---- session fields ----

    fn allowed_session_col(col: &str) -> bool {
        matches!(
            col,
            "skills_index"
                | "skills_noted"
                | "review_steps"
                | "memory_snapshot"
                | "memory_turns"
                | "guest"
                | "origin"
                | "title"
                | "notes_shape"
        )
    }

    pub fn session_str(&self, session_id: i64, col: &str) -> Option<String> {
        assert!(Self::allowed_session_col(col));
        self.db
            .query_row(
                &format!("SELECT {col} FROM sessions WHERE id = ?"),
                [session_id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()
            .ok()
            .flatten()
            .flatten()
    }

    pub fn session_i64(&self, session_id: i64, col: &str) -> i64 {
        assert!(Self::allowed_session_col(col));
        self.db
            .query_row(
                &format!("SELECT {col} FROM sessions WHERE id = ?"),
                [session_id],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()
            .ok()
            .flatten()
            .flatten()
            .unwrap_or(0)
    }

    pub fn set_session_str(&self, session_id: i64, col: &str, val: &str) -> rusqlite::Result<()> {
        assert!(Self::allowed_session_col(col));
        self.db.execute(
            &format!("UPDATE sessions SET {col} = ? WHERE id = ?"),
            params![val, session_id],
        )?;
        Ok(())
    }

    pub fn set_session_i64(&self, session_id: i64, col: &str, val: i64) -> rusqlite::Result<()> {
        assert!(Self::allowed_session_col(col));
        self.db.execute(
            &format!("UPDATE sessions SET {col} = ? WHERE id = ?"),
            params![val, session_id],
        )?;
        Ok(())
    }

    // ---- session search (Audit fixes: SQL grouping/sort + bounded reads) ----

    pub fn search(
        &self,
        query: &str,
        exclude: &[i64],
        after: Option<f64>,
        before: Option<f64>,
        sort: &str,
        limit: usize,
    ) -> rusqlite::Result<Vec<SearchHit>> {
        let mut conds = vec!["messages_fts MATCH ?".to_string(), "s.guest = 0".to_string()];
        let mut args: Vec<rusqlite::types::Value> = vec![query.to_string().into()];
        if !exclude.is_empty() {
            let ph = vec!["?"; exclude.len()].join(", ");
            conds.push(format!("m.session_id NOT IN ({ph})"));
            for id in exclude {
                args.push((*id).into());
            }
        }
        if let Some(a) = after {
            conds.push("COALESCE(m.ts, s.created) >= ?".to_string());
            args.push(a.into());
        }
        if let Some(b) = before {
            conds.push("COALESCE(m.ts, s.created) < ?".to_string());
            args.push(b.into());
        }
        let order = match sort {
            "newest" => "COALESCE(m.ts, s.created) DESC, bm25(messages_fts) ASC",
            "oldest" => "COALESCE(m.ts, s.created) ASC, bm25(messages_fts) ASC",
            _ => "bm25(messages_fts) ASC",
        };
        let sql = format!(
            "SELECT messages_fts.rowid, m.session_id, m.body, messages_fts.text,
                    snippet(messages_fts, 0, '>>', '<<', '...', 24),
                    COALESCE(m.ts, s.created), bm25(messages_fts)
             FROM messages_fts
             JOIN messages m ON m.id = messages_fts.rowid
             JOIN sessions s ON s.id = m.session_id
             WHERE {}
             ORDER BY {order}
             LIMIT ?",
            conds.join(" AND ")
        );
        args.push((limit as i64).into());
        let mut stmt = self.db.prepare(&sql)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(args), |r| {
                let body: String = r.get(2)?;
                let role = serde_json::from_str::<Value>(&body)
                    .ok()
                    .and_then(|v| v.get("role").and_then(Value::as_str).map(str::to_string))
                    .unwrap_or_default();
                Ok(SearchHit {
                    id: r.get(0)?,
                    session_id: r.get(1)?,
                    role,
                    text: r.get(3)?,
                    snippet: r.get(4)?,
                    ts: r.get(5)?,
                    rank: r.get(6)?,
                })
            })?
            .filter_map(Result::ok)
            .collect();
        Ok(rows)
    }

    pub fn searchable_window(
        &self,
        session_id: i64,
        anchor_id: i64,
        radius: i64,
    ) -> rusqlite::Result<(Vec<SearchMsg>, bool, bool)> {
        let before: Vec<SearchMsg> = {
            let mut stmt = self.db.prepare(
                "SELECT m.id, m.body, messages_fts.text, COALESCE(m.ts, s.created)
                 FROM messages m JOIN messages_fts ON messages_fts.rowid = m.id
                 JOIN sessions s ON s.id = m.session_id
                 WHERE m.session_id = ? AND m.id <= ?
                 ORDER BY m.id DESC LIMIT ?",
            )?;
            let mut rows: Vec<SearchMsg> = stmt
                .query_map(params![session_id, anchor_id, radius + 2], map_search_msg)?
                .filter_map(Result::ok)
                .collect();
            rows.reverse();
            rows
        };
        let has_earlier = before.len() > (radius as usize + 1);
        let mut out: Vec<SearchMsg> = if has_earlier {
            before.into_iter().skip(1).collect()
        } else {
            before
        };
        let after: Vec<SearchMsg> = {
            let mut stmt = self.db.prepare(
                "SELECT m.id, m.body, messages_fts.text, COALESCE(m.ts, s.created)
                 FROM messages m JOIN messages_fts ON messages_fts.rowid = m.id
                 JOIN sessions s ON s.id = m.session_id
                 WHERE m.session_id = ? AND m.id > ?
                 ORDER BY m.id ASC LIMIT ?",
            )?;
            let rows = stmt
                .query_map(params![session_id, anchor_id, radius + 1], map_search_msg)?
                .filter_map(Result::ok)
                .collect();
            rows
        };
        let has_later = after.len() > (radius as usize);
        out.extend(after.into_iter().take(radius as usize));
        Ok((out, has_earlier, has_later))
    }

    pub fn searchable_head_tail(
        &self,
        session_id: i64,
        head: i64,
        tail: i64,
    ) -> rusqlite::Result<(i64, Vec<SearchMsg>, Vec<SearchMsg>)> {
        let total: i64 = self.db.query_row(
            "SELECT COUNT(*) FROM messages m JOIN messages_fts ON messages_fts.rowid = m.id WHERE m.session_id = ?",
            [session_id],
            |r| r.get(0),
        )?;
        if total <= head + tail {
            let mut stmt = self.db.prepare(
                "SELECT m.id, m.body, messages_fts.text, COALESCE(m.ts, s.created)
                 FROM messages m JOIN messages_fts ON messages_fts.rowid = m.id
                 JOIN sessions s ON s.id = m.session_id
                 WHERE m.session_id = ? ORDER BY m.id ASC",
            )?;
            let all = stmt
                .query_map([session_id], map_search_msg)?
                .filter_map(Result::ok)
                .collect();
            return Ok((total, all, Vec::new()));
        }
        let h: Vec<SearchMsg> = {
            let mut stmt = self.db.prepare(
                "SELECT m.id, m.body, messages_fts.text, COALESCE(m.ts, s.created)
                 FROM messages m JOIN messages_fts ON messages_fts.rowid = m.id
                 JOIN sessions s ON s.id = m.session_id
                 WHERE m.session_id = ? ORDER BY m.id ASC LIMIT ?",
            )?;
            let rows = stmt
                .query_map(params![session_id, head], map_search_msg)?
                .filter_map(Result::ok)
                .collect();
            rows
        };
        let t: Vec<SearchMsg> = {
            let mut stmt = self.db.prepare(
                "SELECT m.id, m.body, messages_fts.text, COALESCE(m.ts, s.created)
                 FROM messages m JOIN messages_fts ON messages_fts.rowid = m.id
                 JOIN sessions s ON s.id = m.session_id
                 WHERE m.session_id = ? ORDER BY m.id DESC LIMIT ?",
            )?;
            let mut v: Vec<SearchMsg> = stmt
                .query_map(params![session_id, tail], map_search_msg)?
                .filter_map(Result::ok)
                .collect();
            v.reverse();
            v
        };
        Ok((total, h, t))
    }

    pub fn nearest_searchable_id(&self, session_id: i64, anchor_id: i64) -> Option<i64> {
        self.db
            .query_row(
                "SELECT m.id FROM messages m JOIN messages_fts ON messages_fts.rowid = m.id
                 WHERE m.session_id = ? ORDER BY ABS(m.id - ?) ASC LIMIT 1",
                params![session_id, anchor_id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
    }

    pub fn session_info(&self, session_id: i64) -> Option<SessionInfo> {
        self.db
            .query_row(
                "SELECT id, created, updated, title, guest FROM sessions WHERE id = ?",
                [session_id],
                |r| {
                    Ok(SessionInfo {
                        id: r.get(0)?,
                        created: r.get(1)?,
                        updated: r.get(2)?,
                        title: r.get(3)?,
                        guest: r.get::<_, i64>(4)? != 0,
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
    }

    pub fn recent_sessions(&self, exclude: &[i64], limit: usize) -> Vec<RecentSession> {
        let mut sql = "SELECT s.id, s.created, s.updated, s.title, COUNT(m.id)
                       FROM sessions s LEFT JOIN messages m ON m.session_id = s.id AND m.active = 1
                       WHERE s.guest = 0"
            .to_string();
        let mut args: Vec<rusqlite::types::Value> = Vec::new();
        if !exclude.is_empty() {
            let ph = vec!["?"; exclude.len()].join(", ");
            sql.push_str(&format!(" AND s.id NOT IN ({ph})"));
            for id in exclude {
                args.push((*id).into());
            }
        }
        sql.push_str(" GROUP BY s.id ORDER BY s.updated DESC, s.id DESC LIMIT ?");
        args.push((limit as i64).into());
        let Ok(mut stmt) = self.db.prepare(&sql) else {
            return Vec::new();
        };
        stmt.query_map(rusqlite::params_from_iter(args), |r| {
            Ok(RecentSession {
                id: r.get(0)?,
                created: r.get(1)?,
                updated: r.get(2)?,
                title: r.get(3)?,
                count: r.get(4)?,
            })
        })
        .map(|it| it.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    // ---- skill revisions ----

    pub fn add_revision(
        &self,
        skill: &str,
        file: &str,
        actor: &str,
        action: &str,
        before: Option<&str>,
        after: Option<&str>,
    ) -> rusqlite::Result<i64> {
        self.db.execute(
            "INSERT INTO skill_revisions (ts, skill, file, actor, action, before, after)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
            params![now_secs(), skill, file, actor, action, before, after],
        )?;
        Ok(self.db.last_insert_rowid())
    }

    pub fn last_revision(&self, skill: &str) -> Option<SkillRevision> {
        self.db
            .query_row(
                "SELECT id, ts, skill, file, actor, action, before, after, undone
                 FROM skill_revisions WHERE skill = ? AND undone = 0 ORDER BY id DESC LIMIT 1",
                [skill],
                |r| {
                    Ok(SkillRevision {
                        id: r.get(0)?,
                        ts: r.get(1)?,
                        skill: r.get(2)?,
                        file: r.get(3)?,
                        actor: r.get(4)?,
                        action: r.get(5)?,
                        before: r.get(6)?,
                        after: r.get(7)?,
                        undone: r.get(8)?,
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
    }

    pub fn mark_undone(&self, rev_id: i64) -> rusqlite::Result<()> {
        self.db.execute(
            "UPDATE skill_revisions SET undone = 1 WHERE id = ?",
            [rev_id],
        )?;
        Ok(())
    }

    pub fn revisions(&self, skill: Option<&str>, limit: i64) -> Vec<SkillRevision> {
        let sql = if skill.is_some() {
            "SELECT id, ts, skill, file, actor, action, before, after, undone
             FROM skill_revisions WHERE skill = ? ORDER BY id DESC LIMIT ?"
        } else {
            "SELECT id, ts, skill, file, actor, action, before, after, undone
             FROM skill_revisions ORDER BY id DESC LIMIT ?"
        };
        let Ok(mut stmt) = self.db.prepare(sql) else {
            return Vec::new();
        };
        let mapper = |r: &rusqlite::Row<'_>| {
            Ok(SkillRevision {
                id: r.get(0)?,
                ts: r.get(1)?,
                skill: r.get(2)?,
                file: r.get(3)?,
                actor: r.get(4)?,
                action: r.get(5)?,
                before: r.get(6)?,
                after: r.get(7)?,
                undone: r.get(8)?,
            })
        };
        let rows = match skill {
            Some(s) => stmt.query_map(params![s, limit], mapper),
            None => stmt.query_map([limit], mapper),
        };
        rows.map(|it| it.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    // ---- pending changes ----

    pub fn add_pending(
        &self,
        pid: &str,
        session_id: Option<i64>,
        origin: &str,
        skill: &str,
        gist: &str,
        payload: &Value,
    ) -> rusqlite::Result<()> {
        let body = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_string());
        self.db.execute(
            "INSERT INTO skill_pending (id, ts, session_id, origin, skill, gist, payload)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
            params![pid, now_secs(), session_id, origin, skill, gist, body],
        )?;
        Ok(())
    }

    pub fn pending(&self) -> Vec<PendingRecord> {
        let Ok(mut stmt) = self.db.prepare(
            "SELECT id, ts, session_id, origin, skill, gist, payload FROM skill_pending ORDER BY ts",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], map_pending)
            .map(|it| it.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    /// Audit fix: direct primary-key lookup instead of scanning & JSON-decoding all rows.
    pub fn get_pending(&self, pid: &str) -> Option<PendingRecord> {
        self.db
            .query_row(
                "SELECT id, ts, session_id, origin, skill, gist, payload FROM skill_pending WHERE id = ?",
                [pid],
                map_pending,
            )
            .optional()
            .ok()
            .flatten()
    }

    pub fn drop_pending(&self, pid: &str) -> bool {
        self.db
            .execute("DELETE FROM skill_pending WHERE id = ?", [pid])
            .map(|n| n == 1)
            .unwrap_or(false)
    }

    // ---- ordinary tool grants ----

    pub fn grant_tool(&self, action_key: &str, session_id: i64, tool: &str) -> rusqlite::Result<()> {
        self.db.execute(
            "INSERT OR IGNORE INTO tool_grants (action_key, session_id, tool) VALUES (?, ?, ?)",
            params![action_key, session_id, tool],
        )?;
        Ok(())
    }

    pub fn tool_granted(&self, action_key: &str, session_id: i64) -> bool {
        self.db
            .query_row(
                "SELECT 1 FROM tool_grants WHERE (action_key = ? AND session_id = 0)
                 OR (action_key = '*' AND session_id = ?)",
                params![action_key, session_id],
                |_| Ok(true),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false)
    }

    pub fn tool_grants(&self) -> Vec<ToolGrant> {
        let Ok(mut stmt) = self
            .db
            .prepare("SELECT id, session_id, tool, action_key FROM tool_grants ORDER BY id")
        else {
            return Vec::new();
        };
        stmt.query_map([], |r| {
            Ok(ToolGrant {
                id: r.get(0)?,
                session_id: r.get(1)?,
                tool: r.get(2)?,
                action_key: r.get(3)?,
            })
        })
        .map(|it| it.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    pub fn revoke_tool(&self, grant_id: Option<i64>) -> usize {
        match grant_id {
            None => self.db.execute("DELETE FROM tool_grants", []).unwrap_or(0),
            Some(id) => self
                .db
                .execute("DELETE FROM tool_grants WHERE id = ?", [id])
                .unwrap_or(0),
        }
    }

    // ---- skill grants ----

    pub fn grant_skill(&self, skill: &str, session_id: i64) -> rusqlite::Result<()> {
        self.db.execute(
            "INSERT OR IGNORE INTO skill_grants (skill, session_id) VALUES (?, ?)",
            params![skill, session_id],
        )?;
        Ok(())
    }

    pub fn skill_granted(&self, skill: &str, session_id: Option<i64>) -> bool {
        let sid = session_id.unwrap_or(-1);
        self.db
            .query_row(
                "SELECT 1 FROM skill_grants WHERE (skill = ? AND session_id = 0)
                 OR (skill = '*' AND session_id = ?)",
                params![skill, sid],
                |_| Ok(true),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false)
    }

    /// Audit fix: background review only honors explicit per-skill ALWAYS grants (session_id=0),
    /// never foreground session grants ('*', sid).
    pub fn skill_always_granted(&self, skill: &str) -> bool {
        self.db
            .query_row(
                "SELECT 1 FROM skill_grants WHERE skill = ? AND session_id = 0",
                [skill],
                |_| Ok(true),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false)
    }

    pub fn always_grants(&self) -> Vec<String> {
        let Ok(mut stmt) = self
            .db
            .prepare("SELECT skill FROM skill_grants WHERE session_id = 0 ORDER BY skill")
        else {
            return Vec::new();
        };
        stmt.query_map([], |r| r.get(0))
            .map(|it| it.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    pub fn revoke_skill(&self, skill: &str) -> bool {
        self.db
            .execute(
                "DELETE FROM skill_grants WHERE skill = ? AND session_id = 0",
                [skill],
            )
            .map(|n| n > 0)
            .unwrap_or(false)
    }

    // ---- skill usage ----

    pub fn usage_bump(
        &self,
        name: &str,
        view: bool,
        use_skill: bool,
        patch: bool,
        created_by: Option<&str>,
    ) -> rusqlite::Result<()> {
        let now = now_secs();
        let tx = self.db.unchecked_transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO skill_usage (name, created_by, created) VALUES (?, ?, ?)",
            params![name, created_by, created_by.map(|_| now)],
        )?;
        if let Some(cb) = created_by {
            tx.execute(
                "UPDATE skill_usage SET created_by = ?, created = ?, state = 'active', archived_at = NULL WHERE name = ?",
                params![cb, now, name],
            )?;
        }
        let mut sets = Vec::new();
        if view {
            sets.push("view_count = view_count + 1");
            sets.push("last_viewed = :now");
        }
        if use_skill {
            sets.push("use_count = use_count + 1");
            sets.push("last_used = :now");
        }
        if patch {
            sets.push("patch_count = patch_count + 1");
            sets.push("last_patched = :now");
        }
        if view || use_skill || patch {
            sets.push("state = CASE WHEN state = 'stale' THEN 'active' ELSE state END");
            let sql = format!("UPDATE skill_usage SET {} WHERE name = :name", sets.join(", "));
            tx.execute(&sql, rusqlite::named_params! { ":now": now, ":name": name })?;
        }
        tx.commit()
    }

    pub fn usage_rows(&self) -> Vec<SkillUsageRow> {
        let Ok(mut stmt) = self.db.prepare(
            "SELECT name, created_by, created, use_count, view_count, patch_count,
                    last_used, last_viewed, last_patched, state, pinned, archived_at
             FROM skill_usage ORDER BY name",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], |r| {
            Ok(SkillUsageRow {
                name: r.get(0)?,
                created_by: r.get(1)?,
                created: r.get(2)?,
                use_count: r.get(3)?,
                view_count: r.get(4)?,
                patch_count: r.get(5)?,
                last_used: r.get(6)?,
                last_viewed: r.get(7)?,
                last_patched: r.get(8)?,
                state: r.get(9)?,
                pinned: r.get(10)?,
                archived_at: r.get(11)?,
            })
        })
        .map(|it| it.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    pub fn set_usage_state(
        &self,
        name: &str,
        state: Option<&str>,
        pinned: Option<i64>,
        archived_at: Option<Option<f64>>,
        touch_last_used: Option<f64>,
    ) -> rusqlite::Result<()> {
        let tx = self.db.unchecked_transaction()?;
        tx.execute("INSERT OR IGNORE INTO skill_usage (name) VALUES (?)", [name])?;
        if let Some(st) = state {
            tx.execute("UPDATE skill_usage SET state = ? WHERE name = ?", params![st, name])?;
        }
        if let Some(pin) = pinned {
            tx.execute("UPDATE skill_usage SET pinned = ? WHERE name = ?", params![pin, name])?;
        }
        if let Some(arch) = archived_at {
            tx.execute("UPDATE skill_usage SET archived_at = ? WHERE name = ?", params![arch, name])?;
        }
        if let Some(ts) = touch_last_used {
            tx.execute("UPDATE skill_usage SET last_used = ? WHERE name = ?", params![ts, name])?;
        }
        tx.commit()
    }

    // ---- cron ----

    pub fn cron_add(&self, job: &CronJob) -> rusqlite::Result<()> {
        let sched = serde_json::to_string(&job.schedule).unwrap_or_else(|_| "{}".to_string());
        self.db.execute(
            "INSERT INTO cron_jobs (id, name, prompt, schedule, repeat_times, repeat_done, catch_up,
             state, next_run_at, regular_next_run_at, last_run_at, last_status, last_error,
             failure_streak, retries, script, no_agent, created, finished_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                job.id,
                job.name,
                job.prompt,
                sched,
                job.repeat_times,
                job.repeat_done,
                if job.catch_up { 1 } else { 0 },
                job.state,
                job.next_run_at,
                job.regular_next_run_at,
                job.last_run_at,
                job.last_status,
                job.last_error,
                job.failure_streak,
                job.retries,
                job.script,
                if job.no_agent { 1 } else { 0 },
                job.created,
                job.finished_at,
            ],
        )?;
        Ok(())
    }

    pub fn cron_job(&self, job_id: &str) -> Option<CronJob> {
        self.db
            .query_row(
                "SELECT id, name, prompt, schedule, repeat_times, repeat_done, catch_up, state,
                        next_run_at, regular_next_run_at, last_run_at, last_status, last_error,
                        failure_streak, retries, script, no_agent, created, finished_at
                 FROM cron_jobs WHERE id = ?",
                [job_id],
                map_cron_job,
            )
            .optional()
            .ok()
            .flatten()
    }

    pub fn cron_jobs(&self) -> Vec<CronJob> {
        let Ok(mut stmt) = self.db.prepare(
            "SELECT id, name, prompt, schedule, repeat_times, repeat_done, catch_up, state,
                    next_run_at, regular_next_run_at, last_run_at, last_status, last_error,
                    failure_streak, retries, script, no_agent, created, finished_at
             FROM cron_jobs ORDER BY next_run_at IS NULL, next_run_at, created",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], map_cron_job)
            .map(|it| it.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    pub fn cron_save(&self, job: &CronJob) -> rusqlite::Result<bool> {
        let sched = serde_json::to_string(&job.schedule).unwrap_or_else(|_| "{}".to_string());
        let n = self.db.execute(
            "UPDATE cron_jobs SET name=?, prompt=?, schedule=?, repeat_times=?, repeat_done=?,
             catch_up=?, state=?, next_run_at=?, regular_next_run_at=?, last_run_at=?,
             last_status=?, last_error=?, failure_streak=?, retries=?, script=?, no_agent=?,
             finished_at=? WHERE id=?",
            params![
                job.name,
                job.prompt,
                sched,
                job.repeat_times,
                job.repeat_done,
                if job.catch_up { 1 } else { 0 },
                job.state,
                job.next_run_at,
                job.regular_next_run_at,
                job.last_run_at,
                job.last_status,
                job.last_error,
                job.failure_streak,
                job.retries,
                job.script,
                if job.no_agent { 1 } else { 0 },
                job.finished_at,
                job.id,
            ],
        )?;
        Ok(n == 1)
    }

    pub fn cron_remove(&self, job_id: &str) -> bool {
        self.db
            .execute("DELETE FROM cron_jobs WHERE id = ?", [job_id])
            .map(|n| n == 1)
            .unwrap_or(false)
    }

    pub fn cron_next_due(&self) -> Option<f64> {
        self.db
            .query_row(
                "SELECT MIN(next_run_at) FROM cron_jobs WHERE state = 'scheduled'",
                [],
                |r| r.get::<_, Option<f64>>(0),
            )
            .optional()
            .ok()
            .flatten()
            .flatten()
    }

    pub fn cron_due(&self, now: f64) -> Vec<String> {
        let Ok(mut stmt) = self.db.prepare(
            "SELECT id FROM cron_jobs WHERE state = 'scheduled' AND next_run_at IS NOT NULL
             AND next_run_at <= ? ORDER BY next_run_at",
        ) else {
            return Vec::new();
        };
        stmt.query_map([now], |r| r.get(0))
            .map(|it| it.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn cron_claim(
        &self,
        job_id: &str,
        slot: f64,
        kind: &str,
        next_run_at: Option<f64>,
        regular_next: Option<f64>,
        state: &str,
        bump: bool,
        status: &str,
        error: Option<&str>,
    ) -> Option<i64> {
        let now = now_secs();
        let pid = std::process::id() as i64;
        let st = crate::fs_util::proc_start_time(std::process::id()).map(|v| v as i64);
        if self.begin_immediate().is_err() {
            return None;
        }
        let res = (|| -> rusqlite::Result<Option<i64>> {
            let n = self.db.execute(
                "UPDATE cron_jobs SET next_run_at = ?, regular_next_run_at = ?, state = ?,
                 repeat_done = repeat_done + ?,
                 finished_at = CASE WHEN ? IN ('completed', 'error') THEN ? ELSE finished_at END
                 WHERE id = ? AND state = 'scheduled' AND next_run_at = ?",
                params![
                    next_run_at,
                    regular_next,
                    state,
                    if bump { 1 } else { 0 },
                    state,
                    now,
                    job_id,
                    slot
                ],
            )?;
            if n != 1 {
                return Ok(None);
            }
            let finished = if status == "running" { None } else { Some(now) };
            self.db.execute(
                "INSERT INTO cron_runs (job_id, slot, kind, status, pid, start_time, claimed, error, finished)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![job_id, slot, kind, status, pid, st, now, error, finished],
            )?;
            Ok(Some(self.db.last_insert_rowid()))
        })();
        match res {
            Ok(val) => {
                if self.commit().is_ok() {
                    val
                } else {
                    self.rollback();
                    None
                }
            }
            Err(_) => {
                self.rollback();
                None
            }
        }
    }

    pub fn cron_start_manual(&self, job_id: &str) -> rusqlite::Result<i64> {
        let pid = std::process::id() as i64;
        let st = crate::fs_util::proc_start_time(std::process::id()).map(|v| v as i64);
        self.db.execute(
            "INSERT INTO cron_runs (job_id, slot, kind, status, pid, start_time, claimed)
             VALUES (?, NULL, 'manual', 'running', ?, ?, ?)",
            params![job_id, pid, st, now_secs()],
        )?;
        Ok(self.db.last_insert_rowid())
    }

    pub fn cron_finish_run(
        &self,
        run_id: i64,
        status: Option<&str>,
        session_id: Option<i64>,
        error: Option<&str>,
        delivery: Option<&str>,
        output: Option<&str>,
    ) -> rusqlite::Result<()> {
        let mut sets = vec!["finished = ?".to_string()];
        let mut args: Vec<rusqlite::types::Value> = vec![now_secs().into()];
        if let Some(s) = status {
            sets.push("status = ?".to_string());
            args.push(s.to_string().into());
        }
        if let Some(sid) = session_id {
            sets.push("session_id = ?".to_string());
            args.push(sid.into());
        }
        if let Some(e) = error {
            sets.push("error = ?".to_string());
            args.push(e.to_string().into());
        }
        if let Some(d) = delivery {
            sets.push("delivery = ?".to_string());
            args.push(d.to_string().into());
        }
        if let Some(o) = output {
            sets.push("output = ?".to_string());
            args.push(o.to_string().into());
        }
        args.push(run_id.into());
        let sql = format!("UPDATE cron_runs SET {} WHERE id = ?", sets.join(", "));
        self.db.execute(&sql, rusqlite::params_from_iter(args))?;
        Ok(())
    }

    pub fn cron_claim_orphan(&self, run_id: i64) -> bool {
        self.db
            .execute(
                "UPDATE cron_runs SET status = 'unknown', finished = ?, error = 'interrupted'
                 WHERE id = ? AND status = 'running'",
                params![now_secs(), run_id],
            )
            .map(|n| n == 1)
            .unwrap_or(false)
    }

    pub fn cron_runs(&self, job_id: Option<&str>, limit: i64) -> Vec<CronRun> {
        let sql = if job_id.is_some() {
            "SELECT id, job_id, slot, kind, status, pid, start_time, claimed, finished, session_id, error, delivery, output
             FROM cron_runs WHERE job_id = ? ORDER BY id DESC LIMIT ?"
        } else {
            "SELECT id, job_id, slot, kind, status, pid, start_time, claimed, finished, session_id, error, delivery, output
             FROM cron_runs ORDER BY id DESC LIMIT ?"
        };
        let Ok(mut stmt) = self.db.prepare(sql) else {
            return Vec::new();
        };
        let rows = match job_id {
            Some(j) => stmt.query_map(params![j, limit], map_cron_run),
            None => stmt.query_map([limit], map_cron_run),
        };
        rows.map(|it| it.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    pub fn cron_orphans(&self) -> Vec<CronRun> {
        let my_pid = std::process::id() as i64;
        let Ok(mut stmt) = self.db.prepare(
            "SELECT id, job_id, slot, kind, status, pid, start_time, claimed, finished, session_id, error, delivery, output
             FROM cron_runs WHERE status = 'running'",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], map_cron_run)
            .map(|it| {
                it.filter_map(Result::ok)
                    .filter(|r| {
                        r.pid != Some(my_pid)
                            && !r.pid.is_some_and(|p| {
                                p > 0 && pid_alive(p as u32, r.start_time.map(|s| s as u64))
                            })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn cron_prune(&self, keep_runs: i64, done_before: f64) {
        let _ = self.db.execute(
            "DELETE FROM cron_runs WHERE status != 'running' AND id NOT IN
             (SELECT id FROM cron_runs ORDER BY id DESC LIMIT ?)",
            [keep_runs],
        );
        let _ = self.db.execute(
            "DELETE FROM cron_jobs WHERE state = 'completed' AND finished_at < ?",
            [done_before],
        );
    }

    // ---- meta kv ----

    pub fn meta(&self, key: &str) -> Option<String> {
        self.db
            .query_row("SELECT value FROM meta WHERE key = ?", [key], |r| {
                r.get::<_, Option<String>>(0)
            })
            .optional()
            .ok()
            .flatten()
            .flatten()
    }

    pub fn set_meta(&self, key: &str, value: &str) -> rusqlite::Result<()> {
        self.db.execute(
            "INSERT INTO meta (key, value) VALUES (?, ?)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Transactional read-modify-write on a meta key (Audit fix for cron_notes race).
    pub fn update_meta<F, R>(&self, key: &str, f: F) -> rusqlite::Result<R>
    where
        F: FnOnce(Option<String>) -> (Option<String>, R),
    {
        self.begin_immediate()?;
        let cur = self.meta(key);
        let (next, out) = f(cur);
        let res = match next {
            Some(v) => self.set_meta(key, &v),
            None => self
                .db
                .execute("DELETE FROM meta WHERE key = ?", [key])
                .map(|_| ()),
        };
        match res {
            Ok(()) => {
                self.commit()?;
                Ok(out)
            }
            Err(e) => {
                self.rollback();
                Err(e)
            }
        }
    }
}

fn map_search_msg(r: &rusqlite::Row<'_>) -> rusqlite::Result<SearchMsg> {
    let body: String = r.get(1)?;
    let role = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|v| v.get("role").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default();
    Ok(SearchMsg {
        id: r.get(0)?,
        role,
        text: r.get(2)?,
        ts: r.get(3)?,
    })
}

fn map_pending(r: &rusqlite::Row<'_>) -> rusqlite::Result<PendingRecord> {
    let payload_str: String = r.get(6)?;
    let payload = serde_json::from_str(&payload_str).unwrap_or(json!({}));
    Ok(PendingRecord {
        id: r.get(0)?,
        ts: r.get(1)?,
        session_id: r.get(2)?,
        origin: r.get(3)?,
        skill: r.get(4)?,
        gist: r.get(5)?,
        payload,
    })
}

fn map_cron_job(r: &rusqlite::Row<'_>) -> rusqlite::Result<CronJob> {
    let sched_str: String = r.get(3)?;
    let schedule = serde_json::from_str(&sched_str).unwrap_or(json!({}));
    Ok(CronJob {
        id: r.get(0)?,
        name: r.get(1)?,
        prompt: r.get(2)?,
        schedule,
        repeat_times: r.get(4)?,
        repeat_done: r.get(5)?,
        catch_up: r.get::<_, i64>(6)? != 0,
        state: r.get(7)?,
        next_run_at: r.get(8)?,
        regular_next_run_at: r.get(9)?,
        last_run_at: r.get(10)?,
        last_status: r.get(11)?,
        last_error: r.get(12)?,
        failure_streak: r.get(13)?,
        retries: r.get(14)?,
        script: r.get(15)?,
        no_agent: r.get::<_, i64>(16)? != 0,
        created: r.get(17)?,
        finished_at: r.get(18)?,
    })
}

fn map_cron_run(r: &rusqlite::Row<'_>) -> rusqlite::Result<CronRun> {
    Ok(CronRun {
        id: r.get(0)?,
        job_id: r.get(1)?,
        slot: r.get(2)?,
        kind: r.get(3)?,
        status: r.get(4)?,
        pid: r.get(5)?,
        start_time: r.get(6)?,
        claimed: r.get(7)?,
        finished: r.get(8)?,
        session_id: r.get(9)?,
        error: r.get(10)?,
        delivery: r.get(11)?,
        output: r.get(12)?,
    })
}

pub fn search_text(m: &Value) -> String {
    let role = m.get("role").and_then(Value::as_str).unwrap_or("");
    if role != "user" && role != "assistant" {
        return String::new();
    }
    m.get("content")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

pub fn storable_msg(m: &Value) -> Value {
    let Some(obj) = m.as_object() else {
        return m.clone();
    };
    let mut out = serde_json::Map::with_capacity(obj.len());
    for (k, v) in obj {
        if !k.starts_with('_') || k == "_summary" {
            out.insert(k.clone(), v.clone());
        }
    }
    Value::Object(out)
}

fn holder_pid(holder: &str) -> Option<u32> {
    let rest = holder.strip_prefix("pid=")?;
    let num = rest.split(':').next()?;
    num.parse::<u32>().ok()
}

/// Fast estimate matching Python's `len(json.dumps(filtered, ensure_ascii=False))` without
/// allocating temporary JSON objects per row.
pub fn row_chars(m: &Value) -> usize {
    let Some(obj) = m.as_object() else {
        return m.to_string().chars().count();
    };
    let mut total = 2usize; // {}
    let mut first = true;
    for (k, v) in obj {
        if k.starts_with('_') {
            continue;
        }
        if !first {
            total += 2; // ", "
        }
        first = false;
        total += k.chars().count() + 4; // "k": 
        total += value_chars(v);
    }
    total
}

fn value_chars(v: &Value) -> usize {
    match v {
        Value::String(s) => s.chars().count() + 2,
        Value::Null => 4,
        Value::Bool(b) => {
            if *b {
                4
            } else {
                5
            }
        }
        Value::Number(n) => n.to_string().len(),
        Value::Array(arr) => {
            let mut sum = 2;
            for (i, item) in arr.iter().enumerate() {
                if i > 0 {
                    sum += 2;
                }
                sum += value_chars(item);
            }
            sum
        }
        Value::Object(map) => {
            let mut sum = 2;
            for (i, (k, val)) in map.iter().enumerate() {
                if i > 0 {
                    sum += 2;
                }
                sum += k.chars().count() + 4 + value_chars(val);
            }
            sum
        }
    }
}

pub fn history_chars(history: &[Value]) -> usize {
    history.iter().map(row_chars).sum()
}

/// Fixed-block prefix-cache-preserving history slice.
pub fn recent_window(history: &[Value], max_chars: usize) -> &[Value] {
    let starts: Vec<usize> = history
        .iter()
        .enumerate()
        .filter(|(_, m)| m.get("role").and_then(Value::as_str) == Some("user"))
        .map(|(i, _)| i)
        .collect();
    if starts.is_empty() {
        return &[];
    }
    let mut suffix = vec![0usize; history.len() + 1];
    for i in (0..history.len()).rev() {
        suffix[i] = suffix[i + 1] + row_chars(&history[i]);
    }
    let block = (max_chars / 4).max(1);
    let mut pos = starts[0];
    let last = *starts.last().unwrap();
    while suffix[pos] > max_chars && pos != last {
        pos = starts
            .iter()
            .copied()
            .find(|&q| q > pos && suffix[pos] - suffix[q] >= block)
            .unwrap_or(last);
    }
    &history[pos..]
}
