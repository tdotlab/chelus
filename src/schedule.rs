use std::collections::BTreeSet;
use std::sync::OnceLock;

use chrono::{DateTime, Datelike, Duration, Local, LocalResult, NaiveDate, NaiveDateTime, TimeZone, Timelike};
use regex::Regex;
use serde_json::{json, Value};

pub const HELP: &str = "Schedules: '30m', 'every 2h', 'in 30m', 'every monday 9am', 'weekdays at 9am', '0 9 * * 1-5', or '2026-11-02T09:00'.";
pub const SEARCH_DAYS: i64 = 366 * 8;
const MAX_OFFSET_SECS: f64 = 100.0 * 365.25 * 86_400.0;

#[derive(Debug, Clone)]
pub struct ScheduleError(pub String);

impl std::fmt::Display for ScheduleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for ScheduleError {}

pub fn describe(ts: Option<f64>) -> String {
    let Some(t) = ts else {
        return "never".to_string();
    };
    if !t.is_finite() || t.abs() > 2.5e11 {
        return "invalid date".to_string();
    }
    DateTime::from_timestamp(t as i64, 0)
        .map(|dt| {
            dt.with_timezone(&Local)
                .format("%Y-%m-%d %H:%M %Z")
                .to_string()
        })
        .unwrap_or_else(|| "invalid date".to_string())
}

pub fn is_recurring(sched: &Value) -> bool {
    matches!(
        sched.get("kind").and_then(Value::as_str),
        Some("interval" | "cron")
    )
}

fn parse_duration_minutes(raw: &str) -> Option<u64> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?i)^(\d*)\s*(m|min|mins|minute|minutes|h|hr|hrs|hour|hours|d|day|days)$")
            .unwrap()
    });
    let t = raw.trim();
    let cap = re.captures(t)?;
    // Audit fix: reject bare unit with no digit if empty? Keep >=1 digit requirement for clarity
    let count_str = &cap[1];
    if count_str.is_empty() {
        return None;
    }
    let count: u64 = count_str.parse().ok()?;
    if count == 0 {
        return None;
    }
    let mult: u64 = match cap[2].to_ascii_lowercase().as_str() {
        "m" | "min" | "mins" | "minute" | "minutes" => 1,
        "h" | "hr" | "hrs" | "hour" | "hours" => 60,
        _ => 1440,
    };
    count.checked_mul(mult)
}

fn fmt_interval(minutes: u64) -> String {
    if minutes.is_multiple_of(1440) {
        format!("every {}d", minutes / 1440)
    } else if minutes.is_multiple_of(60) {
        format!("every {}h", minutes / 60)
    } else {
        format!("every {minutes}m")
    }
}

fn weekday_num(tok: &str) -> Option<u32> {
    match tok {
        "sun" | "sunday" => Some(0),
        "mon" | "monday" => Some(1),
        "tue" | "tues" | "tuesday" => Some(2),
        "wed" | "weds" | "wednesday" => Some(3),
        "thu" | "thur" | "thurs" | "thursday" => Some(4),
        "fri" | "friday" => Some(5),
        "sat" | "saturday" => Some(6),
        _ => None,
    }
}

fn parse_clock(text: &str) -> Option<(u32, u32)> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let t = text.trim().to_ascii_lowercase();
    match t.as_str() {
        "noon" | "midday" => return Some((12, 0)),
        "midnight" => return Some((0, 0)),
        _ => {}
    }
    // Audit fix: do NOT strip spaces between digits (prevents "1 2" -> "12"!).
    let re = RE.get_or_init(|| Regex::new(r"^(\d{1,2})(?::(\d{2}))?(?:\s*(am|pm))?$").unwrap());
    let cap = re.captures(&t)?;
    let mut h: u32 = cap[1].parse().ok()?;
    let m: u32 = cap.get(2).and_then(|x| x.as_str().parse().ok()).unwrap_or(0);
    if let Some(ap) = cap.get(3).map(|x| x.as_str()) {
        if !(1..=12).contains(&h) {
            return None;
        }
        h = (h % 12) + if ap == "pm" { 12 } else { 0 };
    }
    if h > 23 || m > 59 {
        return None;
    }
    Some((h, m))
}

