use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::fs_util::{atomic_write_str, read_file_bounded};

pub const CPU_CACHE_PATH: &str = "/data/local/tmp/chelus-telemetry.json";
pub const DEFAULT_FIELDS: &[&str] = &["mem", "cpu", "bat"];
pub const ALLOWED_FIELDS: &[&str] = &["mem", "cpu", "bat", "swap", "up", "disk"];

fn compact(value: f64) -> String {
    let mut text = format!("{value:.1}");
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    if text == "-0" {
        "0".to_string()
    } else {
        text
    }
}

fn now_unix() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

#[derive(Debug, Clone)]
pub struct PrefEntry {
    pub enabled: bool,
    pub fields: Vec<String>,
}

pub struct StatsPreferences {
    path: PathBuf,
    values: HashMap<String, PrefEntry>,
    pub error: String,
}

impl StatsPreferences {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("telegram_stats.json");
        let mut prefs = Self {
            path,
            values: HashMap::new(),
            error: String::new(),
        };
        let raw = match read_file_bounded(&prefs.path, 1024 * 1024) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return prefs,
            Err(e) => {
                prefs.error = format!("Preferences unavailable ({e}); using default on.");
                return prefs;
            }
        };
        let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(&raw) else {
            prefs.error = "Preferences unavailable (invalid JSON); using default on.".to_string();
            return prefs;
        };
        let mut parsed = HashMap::new();
        for (k, v) in map {
            if k.is_empty() || !k.bytes().all(|b| b.is_ascii_digit()) {
                prefs.error =
                    "Preferences unavailable (invalid chat ID); using default on.".to_string();
                return prefs;
            }
            if let Some(b) = v.as_bool() {
                parsed.insert(
                    k,
                    PrefEntry {
                        enabled: b,
                        fields: DEFAULT_FIELDS.iter().map(|s| s.to_string()).collect(),
                    },
                );
                continue;
            }
            let Some(obj) = v.as_object() else {
                prefs.error =
                    "Preferences unavailable (invalid entry); using default on.".to_string();
                return prefs;
            };
            let Some(enabled) = obj.get("enabled").and_then(Value::as_bool) else {
                prefs.error =
                    "Preferences unavailable (invalid enabled flag); using default on.".to_string();
                return prefs;
            };
            let Some(arr) = obj.get("fields").and_then(Value::as_array) else {
                prefs.error =
                    "Preferences unavailable (invalid fields); using default on.".to_string();
                return prefs;
            };
            let mut seen = HashSet::new();
            let mut fields = Vec::with_capacity(arr.len());
            for item in arr {
                let Some(f) = item.as_str() else {
                    prefs.error =
                        "Preferences unavailable (invalid field); using default on.".to_string();
                    return prefs;
                };
                if !ALLOWED_FIELDS.contains(&f) || !seen.insert(f) {
                    prefs.error =
                        "Preferences unavailable (invalid fields); using default on.".to_string();
                    return prefs;
                }
                fields.push(f.to_string());
            }
            parsed.insert(k, PrefEntry { enabled, fields });
        }
        prefs.values = parsed;
        prefs
    }

    pub fn enabled(&self, chat_id: i64) -> bool {
        self.values
            .get(&chat_id.to_string())
            .map(|e| e.enabled)
            .unwrap_or(true)
    }

    pub fn fields(&self, chat_id: i64) -> Vec<String> {
        self.values
            .get(&chat_id.to_string())
            .map(|e| e.fields.clone())
            .unwrap_or_else(|| DEFAULT_FIELDS.iter().map(|s| s.to_string()).collect())
    }

    pub fn set(&mut self, chat_id: i64, enabled: bool) -> std::io::Result<()> {
        let fields = self.fields(chat_id);
        self.save(chat_id, enabled, fields)
    }

    pub fn update(&mut self, chat_id: i64, action: &str, fields: &[&str]) -> Result<(), String> {
        if !matches!(action, "add" | "remove" | "reset")
            || (action == "reset" && !fields.is_empty())
            || (action != "reset" && fields.is_empty())
            || fields.iter().any(|f| !ALLOWED_FIELDS.contains(f))
        {
            return Err("invalid stats command or fields".to_string());
        }
        if action == "reset" {
            let defs = DEFAULT_FIELDS.iter().map(|s| s.to_string()).collect();
            return self
                .save(chat_id, true, defs)
                .map_err(|e| format!("io: {e}"));
        }
        let mut current = self.fields(chat_id);
        if action == "add" {
            for f in fields {
                if !current.iter().any(|c| c == f) {
                    current.push((*f).to_string());
                }
            }
        } else {
            current.retain(|c| !fields.contains(&c.as_str()));
        }
        let mut ordered: Vec<String> = DEFAULT_FIELDS
            .iter()
            .filter(|f| current.iter().any(|c| c == **f))
            .map(|f| f.to_string())
            .collect();
        for c in current {
            if !DEFAULT_FIELDS.contains(&c.as_str()) {
                ordered.push(c);
            }
        }
        let en = self.enabled(chat_id);
        self.save(chat_id, en, ordered)
            .map_err(|e| format!("io: {e}"))
    }

    fn save(&mut self, chat_id: i64, enabled: bool, fields: Vec<String>) -> std::io::Result<()> {
        let mut next = self.values.clone();
        next.insert(chat_id.to_string(), PrefEntry { enabled, fields });
        let mut keys: Vec<&String> = next.keys().collect();
        keys.sort();
        let mut map = serde_json::Map::new();
        for k in keys {
            let e = &next[k];
            map.insert(
                k.clone(),
                json!({ "enabled": e.enabled, "fields": e.fields }),
            );
        }
        let body = serde_json::to_string(&Value::Object(map)).unwrap_or_else(|_| "{}".to_string());
        atomic_write_str(&self.path, &body, 0o600, false)?;
        self.values = next;
        self.error.clear();
        Ok(())
    }
}

