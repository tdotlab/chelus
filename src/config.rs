use std::collections::HashSet;
use std::env;
use std::fmt;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use crate::fs_util::{expand_user, path_inside, realpath_lexically};
use crate::providers;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone)]
pub struct ConfigError(pub String);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for ConfigError {}

#[derive(Debug, Clone)]
pub struct Settings {
    pub profile: String,
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub api_key_env: String,
    pub api_key_file: String,
    pub thinking: bool,
    pub reasoning_effort: String,
    pub temperature: f64,
    pub max_tokens: i64,
    pub request_timeout: f64,
    pub request_deadline: f64,
    pub api_max_retries: i64,
    pub max_tokens_limit: i64,
    pub autorecover_cycles: i64,
    pub compaction: bool,
    pub max_iterations: i64,
    pub tool_output_chars: i64,
    pub shell_timeout: f64,
    pub read_file_bytes: i64,
    pub web: bool,
    pub web_chars: i64,
    pub history_chars: i64,
    pub skill_approval: String,
    pub review_interval: i64,
    pub curator: bool,
    pub memory: bool,
    pub memory_char_limit: i64,
    pub user_char_limit: i64,
    pub memory_review_interval: i64,
    pub session_search: bool,
    pub notes: bool,
    pub notes_dir: String,
    pub workdir: String,
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
}

impl Default for Settings {
    fn default() -> Self {
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        Self {
            profile: "full".to_string(),
            provider: "deepseek".to_string(),
            base_url: "https://api.deepseek.com".to_string(),
            model: "deepseek-flash".to_string(),
            api_key_env: "DEEPSEEK_API_KEY".to_string(),
            api_key_file: "deepseek.key".to_string(),
            thinking: false,
            reasoning_effort: "high".to_string(),
            temperature: -1.0,
            max_tokens: 2048,
            request_timeout: 60.0,
            request_deadline: 300.0,
            api_max_retries: 3,
            max_tokens_limit: 32768,
            autorecover_cycles: 5,
            compaction: true,
            max_iterations: 8,
            tool_output_chars: 6000,
            shell_timeout: 120.0,
            read_file_bytes: 65536,
            web: true,
            web_chars: 8000,
            history_chars: 40000,
            skill_approval: "ask".to_string(),
            review_interval: 10,
            curator: true,
            memory: true,
            memory_char_limit: 2200,
            user_char_limit: 1375,
            memory_review_interval: 10,
            session_search: true,
            notes: true,
            notes_dir: String::new(),
            workdir: home.to_string_lossy().into_owned(),
            config_dir: default_config_dir(),
            data_dir: default_data_dir(),
            cache_dir: default_cache_dir(),
        }
    }
}

impl Settings {
    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("history.sqlite3")
    }

    pub fn persona_path(&self) -> PathBuf {
        self.config_dir.join("persona.md")
    }

    pub fn persona_local_path(&self) -> PathBuf {
        self.config_dir.join("persona-local.md")
    }

    pub fn notes_root(&self) -> PathBuf {
        let raw = self.notes_dir.trim();
        if raw.is_empty() {
            return self.data_dir.join("notes");
        }
        let p = expand_user(raw);
        if p.is_absolute() {
            p
        } else {
            Path::new(&self.workdir).join(p)
        }
    }

    pub fn is_local(&self) -> bool {
        self.profile == "local"
    }

    pub fn is_codex(&self) -> bool {
        matches!(self.provider.as_str(), "codex" | "openai-codex")
    }
}

fn home_dir() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

fn migrate_dir(old: PathBuf, new: PathBuf) -> PathBuf {
    let old_is_sym = fs::symlink_metadata(&old)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    if new.exists() || !old.is_dir() || old_is_sym {
        return if new.exists() || !old.is_dir() {
            new
        } else {
            old
        };
    }
    if let Some(parent) = new.parent() {
        if fs::create_dir_all(parent).is_err() {
            return old;
        }
    }
    if fs::rename(&old, &new).is_err() {
        return if new.exists() { new } else { old };
    }
    let _ = symlink(&new, &old);
    new
}