fn natural_to_cron(rest: &str) -> Option<String> {
    let cleaned = rest.replace(',', " ");
    let tokens: Vec<String> = cleaned
        .split_whitespace()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    if tokens.is_empty() {
        return None;
    }
    let mut i = 0;
    let dow: String = match tokens[i].as_str() {
        "day" | "daily" | "everyday" => {
            i += 1;
            "*".to_string()
        }
        "weekday" | "weekdays" => {
            i += 1;
            "1-5".to_string()
        }
        "weekend" | "weekends" => {
            i += 1;
            "0,6".to_string()
        }
        first if weekday_num(first).is_some() => {
            let mut days: Vec<u32> = Vec::new();
            let mut expect_day = true;
            while i < tokens.len() {
                let tok = tokens[i].as_str();
                if tok == "and" {
                    // Audit fix: disallow leading/consecutive/trailing "and".
                    if expect_day || i + 1 >= tokens.len() || weekday_num(&tokens[i + 1]).is_none() {
                        return None;
                    }
                    expect_day = true;
                    i += 1;
                } else if let Some(d) = weekday_num(tok) {
                    if !expect_day && !days.is_empty() {
                        // Allow "mon wed 9am" as well as "mon and wed 9am".
                    }
                    if !days.contains(&d) {
                        days.push(d);
                    }
                    expect_day = false;
                    i += 1;
                } else {
                    break;
                }
            }
            if days.is_empty() || expect_day {
                return None;
            }
            days.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
        }
        _ => return None,
    };

    if i < tokens.len() && tokens[i] == "at" {
        i += 1;
    }
    if i >= tokens.len() {
        return None;
    }
    let clock_str = tokens[i..].join(" ");
    let (h, m) = parse_clock(&clock_str)?;
    Some(format!("{m} {h} * * {dow}"))
}

#[derive(Debug, Clone)]
pub struct CronExpr {
    minutes: BTreeSet<u32>,
    hours: BTreeSet<u32>,
    doms: BTreeSet<u32>,
    months: BTreeSet<u32>,
    dows: BTreeSet<u32>,
    dom_any: bool,
    dow_any: bool,
}

fn named_value(tok: &str, is_month: bool, is_dow: bool) -> Option<u32> {
    if !tok.is_empty() && tok.bytes().all(|b| b.is_ascii_digit()) {
        return tok.parse::<u32>().ok();
    }
    let low = tok.to_ascii_lowercase();
    if is_month {
        match low.as_str() {
            "jan" => Some(1),
            "feb" => Some(2),
            "mar" => Some(3),
            "apr" => Some(4),
            "may" => Some(5),
            "jun" => Some(6),
            "jul" => Some(7),
            "aug" => Some(8),
            "sep" => Some(9),
            "oct" => Some(10),
            "nov" => Some(11),
            "dec" => Some(12),
            _ => None,
        }
    } else if is_dow {
        match low.as_str() {
            "sun" => Some(0),
            "mon" => Some(1),
            "tue" => Some(2),
            "wed" => Some(3),
            "thu" => Some(4),
            "fri" => Some(5),
            "sat" => Some(6),
            _ => None,
        }
    } else {
        None
    }
}