pub struct RuntimeStats {
    workdir: PathBuf,
    sampled_at: Option<Instant>,
    metrics: HashMap<String, String>,
    details: Vec<String>,
    disk_at: Option<Instant>,
    disk_detail: String,
    cpu_timestamp: Option<f64>,
}

impl RuntimeStats {
    pub fn new(workdir: PathBuf) -> Self {
        Self {
            workdir,
            sampled_at: None,
            metrics: HashMap::new(),
            details: Vec::new(),
            disk_at: None,
            disk_detail: String::new(),
            cpu_timestamp: None,
        }
    }

    fn sample(&mut self) {
        let now = Instant::now();
        let cpu_fresh = self.cpu_timestamp.is_none_or(|ts| {
            let age = now_unix() - ts;
            (-5.0..=30.0).contains(&age)
        });
        if self
            .sampled_at
            .is_some_and(|t| now.duration_since(t).as_secs_f64() < 5.0)
            && cpu_fresh
        {
            return;
        }
        self.sampled_at = Some(now);
        let mut metrics = HashMap::new();
        let mut details = Vec::new();
        let mut values: HashMap<String, Option<u64>> = HashMap::new();
        let mut read_error = String::new();
        match fs::read_to_string("/proc/meminfo") {
            Ok(text) => {
                for line in text.lines() {
                    let Some((key, rest)) = line.split_once(':') else {
                        continue;
                    };
                    if !matches!(key, "MemTotal" | "MemAvailable" | "SwapTotal" | "SwapFree") {
                        continue;
                    }
                    let parts: Vec<&str> = rest.split_whitespace().collect();
                    let parsed = if parts.len() == 2 && parts[1] == "kB" {
                        parts[0].parse::<u64>().ok()
                    } else {
                        None
                    };
                    if values.contains_key(key) {
                        values.insert(key.to_string(), None);
                    } else {
                        values.insert(key.to_string(), parsed);
                    }
                }
            }
            Err(e) => {
                read_error = format!("cannot read /proc/meminfo ({e})");
            }
        }
        let scale = (1024u64 * 1024u64) as f64;
        for (label, total_key, free_key, tag) in [
            ("RAM", "MemTotal", "MemAvailable", "mem"),
            ("Swap", "SwapTotal", "SwapFree", "swap"),
        ] {
            let total = values.get(total_key).copied().flatten();
            let free = values.get(free_key).copied().flatten();
            match (read_error.is_empty(), total, free) {
                (true, Some(t), Some(f)) if f <= t && (label != "RAM" || t > 0) => {
                    metrics.insert(
                        tag.to_string(),
                        format!(
                            "{tag} {}/{}G",
                            compact((t - f) as f64 / scale),
                            compact(t as f64 / scale)
                        ),
                    );
                    details.push(format!("{total_key}={t} kB; {free_key}={f} kB."));
                }
                _ => {
                    let why = if read_error.is_empty() {
                        format!("missing, malformed or inconsistent {total_key}/{free_key}")
                    } else {
                        read_error.clone()
                    };
                    details.push(format!("{label} unavailable: {why}."));
                }
            }
        }

        self.cpu_timestamp = None;
        let mut cpu_parts = Vec::new();
        let mut bat_parts = Vec::new();
        let cache_res = read_file_bounded(Path::new(CPU_CACHE_PATH), 64 * 1024)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        match cache_res {
            Some(Value::Object(sample))
                if sample.get("version").and_then(Value::as_i64) == Some(1) =>
            {
                if let Some(ts) = sample.get("timestamp").and_then(Value::as_f64) {
                    let age = now_unix() - ts;
                    if ts.is_finite() && (-5.0..=30.0).contains(&age) {
                        self.cpu_timestamp = Some(ts);
                        for (key, label, unit, low, high) in [
                            ("cpu_percent", "CPU", "%", 0.0, 100.0),
                            ("cpu_temp_c", "CPU temp", "°C", -20.0, 150.0),
                        ] {
                            match sample.get(key).and_then(Value::as_f64) {
                                Some(v) if v.is_finite() && (low..=high).contains(&v) => {
                                    cpu_parts.push(if key == "cpu_percent" {
                                        format!("{}%", compact(v))
                                    } else {
                                        format!("{v:.0}°C")
                                    });
                                    details.push(format!("{key}={v} {unit}."));
                                }
                                _ => details.push(format!(
                                    "{label} unavailable: missing or invalid {key}."
                                )),
                            }
                        }
                        details.push(format!(
                            "CPU source: optional privileged cache {CPU_CACHE_PATH}; age {age:.0}s. CPU temperature: type 0/AP, not battery."
                        ));
                        for (key, unit, low, high) in [
                            ("battery_percent", "%", 0.0, 100.0),
                            ("battery_temp_c", "°C", -20.0, 100.0),
                        ] {
                            match sample.get(key).and_then(Value::as_f64) {
                                Some(v) if v.is_finite() && (low..=high).contains(&v) => {
                                    bat_parts.push(format!("{v:.0}{unit}"));
                                    details.push(format!("{key}={v} {unit}."));
                                }
                                _ => details.push(format!(
                                    "Battery unavailable: missing or invalid {key}."
                                )),
                            }
                        }
                        details.push("Battery source: dumpsys battery via optional privileged cache; independent of CPU thermal sensor.".to_string());
                        if let Some(up) = sample.get("uptime_seconds").and_then(Value::as_f64) {
                            if up.is_finite() && up >= 0.0 {
                                let mins = (up as u64) / 60;
                                metrics.insert(
                                    "up".to_string(),
                                    format!("up {}h{:02}", mins / 60, mins % 60),
                                );
                                details.push(format!("uptime_seconds={up} s; source: device uptime from optional privileged cache (not process lifetime)."));
                            } else {
                                details.push("Uptime unavailable: missing or invalid uptime_seconds.".to_string());
                            }
                        } else {
                            details.push(
                                "Uptime unavailable: missing or invalid uptime_seconds."
                                    .to_string(),
                            );
                        }
                    } else {
                        details.push("CPU unavailable: optional privileged cache missing, unreadable, malformed or stale.".to_string());
                        details.push("Battery and uptime unavailable: optional privileged cache missing, unreadable, malformed or stale.".to_string());
                    }
                }
            }
            _ => {
                details.push("CPU unavailable: optional privileged cache missing, unreadable, malformed or stale.".to_string());
                details.push("Battery and uptime unavailable: optional privileged cache missing, unreadable, malformed or stale.".to_string());
            }
        }
        if !cpu_parts.is_empty() {
            metrics.insert("cpu".to_string(), format!("cpu {}", cpu_parts.join(" - ")));
        }
        if !bat_parts.is_empty() {
            metrics.insert("bat".to_string(), format!("bat {}", bat_parts.join(" - ")));
        }
        if let Some(d) = self.metrics.remove("disk") {
            metrics.insert("disk".to_string(), d);
        }
        self.metrics = metrics;
        self.details = details;
    }

