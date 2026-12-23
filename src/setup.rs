use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::os::unix::io::AsRawFd;
use std::time::Duration;

use crate::codex_auth::{self, CodexModel, CodexTokens};
use crate::config::{load_settings, ConfigError, Settings, VERSION};
use crate::fs_util::atomic_write_str;
use crate::provider::ErrorKind;
use crate::providers::{self, Model, Provider, CUSTOM, CUSTOM_KEY_FILE};
use crate::term::{self, Spinner};

struct EchoGuard {
    fd: i32,
    saved: libc::termios,
}

impl EchoGuard {
    fn disable_echo() -> Option<Self> {
        let stdin = io::stdin();
        if !stdin.is_terminal() {
            return None;
        }
        let fd = stdin.as_raw_fd();
        let mut termios: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(fd, &mut termios) } != 0 {
            return None;
        }
        let saved = termios;
        termios.c_lflag &= !libc::ECHO;
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &termios) } != 0 {
            return None;
        }
        Some(Self { fd, saved })
    }
}

impl Drop for EchoGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = libc::tcsetattr(self.fd, libc::TCSANOW, &self.saved);
        }
    }
}

fn box_width(tty: bool) -> usize {
    let cols = term::columns(tty);
    if cols == 0 {
        48
    } else {
        cols.clamp(34, 56)
    }
}

pub fn print_banner(tty: bool, title: &str, subtitle: Option<&str>) {
    let use_color = term::color_on(tty);
    let w = box_width(tty);
    let inner = w.saturating_sub(2);
    let (tl, tr, bl, br, h, v) = if use_color {
        ("┌", "┐", "└", "┘", "─", "│")
    } else {
        ("+", "+", "+", "+", "-", "|")
    };
    let rule = h.repeat(inner);
    println!("\n{}", term::paint(tty, &format!("{tl}{rule}{tr}"), &["dim"]));
    let t_trunc: String = title.chars().take(inner.saturating_sub(2)).collect();
    let t_pad = inner.saturating_sub(t_trunc.chars().count() + 1);
    println!(
        "{} {}{}{}",
        term::paint(tty, v, &["dim"]),
        term::paint(tty, &t_trunc, &["bold", "cyan"]),
        " ".repeat(t_pad),
        term::paint(tty, v, &["dim"])
    );
    if let Some(sub) = subtitle {
        let s_trunc: String = sub.chars().take(inner.saturating_sub(2)).collect();
        let s_pad = inner.saturating_sub(s_trunc.chars().count() + 1);
        println!(
            "{} {}{}{}",
            term::paint(tty, v, &["dim"]),
            term::paint(tty, &s_trunc, &["dim"]),
            " ".repeat(s_pad),
            term::paint(tty, v, &["dim"])
        );
    }
    println!("{}\n", term::paint(tty, &format!("{bl}{rule}{br}"), &["dim"]));
}

pub fn print_ready_summary(s: &Settings, extra_hint: Option<&str>) {
    let tty = term::stdout_is_tty();
    let check = if term::color_on(tty) { "✓" } else { "OK" };
    let provider_label = providers::label(s);
    let reasoning_label = if s.thinking {
        s.reasoning_effort.as_str()
    } else {
        "off"
    };
    println!(
        "\n{} {}",
        term::paint(tty, check, &["bold", "green"]),
        term::paint(tty, "Ready!", &["bold"])
    );
    println!("  {}  {provider_label}", term::paint(tty, "Provider:", &["dim"]));
    println!("  {}     {}", term::paint(tty, "Model:", &["dim"]), term::paint(tty, &s.model, &["cyan"]));
    println!("  {} {reasoning_label}", term::paint(tty, "Reasoning:", &["dim"]));
    println!(
        "  {}    {}",
        term::paint(tty, "Config:", &["dim"]),
        term::paint(tty, &s.config_dir.join("config.toml").display().to_string(), &["dim"])
    );
    if let Some(hint) = extra_hint {
        println!("\n{}", term::paint(tty, hint, &["dim"]));
    }
    println!();
}

pub fn prompt_line(tty: bool, label: &str, default: Option<&str>) -> Result<String, ConfigError> {
    match default.filter(|d| !d.is_empty()) {
        Some(d) => print!(
            "{} {} ",
            term::paint(tty, label, &["bold"]),
            term::paint(tty, &format!("[{d}]:"), &["dim"])
        ),
        None => print!("{} ", term::paint(tty, &format!("{label}:"), &["bold"])),
    }
    let _ = io::stdout().flush();
    let mut buf = String::new();
    let n = io::stdin()
        .lock()
        .read_line(&mut buf)
        .map_err(|e| ConfigError(format!("input error: {e}")))?;
    if n == 0 {
        return Err(ConfigError("setup cancelled (EOF)".to_string()));
    }
    let trimmed = buf.trim();
    if trimmed.is_empty() {
        Ok(default.unwrap_or("").to_string())
    } else {
        Ok(trimmed.to_string())
    }
}