fn parse_field(
    field: &str,
    low: u32,
    high: u32,
    is_month: bool,
    is_dow: bool,
) -> Result<BTreeSet<u32>, ScheduleError> {
    let mut vals = BTreeSet::new();
    for item in field.split(',') {
        if item.is_empty() {
            return Err(ScheduleError(format!("empty item in cron field '{field}'")));
        }
        // Audit fix: reject trailing slash like "1-5/" or "*/".
        let (rng, step) = if let Some((r, st_str)) = item.split_once('/') {
            if st_str.is_empty() || !st_str.bytes().all(|b| b.is_ascii_digit()) {
                return Err(ScheduleError(format!("bad step in cron field '{field}'")));
            }
            let st: u32 = st_str
                .parse()
                .map_err(|_| ScheduleError(format!("bad step in cron field '{field}'")))?;
            if st == 0 {
                return Err(ScheduleError(format!("cron step must be >= 1 in '{field}'")));
            }
            (r, st)
        } else {
            (item, 1)
        };

        let (start, end) = if rng == "*" {
            // Audit fix: for DOW `*` with step, use 0..=6 so `*/2` is Sun/Tue/Thu/Sat (not dup 7->0).
            (low, if is_dow { 6 } else { high })
        } else if let Some((a_s, b_s)) = rng.split_once('-') {
            let a = named_value(a_s, is_month, is_dow)
                .ok_or_else(|| ScheduleError(format!("bad cron value '{a_s}'")))?;
            let b = named_value(b_s, is_month, is_dow)
                .ok_or_else(|| ScheduleError(format!("bad cron value '{b_s}'")))?;
            if a < low || b > high || a > b {
                return Err(ScheduleError(format!("cron range '{rng}' out of bounds {low}..={high}")));
            }
            (a, b)
        } else {
            let v = named_value(rng, is_month, is_dow)
                .ok_or_else(|| ScheduleError(format!("bad cron value '{rng}'")))?;
            if v < low || v > high {
                return Err(ScheduleError(format!("cron value '{rng}' out of bounds {low}..={high}")));
            }
            // Audit fix: DOW `1/2` stops at 6 (Saturday), never wraps 7->0 (Sunday)!
            let end_v = if step > 1 {
                if is_dow && v < 7 {
                    6
                } else {
                    high
                }
            } else {
                v
            };
            (v, end_v)
        };

        let mut x = start;
        while x <= end {
            vals.insert(if is_dow { x % 7 } else { x });
            x = match x.checked_add(step) {
                Some(n) => n,
                None => break,
            };
        }
    }
    if vals.is_empty() {
        return Err(ScheduleError(format!("cron field '{field}' matches nothing")));
    }
    Ok(vals)
}

impl CronExpr {
    pub fn parse(expr: &str) -> Result<Self, ScheduleError> {
        let parts: Vec<&str> = expr.split_whitespace().collect();
        if parts.len() != 5 {
            return Err(ScheduleError(format!(
                "cron expression must have 5 fields, got '{}'",
                expr
            )));
        }
        Ok(Self {
            minutes: parse_field(parts[0], 0, 59, false, false)?,
            hours: parse_field(parts[1], 0, 23, false, false)?,
            doms: parse_field(parts[2], 1, 31, false, false)?,
            months: parse_field(parts[3], 1, 12, true, false)?,
            dows: parse_field(parts[4], 0, 7, false, true)?,
            dom_any: parts[2].starts_with('*'),
            dow_any: parts[4].starts_with('*'),
        })
    }

    fn matches_date(&self, d: NaiveDate) -> bool {
        if !self.months.contains(&d.month()) {
            return false;
        }
        let dom_ok = self.doms.contains(&d.day());
        let dow_num = d.weekday().num_days_from_sunday();
        let dow_ok = self.dows.contains(&dow_num);
        if !self.dom_any && !self.dow_any {
            dom_ok || dow_ok
        } else {
            dom_ok && dow_ok
        }
    }

