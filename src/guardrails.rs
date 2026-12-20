use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use serde_json::Value;
use sha2::{Digest, Sha256};

pub const EXACT_FAILURE_WARN: usize = 2;
pub const EXACT_FAILURE_BLOCK: usize = 5;
pub const SAME_TOOL_FAILURE_WARN: usize = 3;
pub const SAME_TOOL_FAILURE_HALT: usize = 8;
pub const NO_PROGRESS_WARN: usize = 2;
pub const NO_PROGRESS_BLOCK: usize = 5;
pub const IDENTICAL_NOTICE_AT: usize = 3;
pub const MAX_CYCLE_PERIOD: usize = 4;
pub const CYCLE_HISTORY: usize = 64;
pub const STUB_MIN_CHARS: usize = 512;
pub const STUB_ARGS_PREVIEW: usize = 120;

/// Audit fix: updated for every tool added after v0.1.
pub fn is_idempotent_tool(name: &str) -> bool {
    matches!(
        name,
        "read_file"
            | "list_dir"
            | "battery_status"
            | "search_files"
            | "web_fetch"
            | "web_search"
            | "notes_search"
            | "note_read"
            | "skills_list"
            | "skill_view"
            | "session_search"
            | "shell_jobs"
    )
}

pub fn is_failure_tolerant_tool(name: &str) -> bool {
    name == "run_shell"
}

pub fn is_progress_tool(name: &str) -> bool {
    matches!(
        name,
        "write_file"
            | "run_shell"
            | "edit_file"
            | "note_write"
            | "note_edit"
            | "note_move"
            | "note_trash"
            | "memory"
            | "skill_manage"
            | "cron"
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub action: &'static str, // allow | warn | block | halt
    pub code: &'static str,
    pub message: String,
    pub tool: String,
    pub count: usize,
}

impl Decision {
    pub fn allow(tool: &str) -> Self {
        Self {
            action: "allow",
            code: "allow",
            message: String::new(),
            tool: tool.to_string(),
            count: 0,
        }
    }

    pub fn allows_execution(&self) -> bool {
        matches!(self.action, "allow" | "warn")
    }

    pub fn should_halt(&self) -> bool {
        matches!(self.action, "block" | "halt")
    }

    pub fn guidance(&self) -> String {
        if !matches!(self.action, "warn" | "halt") || self.message.is_empty() {
            return String::new();
        }
        let label = if self.action == "halt" {
            "Tool loop hard stop"
        } else {
            "Tool loop warning"
        };
        format!(
            "\n\n[{label}: {}; count={}; {}]",
            self.code, self.count, self.message
        )
    }
}

fn sort_json(v: &Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut sorted: BTreeMap<String, Value> = BTreeMap::new();
            for (k, val) in map {
                sorted.insert(k.clone(), sort_json(val));
            }
            let out: serde_json::Map<String, Value> = sorted.into_iter().collect();
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(sort_json).collect()),
        _ => v.clone(),
    }
}

pub fn canonical_args(args: &Value) -> String {
    let obj = if args.is_object() {
        sort_json(args)
    } else {
        Value::Object(serde_json::Map::new())
    };
    serde_json::to_string(&obj).unwrap_or_else(|_| "{}".to_string())
}

pub fn sha256_hex(text: &str) -> String {
    let mut h = Sha256::new();
    h.update(text.as_bytes());
    hex::encode(h.finalize())
}

fn ordinal(n: usize) -> String {
    let suffix = if (11..=13).contains(&(n % 100)) {
        "th"
    } else {
        match n % 10 {
            1 => "st",
            2 => "nd",
            3 => "rd",
            _ => "th",
        }
    };
    format!("{n}{suffix}")
}

type Sig = (String, String);

pub struct Guard {
    pub hard_stop: bool,
    pub halt: Option<Decision>,
    exact_failures: HashMap<Sig, usize>,
    tool_failures: HashMap<String, usize>,
    progress_since_failure: HashSet<Sig>,
    no_progress: HashMap<Sig, (String, usize)>,
    streak: Option<(Sig, String)>,
    streak_count: usize,
    streak_first_id: String,
    history: VecDeque<(Sig, String)>,
}