pub fn prompt_secret(tty: bool, label: &str) -> Result<String, ConfigError> {
    print!("{} ", term::paint(tty, &format!("{label}:"), &["bold"]));
    let _ = io::stdout().flush();
    let guard = EchoGuard::disable_echo();
    let mut buf = String::new();
    let n = io::stdin()
        .lock()
        .read_line(&mut buf)
        .map_err(|e| ConfigError(format!("input error: {e}")))?;
    drop(guard);
    if tty {
        println!();
    }
    if n == 0 {
        return Err(ConfigError("setup cancelled (EOF)".to_string()));
    }
    Ok(buf.trim().to_string())
}

pub fn prompt_choice(
    tty: bool,
    prompt: &str,
    count: usize,
    default_1based: usize,
) -> Result<usize, ConfigError> {
    loop {
        let def_str = default_1based.to_string();
        let ans = prompt_line(tty, prompt, Some(&def_str))?;
        if let Ok(n) = ans.parse::<usize>() {
            if n >= 1 && n <= count {
                return Ok(n);
            }
        }
        eprintln!(
            "{}",
            term::paint(
                term::stderr_is_tty(),
                &format!("  Please enter a number from 1 to {count}."),
                &["yellow"]
            )
        );
    }
}

/// Update `<config_dir>/config.toml` atomically while preserving unrelated user keys.
pub fn write_config_updates(
    s: &Settings,
    updates: &[(&str, toml::Value)],
    remove_keys: &[&str],
) -> Result<(), ConfigError> {
    let cfg_path = s.config_dir.join("config.toml");
    let mut table: toml::map::Map<String, toml::Value> = if cfg_path.exists() {
        let raw = fs::read_to_string(&cfg_path)
            .map_err(|e| ConfigError(format!("could not read {}: {e}", cfg_path.display())))?;
        let val: toml::Value = toml::from_str(&raw)
            .map_err(|e| ConfigError(format!("invalid {}: {e}", cfg_path.display())))?;
        val.as_table().cloned().unwrap_or_default()
    } else {
        toml::map::Map::new()
    };
    for k in remove_keys {
        table.remove(*k);
    }
    for (k, v) in updates {
        table.insert((*k).to_string(), v.clone());
    }
    let rendered = toml::to_string_pretty(&toml::Value::Table(table))
        .map_err(|e| ConfigError(format!("failed to encode config.toml: {e}")))?;
    atomic_write_str(&cfg_path, &rendered, 0o600, false)
        .map_err(|e| ConfigError(format!("failed to write {}: {e}", cfg_path.display())))?;
    Ok(())
}

pub(crate) fn save_key_file(s: &Settings, filename: &str, key: &str) -> Result<(), ConfigError> {
    let path = s.config_dir.join(filename);
    atomic_write_str(&path, &format!("{key}\n"), 0o600, false)
        .map_err(|e| ConfigError(format!("failed to save {}: {e}", path.display())))?;
    Ok(())
}

fn pick_effort_from_list(
    tty: bool,
    cols: usize,
    efforts: &[(String, String)],
    default_effort: &str,
    can_be_off: bool,
) -> Result<(bool, String), ConfigError> {
    println!("\n{}", term::paint(tty, "Reasoning effort:", &["bold"]));
    let mut default_idx = if can_be_off && default_effort == "off" { efforts.len() + 1 } else { 1 };
    for (i, (eff, desc)) in efforts.iter().enumerate() {
        let idx = i + 1;
        let is_def = eff == default_effort;
        if is_def {
            default_idx = idx;
        }
        let tag = if is_def {
            format!(" {}", term::paint(tty, "[default]", &["green"]))
        } else {
            String::new()
        };
        println!(
            "  {}) {}{}",
            term::paint(tty, &idx.to_string(), &["cyan"]),
            term::paint(tty, eff, &["bold"]),
            tag
        );
        if !desc.is_empty() {
            println!(
                "{}",
                term::paint(tty, &term::wrap(desc, cols, "     ", "     "), &["dim"])
            );
        }
    }
    let off_idx = efforts.len() + 1;
    if can_be_off {
        println!(
            "  {}) {}",
            term::paint(tty, &off_idx.to_string(), &["cyan"]),
            term::paint(tty, "off", &["bold"])
        );
        println!(
            "{}",
            term::paint(tty, "     Disable reasoning tokens for fastest replies", &["dim"])
        );
    }
    println!();
    let count = if can_be_off { off_idx } else { efforts.len() };
    let choice = prompt_choice(tty, "Choose reasoning", count, default_idx)?;
    if choice == off_idx {
        let keep = if default_effort == "off" { "medium" } else { default_effort };
        Ok((false, keep.to_string()))
    } else {
        Ok((true, efforts[choice - 1].0.clone()))
    }
}