fn resolve_env_dir(suffix: &str, parent: PathBuf) -> PathBuf {
    for prefix in ["CHELUS_", "CHELYS_"] {
        let var = format!("{prefix}{suffix}");
        if let Ok(val) = env::var(&var) {
            if !val.is_empty() {
                return PathBuf::from(val);
            }
        }
    }
    migrate_dir(parent.join("chelys"), parent.join("chelus"))
}

fn default_config_dir() -> PathBuf {
    resolve_env_dir("CONFIG_DIR", home_dir().join(".config"))
}

fn default_data_dir() -> PathBuf {
    resolve_env_dir("DATA_DIR", home_dir().join(".local").join("share"))
}

fn default_cache_dir() -> PathBuf {
    if let Ok(val) = env::var("CHELUS_CACHE_DIR") {
        if !val.is_empty() {
            return PathBuf::from(val);
        }
    }
    home_dir().join(".cache").join("chelus")
}

pub fn apply_profile(s: &mut Settings, given: &HashSet<String>) {
    if s.profile == "local" {
        macro_rules! def {
            ($field:ident, $val:expr) => {
                if !given.contains(stringify!($field)) {
                    s.$field = $val;
                }
            };
        }
        def!(provider, "openai".to_string());
        def!(base_url, "http://127.0.0.1:8081/v1".to_string());
        def!(model, "local".to_string());
        def!(thinking, true);
        def!(api_key_env, String::new());
        def!(api_key_file, "local.key".to_string());
        def!(max_tokens, 1536);
        def!(max_tokens_limit, 2048);
        def!(request_timeout, 900.0);
        def!(request_deadline, 1800.0);
        def!(api_max_retries, 1);
        def!(autorecover_cycles, 0);
        def!(compaction, false);
        def!(max_iterations, 6);
        def!(tool_output_chars, 2000);
        def!(history_chars, 8000);
        if !given.contains("temperature") {
            s.temperature = if s.thinking { 0.6 } else { 0.2 };
        }
    }
    if s.profile == "codex" || s.is_codex() {
        if s.profile == "codex" && !given.contains("provider") {
            s.provider = "codex".to_string();
        }
        if !given.contains("base_url") {
            s.base_url = crate::codex_auth::CODEX_BASE_URL.to_string();
        }
        if !given.contains("model") {
            s.model = crate::codex_auth::CODEX_DEFAULT_MODEL.to_string();
        }
        if !given.contains("thinking") {
            s.thinking = true;
        }
        if !given.contains("reasoning_effort") {
            s.reasoning_effort = "medium".to_string();
        }
    }
    apply_provider(s, given);
}

/// Fills in what a service known by name needs, wherever the config file is silent.
fn apply_provider(s: &mut Settings, given: &HashSet<String>) {
    if s.is_local() || s.is_codex() || s.provider == "deepseek" {
        return;
    }
    macro_rules! def {
        ($field:ident, $val:expr) => {
            if !given.contains(stringify!($field)) {
                s.$field = $val;
            }
        };
    }
    if s.provider == providers::CUSTOM {
        def!(base_url, String::new());
        def!(api_key_env, String::new());
        def!(api_key_file, providers::CUSTOM_KEY_FILE.to_string());
        return;
    }
    if s.provider != "openai" {
        if let Some(p) = providers::find(&s.provider) {
            def!(base_url, p.base_url.to_string());
            def!(api_key_env, p.key_env.to_string());
            def!(api_key_file, p.key_file.to_string());
            def!(model, p.model.to_string());
            let (on, level) = providers::first_level(providers::levels(p, &s.model));
            def!(thinking, on);
            def!(reasoning_effort, level.to_string());
        }
    }
    if let Some(p) = providers::of(s) {
        // Thinking takes room and time.
        def!(max_tokens, p.max_tokens);
        def!(request_timeout, 300.0);
        def!(request_deadline, 1800.0);
    }
}