    fn sample_disk(&mut self) {
        let now = Instant::now();
        if self
            .disk_at
            .is_some_and(|t| now.duration_since(t).as_secs_f64() < 5.0)
        {
            return;
        }
        self.disk_at = Some(now);
        self.metrics.remove("disk");
        let Ok(cpath) = CString::new(self.workdir.to_string_lossy().as_bytes()) else {
            self.disk_detail = format!("Disk unavailable: invalid path {}", self.workdir.display());
            return;
        };
        let mut fs: libc::statvfs = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::statvfs(cpath.as_ptr(), &mut fs) };
        if rc != 0 {
            self.disk_detail = format!(
                "Disk unavailable: statvfs({}) failed.",
                self.workdir.display()
            );
            return;
        }
        let frsize = fs.f_frsize as u128;
        let blocks = fs.f_blocks as u128;
        let bfree = fs.f_bfree as u128;
        if frsize == 0 || blocks == 0 || bfree > blocks {
            self.disk_detail = format!(
                "Disk unavailable: inconsistent filesystem counters for {}.",
                self.workdir.display()
            );
            return;
        }
        let used = (blocks - bfree) * frsize;
        let total = blocks * frsize;
        let gib = (1024u128 * 1024 * 1024) as f64;
        self.metrics.insert(
            "disk".to_string(),
            format!(
                "disk {}/{}G",
                compact(used as f64 / gib),
                compact(total as f64 / gib)
            ),
        );
        self.disk_detail = format!(
            "Disk source: statvfs({}); used = {used} bytes; total = {total} bytes (actual containing filesystem).",
            self.workdir.display()
        );
    }

    pub fn footer(&mut self, fields: &[String]) -> String {
        if fields.is_empty() {
            return String::new();
        }
        self.sample();
        if fields.iter().any(|f| f == "disk") {
            self.sample_disk();
        }
        fields
            .iter()
            .filter_map(|f| self.metrics.get(f))
            .cloned()
            .collect::<Vec<_>>()
            .join(" | ")
    }

    pub fn info(&mut self, fields: &[String], show_path: bool) -> String {
        self.sample();
        self.sample_disk();
        let footer = fields
            .iter()
            .filter_map(|f| self.metrics.get(f))
            .cloned()
            .collect::<Vec<_>>()
            .join(" | ");
        let mut lines = Vec::new();
        if !footer.is_empty() {
            lines.push(footer);
        }
        lines.push(format!(
            "Selected fields: {}",
            if fields.is_empty() {
                "none".to_string()
            } else {
                fields.join(", ")
            }
        ));
        lines.push("RAM used = MemTotal - MemAvailable; total = MemTotal. Source: /proc/meminfo.".to_string());
        lines.push("Swap used = SwapTotal - SwapFree; total = SwapTotal. Source: /proc/meminfo.".to_string());
        lines.push("G = GiB (2^30 bytes); meminfo kB = KiB (2^10 bytes). Ratios and CPU percent: at most one decimal; temperatures/battery percent: rounded integers.".to_string());
        lines.push("Uptime: whole elapsed hours and minutes, minutes truncated (15h10 = 15 hours 10 minutes).".to_string());
        lines.push("Read cache: 5s monotonic; privileged cache age limit: 30s, future tolerance: 5s.".to_string());
        lines.extend(self.details.iter().cloned());
        if show_path {
            lines.push(self.disk_detail.clone());
        } else {
            lines.push("Disk source: statvfs on owner working directory (path hidden from guests).".to_string());
        }
        lines.join("\n")
    }
}