pub(crate) fn default_codex_efforts() -> Vec<(String, String)> {
    vec![
        ("low".to_string(), "Fast responses with lighter reasoning".to_string()),
        ("medium".to_string(), "Balanced speed and depth for everyday tasks".to_string()),
        ("high".to_string(), "Greater reasoning depth for complex problems".to_string()),
        ("xhigh".to_string(), "Extra high reasoning depth".to_string()),
        ("max".to_string(), "Maximum reasoning depth".to_string()),
    ]
}

fn validate_effort_word(raw: &str) -> Result<(bool, String), ConfigError> {
    let low = raw.trim().to_ascii_lowercase();
    match low.as_str() {
        "off" | "none" | "false" => Ok((false, "medium".to_string())),
        "low" | "medium" | "high" | "xhigh" | "max" | "ultra" => Ok((true, low)),
        _ => Err(ConfigError(format!(
            "unknown reasoning effort '{raw}' (expected low, medium, high, xhigh, max, ultra, or off)"
        ))),
    }
}

pub fn pick_codex_model_and_effort(
    s: &Settings,
    access_token: &str,
    preset_model: Option<&str>,
    preset_effort: Option<&str>,
) -> Result<(String, bool, String), ConfigError> {
    if let (Some(pm), Some(pe)) = (preset_model, preset_effort) {
        let (thinking, effort) = validate_effort_word(pe)?;
        return Ok((pm.trim().to_string(), thinking, effort));
    }

    let tty = term::stdout_is_tty();
    let cols = term::columns(tty);
    let base_url = if s.is_codex() && !s.base_url.trim().is_empty() {
        s.base_url.as_str()
    } else {
        codex_auth::CODEX_BASE_URL
    };

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(20))
        .build();
    let spin = Spinner::new();
    spin.start("Fetching available models...");
    let fetched = codex_auth::fetch_models(&agent, base_url, access_token);
    spin.stop();

    let all_models: Vec<CodexModel> = match fetched {
        Ok(list) => list,
        Err(e) => {
            eprintln!(
                "{}",
                term::paint(
                    term::stderr_is_tty(),
                    &format!("  (could not fetch live model list: {e})"),
                    &["yellow"]
                )
            );
            Vec::new()
        }
    };

    let visible: Vec<&CodexModel> = {
        let v: Vec<&CodexModel> = all_models.iter().filter(|m| m.visible).collect();
        if v.is_empty() {
            all_models.iter().collect()
        } else {
            v
        }
    };

    let (chosen_slug, chosen_efforts, chosen_default_effort) = if let Some(pm) = preset_model {
        let pm = pm.trim().to_string();
        if let Some(m) = all_models.iter().find(|m| m.slug == pm) {
            let effs = if m.efforts.is_empty() {
                default_codex_efforts()
            } else {
                m.efforts.clone()
            };
            (pm, effs, m.default_effort.clone())
        } else {
            (pm, default_codex_efforts(), "medium".to_string())
        }
    } else if visible.is_empty() {
        let slug = loop {
            let def = if s.is_codex()
                && !s.model.is_empty()
                && !s.model.starts_with("deepseek")
            {
                Some(s.model.as_str())
            } else {
                None
            };
            let ans = prompt_line(tty, "Model slug (e.g. gpt-6-luna)", def)?;
            if !ans.is_empty() {
                break ans;
            }
            eprintln!("  Please enter a model slug.");
        };
        (slug, default_codex_efforts(), "medium".to_string())
    } else {
        println!("{}", term::paint(tty, "Choose a model:", &["bold"]));
        let mut default_idx = 1usize;
        for (i, m) in visible.iter().enumerate() {
            let idx = i + 1;
            let is_cur = s.is_codex() && m.slug == s.model;
            if is_cur {
                default_idx = idx;
            }
            let cur_mark = if is_cur {
                format!(" {}", term::paint(tty, "*current*", &["green"]))
            } else {
                String::new()
            };
            let head = if m.display_name == m.slug {
                format!(
                    "  {}) {}{}",
                    term::paint(tty, &idx.to_string(), &["cyan"]),
                    term::paint(tty, &m.slug, &["bold"]),
                    cur_mark
                )
            } else {
                format!(
                    "  {}) {} {}{}",
                    term::paint(tty, &idx.to_string(), &["cyan"]),
                    term::paint(tty, &m.display_name, &["bold"]),
                    term::paint(tty, &format!("({})", m.slug), &["dim"]),
                    cur_mark
                )
            };
            println!("{head}");
            if !m.description.is_empty() {
                println!(
                    "{}",
                    term::paint(tty, &term::wrap(&m.description, cols, "     ", "     "), &["dim"])
                );
            }
        }
        println!(
            "  {}) {}",
            term::paint(tty, "0", &["cyan"]),
            term::paint(tty, "Enter a custom model slug", &["dim"])
        );
        println!();

        let def_str = default_idx.to_string();
        let (slug, efforts, def_eff) = loop {
            let ans = prompt_line(tty, "Choose model (number or slug)", Some(&def_str))?;
            if ans == "0" {
                let custom = prompt_line(tty, "Model slug", None)?;
                if !custom.is_empty() {
                    break (custom, default_codex_efforts(), "medium".to_string());
                }
                continue;
            }
            if let Ok(n) = ans.parse::<usize>() {
                if n >= 1 && n <= visible.len() {
                    let m = visible[n - 1];
                    let effs = if m.efforts.is_empty() {
                        default_codex_efforts()
                    } else {
                        m.efforts.clone()
                    };
                    break (m.slug.clone(), effs, m.default_effort.clone());
                }
                eprintln!("  Please enter a number from 0 to {}, or a model slug.", visible.len());
                continue;
            }
            if let Some(m) = all_models.iter().find(|m| m.slug == ans) {
                let effs = if m.efforts.is_empty() {
                    default_codex_efforts()
                } else {
                    m.efforts.clone()
                };
                break (m.slug.clone(), effs, m.default_effort.clone());
            }
            if !ans.is_empty() && !ans.contains(char::is_whitespace) {
                break (ans, default_codex_efforts(), "medium".to_string());
            }
            eprintln!("  Please enter a number from 0 to {}, or a model slug.", visible.len());
        };
        (slug, efforts, def_eff)
    };

    let (thinking, effort) = if let Some(pe) = preset_effort {
        validate_effort_word(pe)?
    } else {
        pick_effort_from_list(tty, cols, &chosen_efforts, &chosen_default_effort, true)?
    };

    Ok((chosen_slug, thinking, effort))
}