impl Guard {
    pub fn new(hard_stop: bool) -> Self {
        Self {
            hard_stop,
            halt: None,
            exact_failures: HashMap::new(),
            tool_failures: HashMap::new(),
            progress_since_failure: HashSet::new(),
            no_progress: HashMap::new(),
            streak: None,
            streak_count: 0,
            streak_first_id: String::new(),
            history: VecDeque::with_capacity(CYCLE_HISTORY),
        }
    }

    fn decide(
        &mut self,
        action: &'static str,
        code: &'static str,
        tool: &str,
        count: usize,
        message: String,
    ) -> Decision {
        let d = Decision {
            action,
            code,
            message,
            tool: tool.to_string(),
            count,
        };
        if d.should_halt() && self.halt.is_none() {
            self.halt = Some(d.clone());
        }
        d
    }

    pub fn before_call(&mut self, tool: &str, args: &Value) -> Decision {
        if !self.hard_stop {
            return Decision::allow(tool);
        }
        let sig = (tool.to_string(), sha256_hex(&canonical_args(args)));
        let exact = if self.progress_since_failure.contains(&sig) {
            0
        } else {
            self.exact_failures.get(&sig).copied().unwrap_or(0)
        };
        if exact >= EXACT_FAILURE_BLOCK {
            let msg = format!(
                "Blocked {tool}: the same tool call failed {exact} times with identical arguments. Stop retrying it unchanged; change strategy or explain the blocker."
            );
            return self.decide("block", "repeated_exact_failure_block", tool, exact, msg);
        }
        if is_idempotent_tool(tool) {
            if let Some((_, count)) = self.no_progress.get(&sig).cloned() {
                if count >= NO_PROGRESS_BLOCK {
                    let msg = format!(
                        "Blocked {tool}: this read-only call returned the same result {count} times. Stop repeating it unchanged; use the result already provided or try a different query."
                    );
                    return self.decide("block", "idempotent_no_progress_block", tool, count, msg);
                }
            }
        }
        Decision::allow(tool)
    }

    pub fn after_call(
        &mut self,
        tool: &str,
        args: &Value,
        result: &str,
        failed: bool,
    ) -> Decision {
        let sig = (tool.to_string(), sha256_hex(&canonical_args(args)));
        if failed {
            if self.progress_since_failure.remove(&sig) {
                self.exact_failures.remove(&sig);
            }
            let exact = {
                let c = self.exact_failures.entry(sig.clone()).or_insert(0);
                *c += 1;
                *c
            };
            let same = {
                let c = self.tool_failures.entry(tool.to_string()).or_insert(0);
                *c += 1;
                *c
            };
            self.no_progress.remove(&sig);
            if self.hard_stop && !is_failure_tolerant_tool(tool) && same >= SAME_TOOL_FAILURE_HALT {
                let msg = format!(
                    "Stopped {tool}: it failed {same} times this turn. Stop retrying the same failing tool path and choose a different approach."
                );
                return self.decide("halt", "same_tool_failure_halt", tool, same, msg);
            }
            if exact >= EXACT_FAILURE_WARN {
                let msg = format!(
                    "{tool} has failed {exact} times with identical arguments. This looks like a loop; inspect the error and change strategy instead of retrying it unchanged."
                );
                return self.decide("warn", "repeated_exact_failure_warning", tool, exact, msg);
            }
            if same >= SAME_TOOL_FAILURE_WARN {
                let msg = format!(
                    "{tool} has failed {same} times this turn. This looks like a loop. Inspect the latest error and check your assumptions before retrying: try different arguments, an absolute path, or a different tool. If the blocker is outside your control, say so instead of repeating the same failing path."
                );
                return self.decide("warn", "same_tool_failure_warning", tool, same, msg);
            }
            let mut d = Decision::allow(tool);
            d.count = exact;
            return d;
        }

        self.exact_failures.remove(&sig);
        self.tool_failures.remove(tool);
        if is_progress_tool(tool) {
            for k in self.exact_failures.keys() {
                self.progress_since_failure.insert(k.clone());
            }
            self.tool_failures.clear();
        }
        if !is_idempotent_tool(tool) {
            self.no_progress.remove(&sig);
            return Decision::allow(tool);
        }
        let h = sha256_hex(result);
        let repeats = match self.no_progress.get(&sig) {
            Some((prev_h, c)) if *prev_h == h => c + 1,
            _ => 1,
        };
        self.no_progress.insert(sig, (h, repeats));
        if repeats >= NO_PROGRESS_WARN {
            let msg = format!(
                "{tool} returned the same result {repeats} times. Use the result already provided or change the query instead of repeating it unchanged."
            );
            return self.decide(
                "warn",
                "idempotent_no_progress_warning",
                tool,
                repeats,
                msg,
            );
        }
        let mut d = Decision::allow(tool);
        d.count = repeats;
        d
    }

