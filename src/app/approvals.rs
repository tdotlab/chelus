//! Approvals that outlive the process.
//!
//! Every approval is a row. An answer is one conditional UPDATE, so of two answers only one can
//! win, and an allowed step is spent by another, so it can run only once.

use std::sync::{Condvar, Mutex};
use std::time::Duration;

use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

use crate::approval::Choice;
use crate::store::{now_secs, Store};

/// No answer in this time is a no.
pub const OPEN_FOR_S: f64 = 1800.0;
const KEEP_S: f64 = 7.0 * 86_400.0;

const TABLE: &str = "CREATE TABLE IF NOT EXISTS app_approvals (
    id TEXT PRIMARY KEY,
    session_id INTEGER NOT NULL,
    turn INTEGER NOT NULL,
    step INTEGER NOT NULL,
    card TEXT NOT NULL,
    print TEXT NOT NULL,
    folder TEXT NOT NULL,
    asked REAL NOT NULL,
    expires REAL NOT NULL,
    state TEXT NOT NULL,
    choice TEXT NOT NULL DEFAULT ''
)";

#[derive(Debug, Clone)]
pub struct Row {
    pub id: String,
    pub session: i64,
    pub turn: i64,
    pub step: i64,
    pub card: Value,
    /// Fingerprint of exactly what was shown and what would run.
    pub print: String,
    pub folder: String,
    pub asked: f64,
    pub expires: f64,
    /// pending, allowed (not run yet), used, denied, expired or stopped.
    pub state: String,
    pub choice: String,
}

impl Row {
    pub fn turn_id(&self) -> String {
        format!("{}.{}", self.session, self.turn)
    }

    pub fn step_id(&self) -> String {
        format!("{}.{}.{}", self.session, self.turn, self.step)
    }

    /// What the app draws.
    pub fn view(&self) -> Value {
        let mut v = self.card.clone();
        v["id"] = json!(self.id);
        v["session"] = json!(self.session);
        v["turn"] = json!(self.turn_id());
        v["step"] = json!(self.step_id());
        v["folder"] = json!(self.folder);
        v["asked_at"] = json!(self.asked);
        v["expires_at"] = json!(self.expires);
        v
    }

    pub fn offers(&self, choice: Choice) -> bool {
        self.card["choices"]
            .as_array()
            .is_some_and(|a| a.iter().any(|c| c["id"] == choice.as_str()))
    }
}

pub fn outcome_of(state: &str) -> &'static str {
    match state {
        "allowed" | "used" => "allowed",
        "denied" => "denied",
        "expired" => "expired",
        _ => "stopped",
    }
}

pub fn prepare(store: &Store) -> rusqlite::Result<()> {
    store.db.execute_batch(TABLE)?;
    store
        .db
        .execute("DELETE FROM app_approvals WHERE asked < ?", [now_secs() - KEEP_S])?;
    Ok(())
}

pub fn add(store: &Store, r: &Row) -> rusqlite::Result<()> {
    store.db.execute(
        "INSERT INTO app_approvals (id, session_id, turn, step, card, print, folder, asked, expires, state)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending')",
        params![r.id, r.session, r.turn, r.step, r.card.to_string(), r.print, r.folder, r.asked, r.expires],
    )?;
    Ok(())
}

const COLS: &str = "id, session_id, turn, step, card, print, folder, asked, expires, state, choice";

fn map(r: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    let card: String = r.get(4)?;
    Ok(Row {
        id: r.get(0)?,
        session: r.get(1)?,
        turn: r.get(2)?,
        step: r.get(3)?,
        card: serde_json::from_str(&card).unwrap_or_else(|_| json!({})),
        print: r.get(5)?,
        folder: r.get(6)?,
        asked: r.get(7)?,
        expires: r.get(8)?,
        state: r.get(9)?,
        choice: r.get(10)?,
    })
}

pub fn get(store: &Store, id: &str) -> Option<Row> {
    store
        .db
        .query_row(&format!("SELECT {COLS} FROM app_approvals WHERE id = ?"), [id], map)
        .optional()
        .ok()
        .flatten()
}

