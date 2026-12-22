use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::os::unix::io::AsRawFd;
use std::time::Duration;

use crate::codex_auth::{self, CodexModel, CodexTokens};
use crate::config::{load_settings, ConfigError, Settings, VERSION};
use crate::fs_util::atomic_write_str;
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
    let provider_label = match s.provider.as_str() {
        "codex" | "openai-codex" => "ChatGPT (Codex OAuth)",
        "deepseek" => "DeepSeek API",
        _ if s.is_local() => "Local server",
        _ => "OpenAI-compatible API",
    };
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
) -> Result<(bool, String), ConfigError> {
    println!("\n{}", term::paint(tty, "Reasoning effort:", &["bold"]));
    let mut default_idx = 1usize;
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
    println!(
        "  {}) {}",
        term::paint(tty, &off_idx.to_string(), &["cyan"]),
        term::paint(tty, "off", &["bold"])
    );
    println!(
        "{}",
        term::paint(tty, "     Disable reasoning tokens for fastest replies", &["dim"])
    );
    println!();
    let choice = prompt_choice(tty, "Choose reasoning", off_idx, default_idx)?;
    if choice == off_idx {
        Ok((false, default_effort.to_string()))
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
        pick_effort_from_list(tty, cols, &chosen_efforts, &chosen_default_effort)?
    };

    Ok((chosen_slug, thinking, effort))
}