    pub fn observe_call(
        &mut self,
        tool: &str,
        args: &Value,
        result: &str,
        call_id: &str,
        failed: bool,
    ) -> (String, String) {
        let sig = (tool.to_string(), sha256_hex(&canonical_args(args)));
        let key = (sig, sha256_hex(result));
        if self.streak.as_ref() == Some(&key) {
            self.streak_count += 1;
        } else {
            self.streak = Some(key.clone());
            self.streak_count = 1;
            self.streak_first_id = call_id.to_string();
        }
        let count = self.streak_count;

        let mut notice = String::new();
        if count >= IDENTICAL_NOTICE_AT {
            notice = format!(
                "[note: this is the {} consecutive identical call to {tool} with identical arguments returning the same result. Do not repeat it; change arguments, use a different tool, or proceed with what you have.]",
                ordinal(count)
            );
            if self.hard_stop && count >= NO_PROGRESS_BLOCK && self.halt.is_none() {
                let msg = format!(
                    "Stopped {tool}: the same call with identical arguments returned the same result {count} times in a row. Stop repeating it unchanged; use the result already provided or change strategy."
                );
                self.decide("halt", "identical_call_streak_halt", tool, count, msg);
            }
        }

        if self.history.len() == CYCLE_HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(key);
        if notice.is_empty() {
            if let Some((period, laps)) = self.cycle() {
                notice = format!(
                    "[note: the last {laps} rounds repeated the same cycle of {period} tool calls (ending with {tool}) with identical arguments and identical results. Do not repeat the batch; change arguments, use a different tool, or proceed with what you have.]"
                );
                if self.hard_stop && laps >= NO_PROGRESS_BLOCK && self.halt.is_none() {
                    let msg = format!(
                        "Stopped {tool}: the same repeating cycle of tool calls (period {period}) with identical arguments and identical results has run {laps} times. Repeating the batch unchanged is not progress; use the results already provided or change strategy."
                    );
                    self.decide("halt", "identical_cycle_halt", tool, laps, msg);
                }
            }
        }

        let mut stub = String::new();
        if count >= 2 && !failed && result.chars().count() >= STUB_MIN_CHARS {
            let mut preview = canonical_args(args);
            if preview.chars().count() > STUB_ARGS_PREVIEW {
                preview = format!(
                    "{}...",
                    preview.chars().take(STUB_ARGS_PREVIEW).collect::<String>()
                );
            }
            let r = if !self.streak_first_id.is_empty() {
                format!(" (tool_call_id {})", self.streak_first_id)
            } else {
                String::new()
            };
            stub = format!(
                "[note: this result is byte-identical to the {tool} result earlier this turn{r}. Refer to that result; it has not changed. Args: {preview}]"
            );
        }
        (notice, stub)
    }

    fn cycle(&self) -> Option<(usize, usize)> {
        let len = self.history.len();
        for period in 2..=MAX_CYCLE_PERIOD {
            if len < period * IDENTICAL_NOTICE_AT {
                continue;
            }
            let mut laps = 1;
            loop {
                if len < period * (laps + 1) {
                    break;
                }
                let base = len - period * (laps + 1);
                let tail = len - period;
                let mut matched = true;
                for i in 0..period {
                    if self.history[base + i] != self.history[tail + i] {
                        matched = false;
                        break;
                    }
                }
                if !matched {
                    break;
                }
                laps += 1;
            }
            if laps >= IDENTICAL_NOTICE_AT {
                return Some((period, laps));
            }
        }
        None
    }
}