pub fn in_state(store: &Store, state: &str) -> Vec<Row> {
    let Ok(mut stmt) = store
        .db
        .prepare(&format!("SELECT {COLS} FROM app_approvals WHERE state = ? ORDER BY asked"))
    else {
        return Vec::new();
    };
    stmt.query_map([state], map)
        .map(|it| it.filter_map(Result::ok).collect())
        .unwrap_or_default()
}

/// The owner's answer. True only for the one call that settled it.
pub fn settle(store: &Store, id: &str, choice: Choice) -> bool {
    let state = if choice == Choice::Deny { "denied" } else { "allowed" };
    let now = now_secs();
    store
        .db
        .execute(
            "UPDATE app_approvals SET state = ?, choice = ? WHERE id = ? AND state = 'pending' AND expires > ?",
            params![state, choice.as_str(), id, now],
        )
        .is_ok_and(|n| n == 1)
}

/// Closes an approval nobody answered. False if an answer came first.
pub fn close(store: &Store, id: &str, state: &str) -> bool {
    store
        .db
        .execute(
            "UPDATE app_approvals SET state = ? WHERE id = ? AND state IN ('pending', 'allowed')",
            params![state, id],
        )
        .is_ok_and(|n| n == 1)
}

fn close_pending(store: &Store, id: &str, state: &str) -> bool {
    store
        .db
        .execute(
            "UPDATE app_approvals SET state = ? WHERE id = ? AND state = 'pending'",
            params![state, id],
        )
        .is_ok_and(|n| n == 1)
}

/// Spends an allowed approval right before its step runs. True only once per approval.
pub fn spend(store: &Store, id: &str) -> bool {
    store
        .db
        .execute("UPDATE app_approvals SET state = 'used' WHERE id = ? AND state = 'allowed'", [id])
        .is_ok_and(|n| n == 1)
}

/// Wakes turns that wait for an answer.
#[derive(Default)]
pub struct Bell {
    rung: Mutex<u64>,
    cond: Condvar,
}

impl Bell {
    pub fn ring(&self) {
        *self.rung.lock().unwrap() += 1;
        self.cond.notify_all();
    }

    /// Waits until the row is answered, runs out, or `stopped` says so, and returns its final state.
    /// An allowed row comes back already spent, or as `stopped` if it could not be.
    pub fn wait(&self, store: &Store, id: &str, stopped: &dyn Fn() -> bool, parked: &dyn Fn() -> bool) -> (String, Choice) {
        let mut seen = self.rung.lock().unwrap();
        loop {
            let before = *seen;
            drop(seen);
            if !parked() {
                let row = get(store, id);
                if row.is_none() && stopped() {
                    return ("stopped".to_string(), Choice::Deny);
                }
                if let Some(r) = row {
                    match r.state.as_str() {
                        "pending" if stopped() => {
                            if close_pending(store, id, "stopped") {
                                return ("stopped".to_string(), Choice::Deny);
                            }
                            seen = self.rung.lock().unwrap();
                            continue;
                        }
                        "pending" if r.expires <= now_secs() => {
                            if close_pending(store, id, "expired") {
                                return ("expired".to_string(), Choice::Deny);
                            }
                            seen = self.rung.lock().unwrap();
                            continue;
                        }
                        "pending" => {}
                        "allowed" if stopped() => {
                            // A stop that comes right after a yes still wins.
                            close(store, id, "stopped");
                            return ("stopped".to_string(), Choice::Deny);
                        }
                        "allowed" => {
                            return if spend(store, id) {
                                (r.state, Choice::from_answer(&r.choice))
                            } else {
                                ("stopped".to_string(), Choice::Deny)
                            };
                        }
                        _ => return (r.state, Choice::Deny),
                    }
                }
            }
            seen = self.rung.lock().unwrap();
            if *seen == before {
                // The clock may jump while the phone sleeps, so look at it at least this often.
                seen = self.cond.wait_timeout(seen, Duration::from_secs(5)).unwrap().0;
            }
        }
    }
}