fn say(tty: bool, text: &str, style: &[&str]) {
    println!("{}", term::paint(tty, text, style));
}

fn warn(text: &str) {
    eprintln!("{}", term::paint(term::stderr_is_tty(), &format!("  {text}"), &["yellow"]));
}

fn text(v: &str) -> toml::Value {
    toml::Value::String(v.to_string())
}

/// Where a service's key can be had now: the variable that holds it, or its file.
pub(crate) enum KeyPlace {
    File,
    Env,
}

pub(crate) fn key_place(s: &Settings, p: &Provider) -> Option<KeyPlace> {
    // Setup used to keep the key of any other service in openai.key; that one isn't OpenAI's.
    let anothers = s.api_key_file == p.key_file && providers::of(s).is_none_or(|now| now.id != p.id);
    if !anothers && fs::read_to_string(s.config_dir.join(p.key_file)).is_ok_and(|t| !t.trim().is_empty()) {
        return Some(KeyPlace::File);
    }
    std::env::var(p.key_env).is_ok_and(|v| !v.trim().is_empty()).then_some(KeyPlace::Env)
}

/// The config lines that point Chelus at a service. A key someone typed wins over one that an old
/// environment variable holds, so the variable is only named when there is no file.
pub(crate) fn service_lines(s: &Settings, p: &Provider) -> Vec<(&'static str, toml::Value)> {
    let env = if matches!(key_place(s, p), Some(KeyPlace::File)) { "" } else { p.key_env };
    vec![
        ("provider", text(p.id)),
        ("base_url", text(p.base_url)),
        ("api_key_env", text(env)),
        ("api_key_file", text(p.key_file)),
    ]
}

fn level_note(level: &str) -> &'static str {
    match level {
        "low" => "Light and quick",
        "medium" => "Balanced, for everyday tasks",
        "high" => "Deeper, for harder problems",
        "xhigh" => "Deeper still, slower",
        "max" => "As deep as it goes",
        _ => "",
    }
}