fn pick_deepseek_model_and_effort(s: &Settings) -> Result<(String, bool, String), ConfigError> {
    let tty = term::stdout_is_tty();
    let cols = term::columns(tty);
    println!("{}", term::paint(tty, "Choose a DeepSeek model:", &["bold"]));
    let options = [
        ("deepseek-flash", "Default fast model"),
        ("deepseek-chat", "Standard everyday model"),
        ("deepseek-reasoner", "Deep thinking / reasoning model"),
    ];
    let mut def = 1usize;
    for (i, (slug, desc)) in options.iter().enumerate() {
        if s.provider == "deepseek" && s.model == *slug {
            def = i + 1;
        }
        println!(
            "  {}) {}",
            term::paint(tty, &(i + 1).to_string(), &["cyan"]),
            term::paint(tty, slug, &["bold"])
        );
        println!("     {}", term::paint(tty, desc, &["dim"]));
    }
    println!(
        "  {}) {}",
        term::paint(tty, "4", &["cyan"]),
        term::paint(tty, "Enter a custom model name", &["dim"])
    );
    println!();
    let c = prompt_choice(tty, "Choose model", 4, def)?;
    let model = match c {
        1 => "deepseek-flash".to_string(),
        2 => "deepseek-chat".to_string(),
        3 => "deepseek-reasoner".to_string(),
        _ => loop {
            let m = prompt_line(tty, "Model name", None)?;
            if !m.is_empty() {
                break m;
            }
        },
    };
    let ds_efforts = vec![
        ("low".to_string(), "Light reasoning".to_string()),
        ("high".to_string(), "Deep reasoning".to_string()),
        ("max".to_string(), "Maximum reasoning".to_string()),
    ];
    let default_eff = if model == "deepseek-reasoner" { "high" } else { "low" };
    let (thinking, effort) = pick_effort_from_list(tty, cols, &ds_efforts, default_eff)?;
    Ok((model, thinking, effort))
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
    } else if s.provider == "deepseek" {
        let (model, thinking, effort) = pick_deepseek_model_and_effort(s)?;
        write_config_updates(
            s,
            &[
                ("model", toml::Value::String(model)),
                ("thinking", toml::Value::Boolean(thinking)),
                ("reasoning_effort", toml::Value::String(effort)),
            ],
            &[],
        )?;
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
        let (thinking, effort) = pick_effort_from_list(tty, cols, &efforts, default_eff)?;
        write_config_updates(
            s,
            &[
                ("thinking", toml::Value::Boolean(thinking)),
                ("reasoning_effort", toml::Value::String(effort)),
            ],
            &[],
        )?;
    } else if s.provider == "deepseek" {
        let ds_efforts = vec![
            ("low".to_string(), "Light reasoning".to_string()),
            ("high".to_string(), "Deep reasoning".to_string()),
            ("max".to_string(), "Maximum reasoning".to_string()),
        ];
        let default_eff = if s.thinking {
            s.reasoning_effort.as_str()
        } else {
            "high"
        };
        let (thinking, effort) = pick_effort_from_list(tty, cols, &ds_efforts, default_eff)?;
        write_config_updates(
            s,
            &[
                ("thinking", toml::Value::Boolean(thinking)),
                ("reasoning_effort", toml::Value::String(effort)),
            ],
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

    println!("{}", term::paint(tty, "How do you want to connect?", &["bold"]));
    println!(
        "  {}) {}",
        term::paint(tty, "1", &["cyan"]),
        term::paint(tty, "Sign in with ChatGPT", &["bold"])
    );
    println!(
        "     {}",
        term::paint(tty, "Use your Plus/Pro allowance (no API key)", &["dim"])
    );
    println!(
        "  {}) {}",
        term::paint(tty, "2", &["cyan"]),
        term::paint(tty, "DeepSeek API key", &["bold"])
    );
    println!(
        "     {}",
        term::paint(tty, "Pay-as-you-go key from platform.deepseek.com", &["dim"])
    );
    println!(
        "  {}) {}",
        term::paint(tty, "3", &["cyan"]),
        term::paint(tty, "OpenAI / OpenAI-compatible API key", &["bold"])
    );
    println!(
        "     {}",
        term::paint(tty, "OpenAI, OpenRouter, or custom endpoint", &["dim"])
    );
    println!(
        "  {}) {}",
        term::paint(tty, "4", &["cyan"]),
        term::paint(tty, "Local model server", &["bold"])
    );
    println!(
        "     {}",
        term::paint(tty, "llama-server, Ollama, or LM Studio", &["dim"])
    );
    println!();

    let choice = prompt_choice(tty, "Choose option", 4, 1)?;
    match choice {
        1 => {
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
        2 => {
            let key = loop {
                let k = prompt_secret(tty, "DeepSeek API key")?;
                if !k.is_empty() {
                    break k;
                }
                eprintln!("  API key cannot be empty.");
            };
            save_key_file(s, "deepseek.key", &key)?;
            let (model, thinking, effort) = pick_deepseek_model_and_effort(s)?;
            write_config_updates(
                s,
                &[
                    ("provider", toml::Value::String("deepseek".to_string())),
                    ("base_url", toml::Value::String("https://api.deepseek.com".to_string())),
                    ("api_key_env", toml::Value::String("DEEPSEEK_API_KEY".to_string())),
                    ("api_key_file", toml::Value::String("deepseek.key".to_string())),
                    ("model", toml::Value::String(model)),
                    ("thinking", toml::Value::Boolean(thinking)),
                    ("reasoning_effort", toml::Value::String(effort)),
                ],
                &["profile"],
            )?;
        }
        3 => {
            println!("\n{}", term::paint(tty, "Choose endpoint:", &["bold"]));
            println!("  {}) OpenAI (https://api.openai.com/v1)", term::paint(tty, "1", &["cyan"]));
            println!("  {}) OpenRouter (https://openrouter.ai/api/v1)", term::paint(tty, "2", &["cyan"]));
            println!("  {}) Custom URL", term::paint(tty, "3", &["cyan"]));
            println!();
            let ep = prompt_choice(tty, "Choose endpoint", 3, 1)?;
            let (base_url, env_name, key_file, default_model) = match ep {
                1 => (
                    "https://api.openai.com/v1".to_string(),
                    "OPENAI_API_KEY",
                    "openai.key",
                    "gpt-4.1",
                ),
                2 => (
                    "https://openrouter.ai/api/v1".to_string(),
                    "OPENROUTER_API_KEY",
                    "openrouter.key",
                    "openai/gpt-4.1-mini",
                ),
                _ => {
                    let u = loop {
                        let cand = prompt_line(tty, "Base URL (e.g. https://api.example.com/v1)", None)?;
                        if let Ok(parsed) = url::Url::parse(&cand) {
                            if matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some() {
                                break cand;
                            }
                        }
                        eprintln!("  Please enter a valid http:// or https:// URL.");
                    };
                    (u, "OPENAI_API_KEY", "openai.key", "")
                }
            };
            let key = loop {
                let k = prompt_secret(tty, "API key")?;
                if !k.is_empty() {
                    break k;
                }
                eprintln!("  API key cannot be empty.");
            };
            save_key_file(s, key_file, &key)?;
            let def_opt = if default_model.is_empty() {
                None
            } else {
                Some(default_model)
            };
            let model = loop {
                let m = prompt_line(tty, "Model name", def_opt)?;
                if !m.is_empty() {
                    break m;
                }
            };
            write_config_updates(
                s,
                &[
                    ("provider", toml::Value::String("openai".to_string())),
                    ("base_url", toml::Value::String(base_url)),
                    ("api_key_env", toml::Value::String(env_name.to_string())),
                    ("api_key_file", toml::Value::String(key_file.to_string())),
                    ("model", toml::Value::String(model)),
                    ("thinking", toml::Value::Boolean(false)),
                ],
                &["profile"],
            )?;
        }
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