fn expect_str(val: &toml::Value, key: &str, path: &Path) -> Result<String, ConfigError> {
    val.as_str().map(|s| s.to_string()).ok_or_else(|| {
        ConfigError(format!(
            "setting '{key}' in {} should be str",
            path.display()
        ))
    })
}

fn expect_bool(val: &toml::Value, key: &str, path: &Path) -> Result<bool, ConfigError> {
    val.as_bool().ok_or_else(|| {
        ConfigError(format!(
            "setting '{key}' in {} should be bool",
            path.display()
        ))
    })
}

fn expect_int(val: &toml::Value, key: &str, path: &Path) -> Result<i64, ConfigError> {
    val.as_integer().ok_or_else(|| {
        ConfigError(format!(
            "setting '{key}' in {} should be int",
            path.display()
        ))
    })
}

fn expect_float(val: &toml::Value, key: &str, path: &Path) -> Result<f64, ConfigError> {
    match val {
        toml::Value::Float(f) if f.is_finite() => Ok(*f),
        toml::Value::Integer(i) => Ok(*i as f64),
        _ => Err(ConfigError(format!(
            "setting '{key}' in {} should be float",
            path.display()
        ))),
    }
}

pub fn load_settings() -> Result<Settings, ConfigError> {
    let mut s = Settings::default();
    let path = s.config_dir.join("config.toml");
    let mut given = HashSet::new();
    if path.exists() {
        let text = fs::read_to_string(&path)
            .map_err(|e| ConfigError(format!("could not read {}: {e}", path.display())))?;
        let table: toml::Table = text
            .parse()
            .map_err(|e| ConfigError(format!("could not read {}: {e}", path.display())))?;
        for (key, val) in table {
            given.insert(key.clone());
            match key.as_str() {
                "profile" => s.profile = expect_str(&val, &key, &path)?,
                "provider" => s.provider = expect_str(&val, &key, &path)?,
                "base_url" => s.base_url = expect_str(&val, &key, &path)?,
                "model" => s.model = expect_str(&val, &key, &path)?,
                "api_key_env" => s.api_key_env = expect_str(&val, &key, &path)?,
                "api_key_file" => s.api_key_file = expect_str(&val, &key, &path)?,
                "thinking" => s.thinking = expect_bool(&val, &key, &path)?,
                "reasoning_effort" => s.reasoning_effort = expect_str(&val, &key, &path)?,
                "temperature" => s.temperature = expect_float(&val, &key, &path)?,
                "max_tokens" => s.max_tokens = expect_int(&val, &key, &path)?,
                "request_timeout" => s.request_timeout = expect_float(&val, &key, &path)?,
                "request_deadline" => s.request_deadline = expect_float(&val, &key, &path)?,
                "api_max_retries" => s.api_max_retries = expect_int(&val, &key, &path)?,
                "max_tokens_limit" => s.max_tokens_limit = expect_int(&val, &key, &path)?,
                "autorecover_cycles" => s.autorecover_cycles = expect_int(&val, &key, &path)?,
                "compaction" => s.compaction = expect_bool(&val, &key, &path)?,
                "max_iterations" => s.max_iterations = expect_int(&val, &key, &path)?,
                "tool_output_chars" => s.tool_output_chars = expect_int(&val, &key, &path)?,
                "shell_timeout" => s.shell_timeout = expect_float(&val, &key, &path)?,
                "read_file_bytes" => s.read_file_bytes = expect_int(&val, &key, &path)?,
                "web" => s.web = expect_bool(&val, &key, &path)?,
                "web_chars" => s.web_chars = expect_int(&val, &key, &path)?,
                "history_chars" => s.history_chars = expect_int(&val, &key, &path)?,
                "skill_approval" => s.skill_approval = expect_str(&val, &key, &path)?,
                "review_interval" => s.review_interval = expect_int(&val, &key, &path)?,
                "curator" => s.curator = expect_bool(&val, &key, &path)?,
                "memory" => s.memory = expect_bool(&val, &key, &path)?,
                "memory_char_limit" => s.memory_char_limit = expect_int(&val, &key, &path)?,
                "user_char_limit" => s.user_char_limit = expect_int(&val, &key, &path)?,
                "memory_review_interval" => {
                    s.memory_review_interval = expect_int(&val, &key, &path)?
                }
                "session_search" => s.session_search = expect_bool(&val, &key, &path)?,
                "notes" => s.notes = expect_bool(&val, &key, &path)?,
                "notes_dir" => s.notes_dir = expect_str(&val, &key, &path)?,
                "workdir" => s.workdir = expect_str(&val, &key, &path)?,
                _ => {
                    return Err(ConfigError(format!(
                        "unknown setting '{key}' in {}",
                        path.display()
                    )));
                }
            }
        }
    }
    if s.profile != "full" && s.profile != "local" {
        return Err(ConfigError(format!(
            "profile in {} must be \"full\" or \"local\"",
            path.display()
        )));
    }
    apply_profile(&mut s, &given);
    validate_settings(&s, &path)?;
    Ok(s)
}