    /// 64-bit, DST-safe next_after:
    /// - Never skips sub-hourly runs during fall-back repeated hour.
    /// - Maps spring-gap nonexistent wall times monotonically.
    /// - Never overflows 32-bit `time_t` (Audit fixes C6 & DST).
    pub fn next_after(&self, after_epoch: f64) -> Option<f64> {
        let base_secs = after_epoch.floor() as i64;
        let base_dt = DateTime::from_timestamp(base_secs, 0)?.with_timezone(&Local);
        let start_date = base_dt.date_naive();

        for day_offset in 0..=SEARCH_DAYS {
            let date = start_date.checked_add_signed(Duration::days(day_offset))?;
            if !self.matches_date(date) {
                continue;
            }
            for &h in &self.hours {
                for &m in &self.minutes {
                    let Some(ndt) = date.and_hms_opt(h, m, 0) else {
                        continue;
                    };
                    let cand_ts = match Local.from_local_datetime(&ndt) {
                        LocalResult::Single(dt) => dt.timestamp() as f64,
                        LocalResult::Ambiguous(early, late) => {
                            let e = early.timestamp() as f64;
                            let l = late.timestamp() as f64;
                            if e > after_epoch {
                                e
                            } else if l > after_epoch {
                                l
                            } else {
                                continue;
                            }
                        }
                        LocalResult::None => {
                            // Spring-forward gap: find the first valid instant at/after gap
                            // by advancing minute-by-minute up to 3h from ndt.
                            let mut probe = ndt;
                            let mut found = None;
                            for _ in 0..180 {
                                probe += Duration::minutes(1);
                                if let LocalResult::Single(dt) = Local.from_local_datetime(&probe) {
                                    found = Some(dt.timestamp() as f64);
                                    break;
                                }
                            }
                            match found {
                                Some(ts) => ts,
                                None => continue,
                            }
                        }
                    };
                    if cand_ts > after_epoch {
                        return Some(cand_ts);
                    }
                }
            }
        }
        None
    }
}

pub fn parse(raw: &str, now: f64) -> Result<Value, ScheduleError> {
    let original = raw.trim();
    if original.is_empty() {
        return Err(ScheduleError(format!("empty schedule. {HELP}")));
    }
    let lower = original.to_ascii_lowercase();

    // 1. Optional "every<ws>" prefix (handles tabs too — Audit fix).
    let (has_every, rest) = if let Some(first_ws) = lower.find(|c: char| c.is_ascii_whitespace()) {
        if &lower[..first_ws] == "every" {
            (true, original[first_ws..].trim())
        } else {
            (false, original)
        }
    } else {
        (false, original)
    };

    if let Some(expr) = natural_to_cron(rest) {
        if !has_every {
            // Audit fix: warn/still accept? Original accepted "weekdays at 9am" without "every".
            let parsed = CronExpr::parse(&expr)?;
            if parsed.next_after(now).is_none() {
                return Err(ScheduleError(format!("schedule '{original}' never matches any date")));
            }
            return Ok(json!({ "kind": "cron", "expr": expr, "display": original }));
        }
        let parsed = CronExpr::parse(&expr)?;
        if parsed.next_after(now).is_none() {
            return Err(ScheduleError(format!("schedule '{original}' never matches any date")));
        }
        return Ok(json!({ "kind": "cron", "expr": expr, "display": original }));
    }

    if has_every {
        if let Some(mins) = parse_duration_minutes(rest) {
            if (mins as f64) * 60.0 > MAX_OFFSET_SECS {
                return Err(ScheduleError(format!("interval '{original}' is too large")));
            }
            return Ok(json!({ "kind": "interval", "minutes": mins, "display": fmt_interval(mins) }));
        }
        return Err(ScheduleError(format!("could not parse schedule '{original}'. {HELP}")));
    }

    // 2. 5-field cron expression.
    let parts: Vec<&str> = original.split_whitespace().collect();
    if parts.len() == 5
        && parts
            .iter()
            .all(|p| p.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'*' | b',' | b'/' | b'-')))
    {
        let expr = parts.join(" ");
        let parsed = CronExpr::parse(&expr)?;
        if parsed.next_after(now).is_none() {
            return Err(ScheduleError(format!("cron '{expr}' never matches any date")));
        }
        return Ok(json!({ "kind": "cron", "expr": expr, "display": expr }));
    }

    // 3. `in <duration>` one-shot.
    if let Some(first_ws) = lower.find(|c: char| c.is_ascii_whitespace()) {
        if &lower[..first_ws] == "in" {
            let dur_str = original[first_ws..].trim();
            let Some(mins) = parse_duration_minutes(dur_str) else {
                return Err(ScheduleError(format!("could not parse duration '{dur_str}'. {HELP}")));
            };
            let secs = (mins as f64) * 60.0;
            if !secs.is_finite() || secs > MAX_OFFSET_SECS {
                return Err(ScheduleError(format!("duration '{dur_str}' is too far in the future. {HELP}")));
            }
            let run_at = now + secs;
            return Ok(json!({ "kind": "once", "run_at": run_at, "display": format!("once in {dur_str}") }));
        }
    }

    // 4. ISO-8601 timestamp (starts with YYYY-MM-DD).
    if original.len() >= 10
        && original.as_bytes()[0..4].iter().all(|b| b.is_ascii_digit())
        && original.as_bytes()[4] == b'-'
    {
        let ts = parse_iso_local_or_aware(original)?;
        return Ok(json!({
            "kind": "once",
            "run_at": ts,
            "display": format!("once at {}", DateTime::from_timestamp(ts as i64, 0).map(|d| d.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default())
        }));
    }

    // 5. Bare duration (recurring interval).
    if let Some(mins) = parse_duration_minutes(original) {
        if (mins as f64) * 60.0 > MAX_OFFSET_SECS {
            return Err(ScheduleError(format!("interval '{original}' is too large")));
        }
        return Ok(json!({ "kind": "interval", "minutes": mins, "display": fmt_interval(mins) }));
    }

    Err(ScheduleError(format!("could not parse schedule '{original}'. {HELP}")))
}

