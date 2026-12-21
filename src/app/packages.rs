//! Storage by layer, and adding or removing packages with the cost shown first.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

use super::base::{self, Package};
use super::errors::{AppError, Reply};
use crate::config::Settings;
use crate::guardrails::sha256_hex;
use crate::tools::{run_watched, Watch};

const LISTS_FRESH: Duration = Duration::from_secs(86_400);
const MARGIN: u64 = 20 * 1024 * 1024;
const PLAN_OUTPUT: usize = 4 * 1024 * 1024;
const APPLY_OUTPUT: usize = 16 * 1024 * 1024;

fn need_prefix() -> Result<PathBuf, AppError> {
    base::prefix().ok_or_else(|| AppError::new("unsupported", "There is no Linux base here (PREFIX isn't set)."))
}

fn downloads(prefix: &Path, s: &Settings) -> Vec<PathBuf> {
    vec![prefix.join("var/cache/apt"), prefix.join("var/lib/apt/lists"), s.cache_dir.clone()]
}

pub fn sizes(s: &Settings, app: u64, home: &Path) -> Reply {
    let prefix = base::prefix();
    let mut left = 0;
    let (mut added, mut linux) = (0, 0);
    if let Some(p) = &prefix {
        left = downloads(p, s).iter().map(|d| base::size_of(d, &[])).sum();
        added = base::packages(p).1.iter().map(|k| k.bytes).sum();
        let skip = [p.join("var/cache/apt"), p.join("var/lib/apt/lists")];
        let whole = base::size_of(p, &[&skip[0], &skip[1]]);
        added = added.min(whole);
        linux = whole - added;
    }
    let mut yours = vec![s.data_dir.clone(), s.config_dir.clone()];
    if !s.notes_root().starts_with(&s.data_dir) {
        yours.push(s.notes_root());
    }
    let own: u64 = yours.iter().map(|d| base::size_of(d, &[])).sum();
    let mut skip: Vec<&Path> = yours.iter().map(PathBuf::as_path).collect();
    skip.push(&s.cache_dir);
    if let Some(p) = &prefix {
        skip.push(p);
    }
    let files = base::size_of(home, &skip);
    let (free, total) = base::space(&s.data_dir).unwrap_or((0, 0));
    let layer = |id: &str, bytes: u64| json!({ "id": id, "bytes": bytes });
    Ok(json!({
        "layers": [
            layer("downloads", left), layer("packages", added), layer("base", linux),
            layer("app", app), layer("yours", own),
        ],
        "home_files": files, "free": free, "total": total,
    }))
}

/// Removes files under `dir` but keeps its folders, which apt expects to find.
fn empty(dir: &Path) -> u64 {
    let mut freed = 0;
    for e in walkdir::WalkDir::new(dir).follow_links(false).into_iter().filter_map(Result::ok) {
        if e.file_type().is_dir() || e.file_name() == "lock" {
            continue;
        }
        let bytes = e.metadata().map(|m| std::os::unix::fs::MetadataExt::blocks(&m) * 512).unwrap_or(0);
        if fs::remove_file(e.path()).is_ok() {
            freed += bytes;
        }
    }
    freed
}

pub fn clear(s: &Settings) -> Reply {
    let mut freed = 0;
    if let Some(p) = base::prefix() {
        for d in &downloads(&p, s)[..2] {
            freed += empty(d);
        }
    }
    freed += empty(&s.cache_dir.join("spill"));
    Ok(json!({ "freed": freed }))
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub id: String,
    action: String,
    names: Vec<String>,
    lean: bool,
    adds: Vec<Package>,
    removes: Vec<Package>,
    /// Extra apt options this plan was made with.
    auto: bool,
    grows: i64,
}

impl Plan {
    pub fn view(&self, s: &Settings) -> Value {
        let download: u64 = self.adds.iter().map(|p| p.download).sum();
        let free = need_prefix()
            .ok()
            .and_then(|p| base::space(&p))
            .or_else(|| base::space(&s.data_dir))
            .map_or(0, |f| f.0);
        let after = i128::from(free) - i128::from(self.grows);
        // While installing, the download and the unpacked files are both on the phone.
        let fits = after - i128::from(download) >= i128::from(MARGIN) || self.adds.is_empty();
        json!({
            "plan": self.id, "action": self.action, "names": self.names, "lean": self.lean,
            "download": download, "installed": self.grows, "free": free, "free_after": after.max(0) as u64,
            "fits": fits,
            "adds": self.adds.iter().map(base::view).collect::<Vec<_>>(),
            "removes": self.removes.iter().map(base::view).collect::<Vec<_>>(),
        })
    }
}