/// Asks how hard the model should think. Nothing is asked when it has no such setting.
fn pick_level(tty: bool, levels: &[String], now: Option<&str>) -> Result<(bool, String), ConfigError> {
    let has = |l: &str| levels.iter().any(|x| x == l);
    let on: Vec<(String, String)> =
        levels.iter().filter(|l| *l != "off").map(|l| (l.clone(), level_note(l).to_string())).collect();
    if on.is_empty() {
        return Ok((false, "medium".to_string()));
    }
    let first = ["medium", "low"].into_iter().find(|l| has(l)).unwrap_or("off");
    let default = now.filter(|l| has(l)).unwrap_or(first);
    pick_effort_from_list(tty, term::columns(tty), &on, default, has("off"))
}

const SHOWN: usize = 12;

/// A model from the service's own list: by number, by part of its name, or typed in full.
fn pick_from_models(
    tty: bool,
    models: &[Model],
    default: Option<&str>,
    typed: impl Fn(&str) -> Model,
) -> Result<Model, ConfigError> {
    let known = |id: &str| models.iter().find(|m| m.id == id).cloned();
    let mut shown: Vec<&Model> = models.iter().take(SHOWN).collect();
    let mut total = models.len();
    loop {
        if !shown.is_empty() {
            println!();
            say(tty, "Choose a model:", &["bold"]);
        }
        for (i, m) in shown.iter().enumerate() {
            let id = if m.name == m.id { String::new() } else { format!(" ({})", m.id) };
            println!(
                "  {}) {}{}",
                term::paint(tty, &(i + 1).to_string(), &["cyan"]),
                term::paint(tty, &m.name, &["bold"]),
                term::paint(tty, &id, &["dim"])
            );
        }
        if total > shown.len() {
            say(tty, &format!("  ... and {} more. Type part of a name to search them.", total - shown.len()), &["dim"]);
        }
        println!();
        let label = if shown.is_empty() { "Model name" } else { "Number, part of a name, or full model name" };
        let ans = loop {
            let a = prompt_line(tty, label, default)?;
            if !a.is_empty() {
                break a;
            }
            warn("Please enter a model.");
        };
        if let Some(m) = ans.parse::<usize>().ok().and_then(|n| shown.get(n.wrapping_sub(1))) {
            return Ok((*m).clone());
        }
        if let Some(m) = known(&ans) {
            return Ok(m);
        }
        if default == Some(ans.as_str()) || models.is_empty() {
            return Ok(typed(&ans));
        }
        let low = ans.to_ascii_lowercase();
        let hits: Vec<&Model> = models
            .iter()
            .filter(|m| m.id.to_ascii_lowercase().contains(&low) || m.name.to_ascii_lowercase().contains(&low))
            .collect();
        match hits.as_slice() {
            [] => {
                let yes = prompt_line(tty, &format!("'{ans}' isn't in the list. Use it anyway? (y/n)"), Some("n"))?;
                if yes.to_ascii_lowercase().starts_with('y') {
                    return Ok(typed(&ans));
                }
            }
            [one] => {
                println!("  {}", term::paint(tty, &one.id, &["cyan"]));
                return Ok((*one).clone());
            }
            _ => {
                total = hits.len();
                shown = hits.into_iter().take(SHOWN).collect();
            }
        }
    }
}

fn list_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(20))
        .build()
}

/// The service's models, once it has accepted the key. Err: it turned the key down.
fn fetch_models(p: Option<&Provider>, base: &str, key: &str) -> Result<Vec<Model>, String> {
    let http = list_agent();
    let spin = Spinner::new();
    spin.start("Fetching available models...");
    let got = providers::fetch_models(&http, p, base, key).and_then(|list| {
        // Only OpenRouter shows its list to anyone, so only there the key has to be asked about.
        if p.is_some_and(|p| p.id == "openrouter") {
            providers::key_works(&http, p, base, key)?;
        }
        Ok(list)
    });
    spin.stop();
    match got {
        Ok(Some(list)) if !list.is_empty() => Ok(list),
        Ok(_) => Ok(p.map(providers::usual_models).unwrap_or_default()),
        Err(e) if e.kind == ErrorKind::KeyRejected => Err(crate::compaction::redact(&e.message, true)),
        Err(e) => {
            warn(&format!("(could not fetch the list of models: {})", crate::compaction::redact(&e.message, true)));
            Ok(p.map(providers::usual_models).unwrap_or_default())
        }
    }
}