pub fn validate_settings(s: &Settings, path: &Path) -> Result<(), ConfigError> {
    let p = path.display();
    if s.skill_approval != "ask" && s.skill_approval != "off" {
        return Err(ConfigError(format!(
            "skill_approval in {p} must be \"ask\" or \"off\""
        )));
    }
    if !s.is_codex() && !providers::is_known(&s.provider) {
        let names: Vec<&str> = providers::PROVIDERS.iter().map(|p| p.id).collect();
        return Err(ConfigError(format!(
            "provider in {p} must be codex, custom, or one of: {}",
            names.join(", ")
        )));
    }
    if s.base_url.trim().is_empty() {
        return Err(ConfigError(format!("base_url is missing in {p}: provider \"{}\" needs the service's address", s.provider)));
    }
    // A key must not end up at another service because only one of the two lines was changed.
    let own = providers::find(&s.provider).filter(|p| !matches!(p.id, "deepseek" | "openai"));
    if let (Some(own), Some(other), false) = (own, providers::by_address(&s.base_url), s.is_local()) {
        if own.id != other.id {
            return Err(ConfigError(format!(
                "provider in {p} is \"{}\", but base_url is {}'s address. Run `chelus setup`, or remove base_url",
                s.provider, other.name
            )));
        }
    }
    let key_file_ok = !s.api_key_file.is_empty()
        && Path::new(&s.api_key_file).file_name().map(|n| n.to_string_lossy().into_owned())
            == Some(s.api_key_file.clone())
        && s.api_key_file != "."
        && s.api_key_file != "..";
    if !key_file_ok {
        return Err(ConfigError(format!(
            "api_key_file in {p} must be a plain file name in {}",
            s.config_dir.display()
        )));
    }
    if !matches!(
        s.reasoning_effort.as_str(),
        "low" | "medium" | "high" | "xhigh" | "max" | "ultra"
    ) {
        return Err(ConfigError(format!(
            "reasoning_effort in {p} must be \"low\", \"medium\", \"high\", \"xhigh\", \"max\", or \"ultra\""
        )));
    }
    // Audit fix: validate numeric bounds.
    let pos_ints = [
        ("max_tokens", s.max_tokens),
        ("max_tokens_limit", s.max_tokens_limit),
        ("max_iterations", s.max_iterations),
        ("tool_output_chars", s.tool_output_chars),
        ("history_chars", s.history_chars),
        ("memory_char_limit", s.memory_char_limit),
        ("user_char_limit", s.user_char_limit),
        ("web_chars", s.web_chars),
    ];
    for (name, val) in pos_ints {
        if val <= 0 {
            return Err(ConfigError(format!("{name} in {p} must be > 0")));
        }
    }
    let nn_ints = [
        ("api_max_retries", s.api_max_retries),
        ("autorecover_cycles", s.autorecover_cycles),
        ("review_interval", s.review_interval),
        ("memory_review_interval", s.memory_review_interval),
    ];
    for (name, val) in nn_ints {
        if val < 0 {
            return Err(ConfigError(format!("{name} in {p} must be >= 0")));
        }
    }
    for (name, val) in [
        ("request_timeout", s.request_timeout),
        ("request_deadline", s.request_deadline),
        ("shell_timeout", s.shell_timeout),
    ] {
        if !val.is_finite() || val <= 0.0 {
            return Err(ConfigError(format!("{name} in {p} must be > 0")));
        }
    }
    if !s.notes_dir.trim().is_empty() {
        let root = realpath_lexically(&s.notes_root())
            .map_err(|e| ConfigError(format!("invalid notes_dir in {p}: {e}")))?;
        let home = home_dir();
        // Audit fix: also protect data_dir from being swallowed by notes_dir.
        for other in [
            PathBuf::from(&s.workdir),
            s.config_dir.clone(),
            s.data_dir.clone(),
            home,
        ] {
            if let Ok(o) = realpath_lexically(&other) {
                if path_inside(&o, &root) {
                    return Err(ConfigError(format!(
                        "notes_dir in {p} must be its own folder, not {} or a folder that holds it",
                        other.display()
                    )));
                }
            }
        }
    }
    Ok(())
}