fn good_name(n: &str) -> bool {
    n.len() <= 100
        && n.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "+-.".contains(c))
}

fn apt(
    prefix: &Path,
    tool: &str,
    args: &[&str],
    timeout: f64,
    cap: usize,
    on_output: &mut dyn FnMut(&[u8]),
) -> Result<(i32, String), AppError> {
    let own = prefix.join("bin").join(tool);
    let program = if own.exists() { own.to_string_lossy().into_owned() } else { tool.to_string() };
    let mut env: Vec<(String, String)> = std::env::vars()
        .filter(|(k, _)| matches!(k.as_str(), "PATH" | "HOME" | "PREFIX" | "TMPDIR" | "LD_PRELOAD" | "LD_LIBRARY_PATH") || k.starts_with("ANDROID_") || k.starts_with("TERMUX"))
        .collect();
    env.push(("LC_ALL".to_string(), "C".to_string()));
    env.push(("DEBIAN_FRONTEND".to_string(), "noninteractive".to_string()));
    let never = AtomicBool::new(false);
    let mut watch = Watch { cancel: &never, on_output };
    let (code, out, err, _) = run_watched(&program, args, prefix, Some(&env), timeout, cap, Some(&mut watch))
        .map_err(|e| AppError::from_text(&e.0, "base_damaged"))?;
    let mut text = String::from_utf8_lossy(&out).into_owned();
    if code != 0 {
        text.push_str(&String::from_utf8_lossy(&err));
    }
    Ok((code, text))
}

fn apt_error(text: &str) -> AppError {
    let line = text
        .lines()
        .find(|l| l.starts_with("E:"))
        .map(|l| l[2..].trim())
        .unwrap_or("the package manager failed");
    let low = text.to_ascii_lowercase();
    if low.contains("unable to locate package") || low.contains("no installation candidate") {
        return AppError::not_found(line);
    }
    if low.contains("could not get lock") || low.contains("is another process using it") {
        return AppError::new("busy", "The package manager is already working.").with("detail", json!(line));
    }
    match super::errors::classify(text) {
        Some(_) => AppError::from_text(text, "failed").with("detail", json!(line)),
        None => AppError::new("failed", line),
    }
}