/// Model and thinking level for the service in the settings, or for one that is being set up.
fn pick_model_and_level(
    s: &Settings,
    p: Option<&'static Provider>,
    models: &[Model],
) -> Result<Vec<(&'static str, toml::Value)>, ConfigError> {
    let tty = term::stdout_is_tty();
    let configured = s.config_dir.join("config.toml").exists();
    let same = configured && !s.is_codex() && !s.is_local() && providers::of(s).map(|x| x.id) == p.map(|x| x.id);
    let current = Some(s.model.as_str()).filter(|m| same && !m.is_empty());
    let first = match p {
        Some(p) if p.id == "openrouter" || models.is_empty() || models.iter().any(|m| m.id == p.model) => Some(p.model),
        _ => models.first().map(|m| m.id.as_str()),
    };
    let m = pick_from_models(tty, models, current.or(first), |id| Model::named(p, id))?;
    let now = if s.thinking { s.reasoning_effort.as_str() } else { "off" };
    let (thinking, level) = pick_level(tty, &m.levels, Some(now).filter(|_| same))?;
    Ok(vec![
        ("model", text(&m.id)),
        ("thinking", toml::Value::Boolean(thinking)),
        ("reasoning_effort", text(&level)),
    ])
}

fn prompt_key(tty: bool, label: &str, can_keep: bool) -> Result<Option<String>, ConfigError> {
    loop {
        let k = prompt_secret(tty, label)?;
        if k.is_empty() && can_keep {
            return Ok(None);
        }
        if k.is_empty() {
            warn("API key cannot be empty.");
        } else if k.chars().any(|c| c.is_whitespace() || c.is_control() || !c.is_ascii()) {
            warn("That doesn't look like a key: it has spaces or odd characters in it.");
        } else {
            return Ok(Some(k));
        }
    }
}

fn set_up_service(s: &Settings, tty: bool, p: &'static Provider) -> Result<(), ConfigError> {
    println!();
    say(tty, &format!("Get a key at {}", p.key_url), &["dim"]);
    let mut place = key_place(s, p);
    let models = loop {
        let label = match place {
            Some(KeyPlace::File) => format!("{} API key (Enter keeps the saved one)", p.name),
            Some(KeyPlace::Env) => format!("{} API key (Enter uses ${})", p.name, p.key_env),
            None => format!("{} API key", p.name),
        };
        let typed = prompt_key(tty, &label, place.is_some())?;
        let key = match (&typed, &place) {
            (Some(k), _) => k.clone(),
            (None, Some(KeyPlace::Env)) => std::env::var(p.key_env).unwrap_or_default().trim().to_string(),
            (None, _) => fs::read_to_string(s.config_dir.join(p.key_file)).unwrap_or_default().trim().to_string(),
        };
        match fetch_models(Some(p), p.base_url, &key) {
            Ok(models) => {
                if let Some(k) = &typed {
                    save_key_file(s, p.key_file, k)?;
                }
                break models;
            }
            Err(e) => {
                warn(&format!("{} turned that key down: {e}", p.name));
                place = None;
            }
        }
    };
    let mut lines = service_lines(s, p);
    lines.extend(pick_model_and_level(s, Some(p), &models)?);
    write_config_updates(s, &lines, &["profile"])
}

fn set_up_custom(s: &Settings, tty: bool) -> Result<(), ConfigError> {
    let base = loop {
        let cand = prompt_line(tty, "Base URL (e.g. https://api.example.com/v1)", None)?;
        if let Ok(parsed) = url::Url::parse(&cand) {
            if matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some() {
                break cand.trim_end_matches('/').to_string();
            }
        }
        warn("Please enter a valid http:// or https:// URL.");
    };
    if let Some(p) = providers::by_address(&base) {
        println!("That's {}.", p.name);
        return set_up_service(s, tty, p);
    }
    let (key, models) = loop {
        let Some(key) = prompt_key(tty, "API key", false)? else {
            continue;
        };
        match fetch_models(None, &base, &key) {
            Ok(models) => break (key, models),
            Err(e) => warn(&format!("The service turned that key down: {e}")),
        }
    };
    save_key_file(s, CUSTOM_KEY_FILE, &key)?;
    let m = pick_from_models(tty, &models, None, |id| Model::named(None, id))?;
    let lines = [
        ("provider", text(CUSTOM)),
        ("base_url", text(&base)),
        ("api_key_env", text("")),
        ("api_key_file", text(CUSTOM_KEY_FILE)),
        ("model", text(&m.id)),
        ("thinking", toml::Value::Boolean(false)),
    ];
    write_config_updates(s, &lines, &["profile"])
}