/// Env var wins, then the key file. Never logged or printed. Local profile may omit the key.
/// For ChatGPT/Codex OAuth (`provider = "codex"`), verifies saved OAuth tokens exist.
pub fn load_api_key(s: &Settings) -> Result<String, ConfigError> {
    if s.is_codex() {
        if let Ok(tok) = env::var("CHELUS_CODEX_ACCESS_TOKEN") {
            if !tok.trim().is_empty() {
                return Ok(String::new());
            }
        }
        match crate::codex_auth::load_tokens(s) {
            Ok(Some(_)) => return Ok(String::new()),
            Ok(None) => {
                return Err(ConfigError(
                    "not signed in to ChatGPT/Codex yet. Run `chelus setup` or `chelus login` (or `chelus login --import`)."
                        .to_string(),
                ));
            }
            Err(e) => return Err(ConfigError(format!("invalid Codex auth file: {e}"))),
        }
    }
    if !s.api_key_env.is_empty() {
        if let Ok(val) = env::var(&s.api_key_env) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.to_string());
            }
        }
    }
    let path = s.config_dir.join(&s.api_key_file);
    let key = match fs::read_to_string(&path) {
        Ok(content) => content.trim().to_string(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => {
            return Err(ConfigError(format!(
                "could not read key file {}: {e}",
                path.display()
            )));
        }
    };
    if key.is_empty() && s.is_local() {
        return Ok(String::new());
    }
    if key.is_empty() {
        let hint = if !s.api_key_env.is_empty() {
            format!(", or set {}", s.api_key_env)
        } else {
            String::new()
        };
        return Err(ConfigError(format!(
            "no API key configured. Run `chelus setup` to sign in with ChatGPT or enter a key (or put it in {}{hint}).",
            path.display()
        )));
    }
    Ok(key)
}

/// Safely load simple KEY=VAL or `export KEY="VAL"` lines from `<config_dir>/env` without
/// invoking a shell. Existing environment variables take precedence.
pub fn load_env_file(config_dir: &Path) {
    let path = config_dir.join("env");
    let Ok(text) = fs::read_to_string(&path) else {
        return;
    };
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let body = line.strip_prefix("export ").map(str::trim).unwrap_or(line);
        let Some((k, v)) = body.split_once('=') else {
            continue;
        };
        let key = k.trim();
        if key.is_empty()
            || !key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
            || key.chars().next().is_some_and(|c| c.is_ascii_digit())
        {
            continue;
        }
        if env::var_os(key).is_some() {
            continue;
        }
        let mut val = v.trim();
        if val.len() >= 2
            && ((val.starts_with('"') && val.ends_with('"'))
                || (val.starts_with('\'') && val.ends_with('\'')))
        {
            val = &val[1..val.len() - 1];
        }
        env::set_var(key, val);
    }
}