fn parse_iso_local_or_aware(raw: &str) -> Result<f64, ScheduleError> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return Ok(dt.timestamp() as f64);
    }
    let norm = raw.replace('t', "T").replace(' ', "T");
    for fmt in ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M"] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(&norm, fmt) {
            if let Some(dt) = Local.from_local_datetime(&ndt).earliest() {
                return Ok(dt.timestamp() as f64);
            }
        }
    }
    if let Ok(nd) = NaiveDate::parse_from_str(raw, "%Y-%m-%d") {
        if let Some(ndt) = nd.and_hms_opt(0, 0, 0) {
            if let Some(dt) = Local.from_local_datetime(&ndt).earliest() {
                return Ok(dt.timestamp() as f64);
            }
        }
    }
    Err(ScheduleError(format!("bad timestamp '{raw}'. {HELP}")))
}

pub fn next_run(sched: &Value, after: f64) -> Option<f64> {
    match sched.get("kind").and_then(Value::as_str)? {
        "once" => {
            let run_at = sched.get("run_at").and_then(Value::as_f64)?;
            if run_at > after {
                Some(run_at)
            } else {
                None
            }
        }
        "interval" => {
            let mins = sched.get("minutes").and_then(Value::as_u64)?;
            if mins == 0 {
                return None;
            }
            Some(after + (mins as f64) * 60.0)
        }
        "cron" => {
            let expr = sched.get("expr").and_then(Value::as_str)?;
            CronExpr::parse(expr).ok()?.next_after(after)
        }
        _ => None,
    }
}

pub fn period_seconds(sched: &Value, around: f64) -> Option<f64> {
    match sched.get("kind").and_then(Value::as_str)? {
        "interval" => sched.get("minutes").and_then(Value::as_u64).map(|m| (m as f64) * 60.0),
        "cron" => {
            let first = next_run(sched, around)?;
            let second = next_run(sched, first)?;
            Some((second - first).max(60.0))
        }
        _ => None,
    }
}

#[allow(dead_code)]
fn _keep_timelike() {
    let _ = Local::now().hour();
}