pub fn pick_model_interactive(s: &Settings) -> Result<Settings, ConfigError> {
    let tty = term::stdout_is_tty();
    if s.is_codex() {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(20))
            .build();
        let token = codex_auth::get_valid_access_token(&agent, s, None, None)
            .map_err(|e| ConfigError(e.message))?;
        let (model, thinking, effort) = pick_codex_model_and_effort(s, &token, None, None)?;
        write_config_updates(
            s,
            &[
                ("model", toml::Value::String(model)),
                ("thinking", toml::Value::Boolean(thinking)),
                ("reasoning_effort", toml::Value::String(effort)),
            ],
            &[],
        )?;
    } else if let Some(p) = providers::of(s) {
        let key = crate::config::load_api_key(s)?;
        let models = fetch_models(Some(p), &s.base_url, &key).map_err(ConfigError)?;
        write_config_updates(s, &pick_model_and_level(s, Some(p), &models)?, &[])?;
    } else if !s.is_local() {
        let key = crate::config::load_api_key(s)?;
        let models = fetch_models(None, &s.base_url, &key).map_err(ConfigError)?;
        let m = pick_from_models(tty, &models, Some(&s.model), |id| Model::named(None, id))?;
        write_config_updates(s, &[("model", text(&m.id))], &[])?;
    } else {
        let model = prompt_line(tty, "Model name", Some(&s.model))?;
        let ans = prompt_line(tty, "Enable thinking/reasoning? (y/n)", Some(if s.thinking { "y" } else { "n" }))?;
        let thinking = matches!(ans.to_ascii_lowercase().as_str(), "y" | "yes" | "1" | "true");
        write_config_updates(
            s,
            &[
                ("model", toml::Value::String(model)),
                ("thinking", toml::Value::Boolean(thinking)),
            ],
            &[],
        )?;
    }
    let updated = load_settings()?;
    print_ready_summary(&updated, None);
    Ok(updated)
}

pub fn pick_reasoning_interactive(s: &Settings) -> Result<Settings, ConfigError> {
    let tty = term::stdout_is_tty();
    let cols = term::columns(tty);
    if s.is_codex() {
        let efforts = default_codex_efforts();
        let default_eff = if s.thinking {
            s.reasoning_effort.as_str()
        } else {
            "medium"
        };
        let (thinking, effort) = pick_effort_from_list(tty, cols, &efforts, default_eff, true)?;
        write_config_updates(
            s,
            &[
                ("thinking", toml::Value::Boolean(thinking)),
                ("reasoning_effort", toml::Value::String(effort)),
            ],
            &[],
        )?;
    } else if let Some(p) = providers::of(s) {
        let levels = Model::named(Some(p), &s.model).levels;
        if levels.iter().all(|l| l == "off") {
            println!("{} has no reasoning setting.", s.model);
            return Ok(s.clone());
        }
        let now = if s.thinking { s.reasoning_effort.as_str() } else { "off" };
        let (thinking, effort) = pick_level(tty, &levels, Some(now))?;
        write_config_updates(
            s,
            &[("thinking", toml::Value::Boolean(thinking)), ("reasoning_effort", text(&effort))],
            &[],
        )?;
    } else {
        let ans = prompt_line(
            tty,
            "Enable thinking/reasoning? (y/n)",
            Some(if s.thinking { "y" } else { "n" }),
        )?;
        let thinking = matches!(ans.to_ascii_lowercase().as_str(), "y" | "yes" | "1" | "true");
        write_config_updates(s, &[("thinking", toml::Value::Boolean(thinking))], &[])?;
    }
    let updated = load_settings()?;
    print_ready_summary(&updated, None);
    Ok(updated)
}

fn ensure_codex_tokens(s: &Settings, tty: bool) -> Result<CodexTokens, ConfigError> {
    let existing = codex_auth::load_tokens(s).ok().flatten();
    let cli_path = codex_auth::default_codex_cli_auth_path().filter(|p| p.is_file());

    if let Some(tok) = existing {
        println!("{}", term::paint(tty, "Already signed in to ChatGPT:", &["bold"]));
        println!(
            "{}\n",
            term::wrap(&codex_auth::token_summary(&tok), term::columns(tty), "  ", "  ")
        );
        let mut count = 2usize;
        println!("  {}) Keep current sign-in", term::paint(tty, "1", &["cyan"]));
        println!("  {}) Sign in with a different account (device code)", term::paint(tty, "2", &["cyan"]));
        if cli_path.is_some() {
            count = 3;
            println!("  {}) Import from ~/.codex/auth.json", term::paint(tty, "3", &["cyan"]));
        }
        println!();
        let c = prompt_choice(tty, "Choose", count, 1)?;
        if c == 1 {
            return Ok(tok);
        }
        if c == 3 {
            return codex_auth::import_codex_cli_tokens(s, cli_path.as_deref())
                .map_err(ConfigError);
        }
    } else if let Some(p) = cli_path {
        println!(
            "Found existing Codex CLI login at {}.",
            term::paint(tty, &p.display().to_string(), &["dim"])
        );
        println!("  {}) Sign in fresh with ChatGPT (device code)", term::paint(tty, "1", &["cyan"]));
        println!("  {}) Import from ~/.codex/auth.json", term::paint(tty, "2", &["cyan"]));
        println!();
        let c = prompt_choice(tty, "Choose", 2, 1)?;
        if c == 2 {
            return codex_auth::import_codex_cli_tokens(s, Some(&p)).map_err(ConfigError);
        }
    }

    codex_auth::login_interactive(s, None).map_err(ConfigError)
}