fn refresh(prefix: &Path) -> Result<(), AppError> {
    let newest = fs::read_dir(prefix.join("var/lib/apt/lists"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with("_Packages"))
        .filter_map(|e| e.metadata().ok()?.modified().ok())
        .max();
    let age = newest.and_then(|t| SystemTime::now().duration_since(t).ok());
    if newest.is_some() && age.is_none_or(|a| a < LISTS_FRESH) {
        return Ok(());
    }
    let (code, text) = apt(prefix, "apt-get", &["update"], 300.0, PLAN_OUTPUT, &mut |_| {})?;
    // An old list still gives an answer; with none at all there is nothing to go by.
    if newest.is_none() && (code != 0 || text.contains("Failed to fetch")) {
        return Err(apt_error(&text));
    }
    Ok(())
}

fn options<'a>(action: &str, lean: bool, auto: bool) -> Vec<&'a str> {
    if action == "install" {
        vec![if lean { "--no-install-recommends" } else { "--install-recommends" }, "install"]
    } else if auto {
        vec!["--auto-remove", "remove"]
    } else {
        vec!["remove"]
    }
}

/// Asks apt what it would do. Nothing changes on the phone except apt's own package lists.
pub fn plan(action: &str, names: &[String], lean: bool) -> Result<Plan, AppError> {
    if !matches!(action, "install" | "remove") {
        return Err(AppError::bad("action must be install or remove"));
    }
    if names.is_empty() || names.len() > 20 || !names.iter().all(|n| good_name(n)) {
        return Err(AppError::bad("names must be 1 to 20 package names"));
    }
    let prefix = need_prefix()?;
    if action == "install" {
        refresh(&prefix)?;
    }
    let (base_set, added) = base::packages(&prefix);
    let mut auto = action == "remove";
    let (ins, rem) = loop {
        let mut args = vec!["-s"];
        args.extend(options(action, lean, auto));
        args.push("--");
        args.extend(names.iter().map(String::as_str));
        let (code, text) = apt(&prefix, "apt-get", &args, 120.0, PLAN_OUTPUT, &mut |_| {})?;
        if code != 0 {
            return Err(apt_error(&text));
        }
        let (ins, rem) = steps(&text);
        let core = rem.iter().find(|r| base_set.iter().any(|b| b.name == **r));
        match core {
            None => break (ins, rem),
            // Tidying up may reach into the base; the packages that were asked for alone may not.
            Some(_) if auto => auto = false,
            Some(r) => {
                return Err(AppError::bad(format!("{r} is part of the Linux base and can't be removed.")));
            }
        }
    };
    if action == "remove" && rem.is_empty() {
        return Err(AppError::not_found(format!("{} isn't installed.", names.join(", "))));
    }
    let mut adds = Vec::new();
    if !ins.is_empty() {
        let wanted: Vec<String> = ins.iter().map(|(n, v)| format!("{n}={v}")).collect();
        let mut args = vec!["show", "--"];
        args.extend(wanted.iter().map(String::as_str));
        let (code, text) = apt(&prefix, "apt-cache", &args, 60.0, PLAN_OUTPUT, &mut |_| {})?;
        if code != 0 {
            return Err(apt_error(&text));
        }
        let known = base::records(&text);
        for (n, v) in &ins {
            let p = known
                .iter()
                .find(|(p, _)| p.name == *n && p.version == *v)
                .ok_or_else(|| AppError::new("failed", format!("the package manager gave no size for {n}")))?;
            adds.push(p.0.clone());
        }
    }
    let here = |n: &str| base_set.iter().chain(&added).find(|p| p.name == n);
    let removes: Vec<Package> = rem.iter().filter_map(|n| here(n).cloned()).collect();
    let before: u64 = adds.iter().filter_map(|p| here(&p.name)).chain(&removes).map(|p| p.bytes).sum();
    let after: u64 = adds.iter().map(|p| p.bytes).sum();
    let mut p = Plan {
        id: String::new(),
        action: action.to_string(),
        names: names.to_vec(),
        lean,
        adds,
        removes,
        auto,
        grows: after as i64 - before as i64,
    };
    let facts = json!([p.action, p.names, p.lean, p.auto,
        p.adds.iter().map(base::view).collect::<Vec<_>>(), p.removes.iter().map(base::view).collect::<Vec<_>>()]);
    p.id = format!("p_{}", &sha256_hex(&facts.to_string())[..16]);
    Ok(p)
}

/// `Inst name [old] (new …)` and `Remv name [old]` lines of a dry run.
fn steps(text: &str) -> (Vec<(String, String)>, Vec<String>) {
    let (mut ins, mut rem) = (Vec::new(), Vec::new());
    for l in text.lines() {
        let mut w = l.split_whitespace();
        match (w.next(), w.next()) {
            (Some("Inst"), Some(n)) => {
                let v = l.split_once('(').and_then(|(_, r)| r.split_whitespace().next()).unwrap_or("");
                ins.push((n.split(':').next().unwrap_or(n).to_string(), v.trim_end_matches(')').to_string()));
            }
            (Some("Remv"), Some(n)) => rem.push(n.split(':').next().unwrap_or(n).to_string()),
            _ => {}
        }
    }
    (ins, rem)
}

/// Does what a plan said, after making sure apt would still do exactly that.
/// If not, `changed` gets the plan as it is now.
pub fn apply(s: &Settings, p: &Plan, changed: &mut Option<Plan>, on_output: &mut dyn FnMut(&[u8])) -> Reply {
    let now = plan(&p.action, &p.names, p.lean)?;
    if now.id != p.id {
        let e = AppError::new("plan_changed", "What this would do has changed. Look at it again.")
            .with("plan", now.view(s));
        *changed = Some(now);
        return Err(e);
    }
    let view = now.view(s);
    if view["fits"] == false {
        return Err(AppError::new("phone_full", "There isn't enough room for this.")
            .with("needed", json!(view["download"].as_u64().unwrap_or(0) + p.grows.max(0) as u64 + MARGIN))
            .with("free", view["free"].clone()));
    }
    let prefix = need_prefix()?;
    let mut args = vec![
        "-y", "-q",
        "-o", "Dpkg::Options::=--force-confdef",
        "-o", "Dpkg::Options::=--force-confold",
    ];
    args.extend(options(&p.action, p.lean, p.auto));
    args.push("--");
    args.extend(p.names.iter().map(String::as_str));
    let (code, text) = apt(&prefix, "apt-get", &args, 3600.0, APPLY_OUTPUT, on_output)?;
    if code != 0 {
        return Err(apt_error(&text));
    }
    Ok(json!({ "plan": p.id, "done": true }))
}

pub fn list() -> Reply {
    let added = base::packages(&need_prefix()?).1;
    Ok(json!({ "packages": added.iter().map(base::view).collect::<Vec<_>>() }))
}