pub fn run_wizard(s: &Settings) -> Result<Settings, ConfigError> {
    let tty = term::stdout_is_tty();
    print_banner(
        tty,
        &format!("Chelus {VERSION} — Setup"),
        Some("Pick a provider, sign in, and choose a model."),
    );

    say(tty, "How do you want to connect?", &["bold"]);
    let others = [
        ("Sign in with ChatGPT", "Use your Plus/Pro allowance (no API key)"),
        ("Another OpenAI-compatible service", "Any address, with its own API key"),
        ("Local model server", "llama-server, Ollama, or LM Studio"),
    ];
    let all = providers::PROVIDERS.iter().map(|p| (p.name, p.note)).chain(others);
    for (i, (name, note)) in all.enumerate() {
        println!(
            "  {}) {} {}",
            term::paint(tty, &(i + 1).to_string(), &["cyan"]),
            term::paint(tty, name, &["bold"]),
            term::paint(tty, &format!("- {note}"), &["dim"])
        );
    }
    println!();

    let known = providers::PROVIDERS.len();
    let configured = s.config_dir.join("config.toml").exists();
    let now = match providers::of(s) {
        _ if s.is_codex() => known + 1,
        _ if s.is_local() => known + 3,
        Some(p) if configured => providers::PROVIDERS.iter().position(|x| x.id == p.id).unwrap_or(0) + 1,
        None if configured => known + 2,
        _ => 1,
    };
    let choice = prompt_choice(tty, "Choose option", known + others.len(), now)?;
    match choice.checked_sub(known) {
        None | Some(0) => set_up_service(s, tty, &providers::PROVIDERS[choice - 1])?,
        Some(1) => {
            let tokens = ensure_codex_tokens(s, tty)?;
            let check = if term::color_on(tty) { "✓" } else { "OK" };
            println!(
                "{} {}",
                term::paint(tty, check, &["bold", "green"]),
                term::paint(tty, "Signed in to ChatGPT!", &["bold"])
            );
            println!(
                "{}\n",
                term::wrap(&codex_auth::token_summary(&tokens), term::columns(tty), "  ", "  ")
            );
            let codex_settings = Settings {
                provider: "codex".to_string(),
                base_url: codex_auth::CODEX_BASE_URL.to_string(),
                model: if s.is_codex() {
                    s.model.clone()
                } else {
                    String::new()
                },
                ..s.clone()
            };
            let (model, thinking, effort) =
                pick_codex_model_and_effort(&codex_settings, &tokens.access_token, None, None)?;
            write_config_updates(
                s,
                &[
                    ("provider", toml::Value::String("codex".to_string())),
                    ("base_url", toml::Value::String(codex_auth::CODEX_BASE_URL.to_string())),
                    ("model", toml::Value::String(model)),
                    ("thinking", toml::Value::Boolean(thinking)),
                    ("reasoning_effort", toml::Value::String(effort)),
                ],
                &["profile"],
            )?;
        }
        Some(2) => set_up_custom(s, tty)?,
        _ => {
            let base_url = prompt_line(tty, "Local server URL", Some("http://127.0.0.1:8081/v1"))?;
            let model = prompt_line(tty, "Model name", Some("local"))?;
            let think_ans = prompt_line(tty, "Enable thinking? (y/n)", Some("y"))?;
            let thinking = matches!(think_ans.to_ascii_lowercase().as_str(), "y" | "yes" | "1" | "true");
            write_config_updates(
                s,
                &[
                    ("profile", toml::Value::String("local".to_string())),
                    ("provider", toml::Value::String("openai".to_string())),
                    ("base_url", toml::Value::String(base_url)),
                    ("model", toml::Value::String(model)),
                    ("thinking", toml::Value::Boolean(thinking)),
                ],
                &["api_key_env", "api_key_file"],
            )?;
        }
    }

    let updated = load_settings()?;
    print_ready_summary(
        &updated,
        Some("Switch model anytime with /model in chat or `chelus model`."),
    );
    crate::manage::seed_starter_skills_once(&updated, true);
    Ok(updated)
}
