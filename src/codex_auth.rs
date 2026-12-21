use std::env;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::Settings;
use crate::fs_util::{atomic_write_bytes, FileLock};
use crate::provider::{ErrorKind, ProviderError};
use crate::store::now_secs;

pub const CODEX_ISSUER: &str = "https://auth.openai.com";
pub const CODEX_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
pub const CODEX_BASE_URL: &str = "https://chatgpt.com/backend-api/codex";
pub const CODEX_REFRESH_SKEW_S: f64 = 120.0;
pub const CODEX_DEFAULT_MODEL: &str = "gpt-6-luna";
const MAX_AUTH_BODY_BYTES: usize = 1024 * 1024;
const CODEX_CLIENT_VERSION: &str = "0.174.0";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexModel {
    pub slug: String,
    pub display_name: String,
    pub description: String,
    pub default_effort: String,
    pub efforts: Vec<(String, String)>,
    pub visible: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CodexTokens {
    pub access_token: String,
    pub refresh_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_refresh: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DeviceCode {
    pub verification_url: String,
    pub user_code: String,
    pub device_auth_id: String,
    pub interval: u64,
}

pub fn auth_path(s: &Settings) -> PathBuf {
    s.config_dir.join("codex_auth.json")
}

pub fn lock_path(s: &Settings) -> PathBuf {
    s.config_dir.join("codex_auth.lock")
}

pub fn effective_issuer(override_url: Option<&str>) -> String {
    if let Some(u) = override_url {
        let trimmed = u.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Ok(u) = env::var("CHELUS_CODEX_ISSUER") {
        let trimmed = u.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    CODEX_ISSUER.to_string()
}

fn non_empty(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn parse_tokens_json(raw: &str) -> Result<CodexTokens, String> {
    let val: Value = serde_json::from_str(raw).map_err(|e| format!("invalid auth JSON: {e}"))?;
    let obj = val
        .as_object()
        .ok_or_else(|| "auth JSON must be an object".to_string())?;
    let tok_obj = obj
        .get("tokens")
        .and_then(Value::as_object)
        .unwrap_or(obj);
    let access_token = non_empty(tok_obj.get("access_token"))
        .ok_or_else(|| "auth JSON is missing non-empty access_token".to_string())?;
    let refresh_token = non_empty(tok_obj.get("refresh_token"))
        .ok_or_else(|| "auth JSON is missing non-empty refresh_token".to_string())?;
    let id_token = non_empty(tok_obj.get("id_token"));
    let account_id = non_empty(tok_obj.get("account_id"))
        .or_else(|| jwt_account_id(&access_token))
        .or_else(|| id_token.as_deref().and_then(jwt_account_id));
    let last_refresh = non_empty(obj.get("last_refresh"))
        .or_else(|| non_empty(tok_obj.get("last_refresh")));
    Ok(CodexTokens {
        access_token,
        refresh_token,
        id_token,
        account_id,
        last_refresh,
    })
}

pub fn load_tokens(s: &Settings) -> Result<Option<CodexTokens>, String> {
    let path = auth_path(s);
    match fs::read_to_string(&path) {
        Ok(raw) => parse_tokens_json(&raw).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("could not read {}: {e}", path.display())),
    }
}

pub fn save_tokens(s: &Settings, tokens: &CodexTokens) -> Result<(), String> {
    let path = auth_path(s);
    let last_refresh = tokens
        .last_refresh
        .clone()
        .unwrap_or_else(|| Utc::now().to_rfc3339());
    let mut tok_map = serde_json::Map::new();
    tok_map.insert(
        "access_token".to_string(),
        Value::String(tokens.access_token.clone()),
    );
    tok_map.insert(
        "refresh_token".to_string(),
        Value::String(tokens.refresh_token.clone()),
    );
    if let Some(id) = &tokens.id_token {
        tok_map.insert("id_token".to_string(), Value::String(id.clone()));
    }
    if let Some(acct) = &tokens.account_id {
        tok_map.insert("account_id".to_string(), Value::String(acct.clone()));
    }
    let payload = json!({
        "auth_mode": "chatgpt",
        "tokens": Value::Object(tok_map),
        "last_refresh": last_refresh,
    });
    let bytes = serde_json::to_vec_pretty(&payload)
        .map_err(|e| format!("failed to encode auth JSON: {e}"))?;
    atomic_write_bytes(&path, &bytes, 0o600, false)
        .map_err(|e| format!("failed to write {}: {e}", path.display()))
}

pub fn remove_tokens(s: &Settings) -> Result<bool, String> {
    let path = auth_path(s);
    match fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("failed to remove {}: {e}", path.display())),
    }
}

pub fn default_codex_cli_auth_path() -> Option<PathBuf> {
    if let Ok(ch) = env::var("CODEX_HOME") {
        let trimmed = ch.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed).join("auth.json"));
        }
    }
    env::var_os("HOME").map(|h| PathBuf::from(h).join(".codex").join("auth.json"))
}

pub fn import_codex_cli_tokens(
    s: &Settings,
    src_override: Option<&Path>,
) -> Result<CodexTokens, String> {
    let src = match src_override {
        Some(p) => p.to_path_buf(),
        None => default_codex_cli_auth_path()
            .ok_or_else(|| "cannot locate ~/.codex/auth.json (HOME is unset)".to_string())?,
    };
    let raw = fs::read_to_string(&src)
        .map_err(|e| format!("could not read {}: {e}", src.display()))?;
    let tokens = parse_tokens_json(&raw)?;
    save_tokens(s, &tokens)?;
    Ok(tokens)
}

pub fn jwt_payload(token: &str) -> Option<Value> {
    let mut parts = token.split('.');
    let _header = parts.next()?;
    let payload = parts.next()?;
    let _sig = parts.next()?;
    let stripped = payload.trim_end_matches('=');
    let bytes = URL_SAFE_NO_PAD.decode(stripped).ok()?;
    serde_json::from_slice::<Value>(&bytes).ok()
}

pub fn jwt_exp(token: &str) -> Option<f64> {
    let p = jwt_payload(token)?;
    p.get("exp").and_then(|v| {
        v.as_f64()
            .or_else(|| v.as_i64().map(|i| i as f64))
            .filter(|f| f.is_finite())
    })
}

pub fn jwt_account_id(token: &str) -> Option<String> {
    let p = jwt_payload(token)?;
    let auth = p.get("https://api.openai.com/auth")?.as_object()?;
    non_empty(auth.get("chatgpt_account_id"))
}

pub fn jwt_account_headers(token: &str) -> Vec<(String, String)> {
    let mut headers = Vec::new();
    let Some(p) = jwt_payload(token) else {
        return headers;
    };
    let Some(auth) = p.get("https://api.openai.com/auth").and_then(Value::as_object) else {
        return headers;
    };
    if let Some(acct) = non_empty(auth.get("chatgpt_account_id")) {
        headers.push(("ChatGPT-Account-ID".to_string(), acct));
    }
    let residency = non_empty(auth.get("chatgpt_data_residency"))
        .or_else(|| non_empty(auth.get("chatgpt_compute_residency")));
    if let Some(res) = residency {
        headers.push(("x-openai-internal-codex-residency".to_string(), res));
    }
    headers
}

pub fn token_summary(tokens: &CodexTokens) -> String {
    let payload = tokens
        .id_token
        .as_deref()
        .and_then(jwt_payload)
        .or_else(|| jwt_payload(&tokens.access_token));
    let email = payload
        .as_ref()
        .and_then(|p| non_empty(p.get("email")));
    let auth = payload
        .as_ref()
        .and_then(|p| p.get("https://api.openai.com/auth"))
        .and_then(Value::as_object);
    let plan = auth.and_then(|a| non_empty(a.get("chatgpt_plan_type")));
    let acct = tokens
        .account_id
        .clone()
        .or_else(|| auth.and_then(|a| non_empty(a.get("chatgpt_account_id"))));
    let exp_s = jwt_exp(&tokens.access_token).map(|exp| {
        let now = now_secs();
        let dt = DateTime::<Utc>::from_timestamp(exp as i64, 0)
            .map(|d| d.format("%Y-%m-%d %H:%M UTC").to_string())
            .unwrap_or_else(|| "?".to_string());
        if exp <= now {
            format!("{dt} (expired — will auto-refresh)")
        } else {
            dt
        }
    });

    let mut lines = Vec::new();
    if let Some(e) = email {
        lines.push(format!("Account: {e}"));
    }
    if let Some(p) = plan {
        lines.push(format!("Plan:    {p}"));
    }
    if let Some(a) = acct {
        lines.push(format!("Acct ID: {a}"));
    }
    if let Some(ex) = exp_s {
        lines.push(format!("Expires: {ex}"));
    }
    if lines.is_empty() {
        lines.push("Signed in (tokens present).".to_string());
    }
    lines.join("\n")
}

fn read_capped(resp: ureq::Response) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    resp.into_reader()
        .take((MAX_AUTH_BODY_BYTES + 1) as u64)
        .read_to_end(&mut out)
        .map_err(|e| format!("failed to read auth response: {e}"))?;
    if out.len() > MAX_AUTH_BODY_BYTES {
        return Err("auth response exceeded 1 MiB limit".to_string());
    }
    Ok(out)
}

fn parse_interval(v: Option<&Value>) -> u64 {
    match v {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(5),
        Some(Value::String(s)) => s.trim().parse::<u64>().unwrap_or(5),
        _ => 5,
    }
    .clamp(1, 30)
}

pub fn request_device_code(
    agent: &ureq::Agent,
    issuer: &str,
    client_id: &str,
) -> Result<DeviceCode, String> {
    let base = issuer.trim_end_matches('/');
    let url = format!("{base}/api/accounts/deviceauth/usercode");
    let body = json!({ "client_id": client_id }).to_string();
    let resp = agent
        .post(&url)
        .set("Content-Type", "application/json")
        .set("Accept", "application/json")
        .send_string(&body)
        .map_err(|e| match e {
            ureq::Error::Status(404, _) => {
                "device-code login is not enabled on this auth server (HTTP 404)".to_string()
            }
            ureq::Error::Status(code, r) => {
                let raw = read_capped(r).unwrap_or_default();
                let preview: String = String::from_utf8_lossy(&raw).chars().take(200).collect();
                format!("device-code request failed with HTTP {code}: {preview}")
            }
            ureq::Error::Transport(t) => format!("could not reach {url}: {t}"),
        })?;
    let raw = read_capped(resp)?;
    let val: Value =
        serde_json::from_slice(&raw).map_err(|e| format!("invalid device-code response: {e}"))?;
    let device_auth_id = non_empty(val.get("device_auth_id"))
        .ok_or_else(|| "device-code response missing device_auth_id".to_string())?;
    let user_code = non_empty(val.get("user_code"))
        .or_else(|| non_empty(val.get("usercode")))
        .ok_or_else(|| "device-code response missing user_code".to_string())?;
    let interval = parse_interval(val.get("interval"));
    Ok(DeviceCode {
        verification_url: format!("{base}/codex/device"),
        user_code,
        device_auth_id,
        interval,
    })
}

/// Asks once whether the owner has approved the code yet. The error says whether it was only the
/// network.
pub fn poll_device_once(
    agent: &ureq::Agent,
    issuer: &str,
    dc: &DeviceCode,
) -> Result<Option<(String, String)>, (bool, String)> {
    let url = format!("{}/api/accounts/deviceauth/token", issuer.trim_end_matches('/'));
    let body = json!({ "device_auth_id": dc.device_auth_id, "user_code": dc.user_code }).to_string();
    match agent
        .post(&url)
        .set("Content-Type", "application/json")
        .set("Accept", "application/json")
        .send_string(&body)
    {
        Ok(resp) => {
            let raw = read_capped(resp).map_err(|e| (true, e))?;
            let val: Value = serde_json::from_slice(&raw)
                .map_err(|e| (false, format!("invalid device poll response: {e}")))?;
            let code = non_empty(val.get("authorization_code"))
                .ok_or_else(|| (false, "device poll response missing authorization_code".to_string()))?;
            let verifier = non_empty(val.get("code_verifier"))
                .ok_or_else(|| (false, "device poll response missing code_verifier".to_string()))?;
            Ok(Some((code, verifier)))
        }
        Err(ureq::Error::Status(403 | 404, _)) => Ok(None),
        Err(ureq::Error::Status(code, _)) => {
            Err((code >= 500, format!("device-code auth failed with HTTP {code}")))
        }
        Err(ureq::Error::Transport(t)) => {
            Err((true, format!("network error during device-code polling: {t}")))
        }
    }
}

pub fn poll_device_code(
    agent: &ureq::Agent,
    issuer: &str,
    dc: &DeviceCode,
    max_wait_s: u64,
) -> Result<(String, String), String> {
    let base = issuer.trim_end_matches('/');
    let url = format!("{base}/api/accounts/deviceauth/token");
    let body = json!({
        "device_auth_id": dc.device_auth_id,
        "user_code": dc.user_code,
    })
    .to_string();
    let max_wait = Duration::from_secs(max_wait_s.max(1));
    let start = Instant::now();

    loop {
        match agent
            .post(&url)
            .set("Content-Type", "application/json")
            .set("Accept", "application/json")
            .send_string(&body)
        {
            Ok(resp) => {
                let raw = read_capped(resp)?;
                let val: Value = serde_json::from_slice(&raw)
                    .map_err(|e| format!("invalid device poll response: {e}"))?;
                let code = non_empty(val.get("authorization_code"))
                    .ok_or_else(|| "device poll response missing authorization_code".to_string())?;
                let verifier = non_empty(val.get("code_verifier"))
                    .ok_or_else(|| "device poll response missing code_verifier".to_string())?;
                return Ok((code, verifier));
            }
            Err(ureq::Error::Status(403 | 404, _)) => {
                let elapsed = start.elapsed();
                if elapsed >= max_wait {
                    return Err(format!("device-code login timed out after {max_wait_s}s"));
                }
                let sleep_for = Duration::from_secs(dc.interval.clamp(1, 30)).min(max_wait - elapsed);
                std::thread::sleep(sleep_for);
            }
            Err(ureq::Error::Status(code, r)) => {
                let raw = read_capped(r).unwrap_or_default();
                let preview: String = String::from_utf8_lossy(&raw).chars().take(200).collect();
                return Err(format!("device-code auth failed with HTTP {code}: {preview}"));
            }
            Err(ureq::Error::Transport(t)) => {
                return Err(format!("network error during device-code polling: {t}"));
            }
        }
    }
}

pub fn exchange_authorization_code(
    agent: &ureq::Agent,
    issuer: &str,
    client_id: &str,
    code: &str,
    code_verifier: &str,
) -> Result<CodexTokens, String> {
    let base = issuer.trim_end_matches('/');
    let url = format!("{base}/oauth/token");
    let redirect_uri = format!("{base}/deviceauth/callback");
    let form = [
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect_uri.as_str()),
        ("client_id", client_id),
        ("code_verifier", code_verifier),
    ];
    let resp = agent
        .post(&url)
        .set("Accept", "application/json")
        .send_form(&form)
        .map_err(|e| match e {
            ureq::Error::Status(c, r) => {
                let raw = read_capped(r).unwrap_or_default();
                let preview: String = String::from_utf8_lossy(&raw).chars().take(200).collect();
                format!("token exchange failed with HTTP {c}: {preview}")
            }
            ureq::Error::Transport(t) => format!("network error exchanging auth code: {t}"),
        })?;
    let raw = read_capped(resp)?;
    let val: Value =
        serde_json::from_slice(&raw).map_err(|e| format!("invalid token exchange JSON: {e}"))?;
    let access_token = non_empty(val.get("access_token"))
        .ok_or_else(|| "token exchange response missing access_token".to_string())?;
    let refresh_token = non_empty(val.get("refresh_token"))
        .ok_or_else(|| "token exchange response missing refresh_token".to_string())?;
    let id_token = non_empty(val.get("id_token"));
    let account_id = jwt_account_id(&access_token)
        .or_else(|| id_token.as_deref().and_then(jwt_account_id));
    Ok(CodexTokens {
        access_token,
        refresh_token,
        id_token,
        account_id,
        last_refresh: Some(Utc::now().to_rfc3339()),
    })
}

pub fn fetch_models(
    agent: &ureq::Agent,
    base_url: &str,
    access_token: &str,
) -> Result<Vec<CodexModel>, String> {
    let base = base_url.trim_end_matches('/');
    let url = format!("{base}/models?client_version={CODEX_CLIENT_VERSION}");
    let is_official = url::Url::parse(base).ok().is_some_and(|u| {
        u.scheme() == "https"
            && u.host_str() == Some("chatgpt.com")
            && u.path().trim_end_matches('/').starts_with("/backend-api/codex")
    });
    let mut req = agent
        .get(&url)
        .set("Authorization", &format!("Bearer {access_token}"))
        .set("Accept", "application/json");
    if is_official {
        req = req
            .set("User-Agent", &format!("Chelus/{}", crate::config::VERSION))
            .set("originator", "chelus");
    } else {
        req = req
            .set(
                "User-Agent",
                &format!("codex_cli_rs/{} (Chelus)", crate::config::VERSION),
            )
            .set("originator", "codex_cli_rs");
    }
    for (k, v) in jwt_account_headers(access_token) {
        req = req.set(&k, &v);
    }
    let resp = req.call().map_err(|e| match e {
        ureq::Error::Status(code, r) => {
            let raw = read_capped(r).unwrap_or_default();
            let preview: String = String::from_utf8_lossy(&raw).chars().take(200).collect();
            format!("model list returned HTTP {code}: {preview}")
        }
        ureq::Error::Transport(t) => format!("could not reach {url}: {t}"),
    })?;
    let raw = read_capped(resp)?;
    let val: Value =
        serde_json::from_slice(&raw).map_err(|e| format!("invalid /models JSON: {e}"))?;
    let arr = val
        .get("models")
        .and_then(Value::as_array)
        .ok_or_else(|| "response missing 'models' array".to_string())?;
    let mut out = Vec::new();
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(slug) = non_empty(obj.get("slug")).or_else(|| non_empty(obj.get("id"))) else {
            continue;
        };
        let display_name = non_empty(obj.get("display_name")).unwrap_or_else(|| slug.clone());
        let description = non_empty(obj.get("description")).unwrap_or_default();
        let default_effort =
            non_empty(obj.get("default_reasoning_level")).unwrap_or_else(|| "medium".to_string());
        let visible = obj
            .get("visibility")
            .and_then(Value::as_str)
            .map(|v| !v.eq_ignore_ascii_case("hide"))
            .unwrap_or(true);
        let mut efforts = Vec::new();
        if let Some(levels) = obj.get("supported_reasoning_levels").and_then(Value::as_array) {
            for lvl in levels {
                if let Some(lo) = lvl.as_object() {
                    if let Some(eff) = non_empty(lo.get("effort")) {
                        let desc = non_empty(lo.get("description")).unwrap_or_default();
                        efforts.push((eff, desc));
                    }
                }
            }
        }
        out.push(CodexModel {
            slug,
            display_name,
            description,
            default_effort,
            efforts,
            visible,
        });
    }
    Ok(out)
}

pub fn login_interactive(s: &Settings, issuer_override: Option<&str>) -> Result<CodexTokens, String> {
    let issuer = effective_issuer(issuer_override);
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(30))
        .timeout_write(Duration::from_secs(15))
        .build();
    let spin = crate::term::Spinner::new();
    spin.start("Requesting device code...");
    let dc_res = request_device_code(&agent, &issuer, CODEX_CLIENT_ID);
    spin.stop();
    let dc = dc_res?;

    let tty = crate::term::stdout_is_tty();
    let use_color = crate::term::color_on(tty);
    let url_styled = crate::term::paint(tty, &dc.verification_url, &["cyan"]);
    let code_styled = crate::term::paint(tty, &dc.user_code, &["bold", "cyan"]);
    let dim_exp = crate::term::paint(tty, "(expires in 15 min)", &["dim"]);
    let bar = if use_color { "│" } else { "|" };
    let rule = if use_color {
        "────────────────────────────────────────"
    } else {
        "----------------------------------------"
    };
    let top = if use_color { format!("┌{rule}") } else { format!("+{rule}") };
    let bot = if use_color { format!("└{rule}") } else { format!("+{rule}") };
    println!("\n{}", crate::term::paint(tty, &top, &["dim"]));
    println!(
        "{} {}",
        crate::term::paint(tty, bar, &["dim"]),
        crate::term::paint(tty, "Sign in with ChatGPT", &["bold"])
    );
    println!("{}", crate::term::paint(tty, bar, &["dim"]));
    println!("{} 1. Open:  {url_styled}", crate::term::paint(tty, bar, &["dim"]));
    println!("{} 2. Enter: {code_styled}  {dim_exp}", crate::term::paint(tty, bar, &["dim"]));
    println!("{}\n", crate::term::paint(tty, &bot, &["dim"]));
    let _ = std::io::stdout().flush();

    let wait_spin = crate::term::Spinner::new();
    if crate::term::color_on(crate::term::stderr_is_tty()) {
        wait_spin.start("Waiting for browser approval...");
    } else {
        println!("Waiting for approval in browser...");
        let _ = std::io::stdout().flush();
    }
    let poll_res = poll_device_code(&agent, &issuer, &dc, 15 * 60);
    wait_spin.stop();
    let (code, verifier) = poll_res?;

    let ex_spin = crate::term::Spinner::new();
    ex_spin.start("Completing sign-in...");
    let tok_res =
        exchange_authorization_code(&agent, &issuer, CODEX_CLIENT_ID, &code, &verifier);
    ex_spin.stop();
    let tokens = tok_res?;
    save_tokens(s, &tokens)?;
    Ok(tokens)
}

fn decode_refresh_error(code: u16, resp: ureq::Response) -> ProviderError {
    let raw = read_capped(resp).unwrap_or_default();
    let mut err_code = String::new();
    let mut msg = format!("ChatGPT token refresh failed with HTTP {code}");
    if let Ok(val) = serde_json::from_slice::<Value>(&raw) {
        if let Some(err_obj) = val.get("error") {
            if let Some(o) = err_obj.as_object() {
                if let Some(c) = non_empty(o.get("code")).or_else(|| non_empty(o.get("type"))) {
                    err_code = c;
                }
                if let Some(m) = non_empty(o.get("message")) {
                    msg = format!("ChatGPT token refresh failed: {m}");
                }
            } else if let Some(c) = err_obj.as_str() {
                err_code = c.trim().to_string();
                if let Some(d) = non_empty(val.get("error_description"))
                    .or_else(|| non_empty(val.get("message")))
                {
                    msg = format!("ChatGPT token refresh failed: {d}");
                }
            }
        }
    }
    if code == 429 {
        return ProviderError::retryable(
            "ChatGPT token endpoint rate limited (HTTP 429); credentials are still valid",
            false,
            None,
        )
        .of(ErrorKind::RateLimited);
    }
    if err_code == "refresh_token_reused" {
        return ProviderError::permanent(
            "ChatGPT refresh token was already consumed by another client. Run `chelus login` to sign in again.",
        )
        .of(ErrorKind::SignedOut);
    }
    if matches!(code, 401 | 403)
        || matches!(
            err_code.as_str(),
            "invalid_grant" | "invalid_token" | "invalid_request"
        )
    {
        return ProviderError::permanent(format!("{msg}. Run `chelus login` to sign in again."))
            .of(ErrorKind::SignedOut);
    }
    if code >= 500 || code == 408 {
        return ProviderError::retryable(msg, true, None);
    }
    ProviderError::permanent(msg)
}

pub fn refresh_tokens(
    agent: &ureq::Agent,
    issuer: &str,
    client_id: &str,
    refresh_token: &str,
) -> Result<CodexTokens, ProviderError> {
    if refresh_token.trim().is_empty() {
        return Err(ProviderError::permanent(
            "ChatGPT refresh token is missing. Run `chelus login`.",
        )
        .of(ErrorKind::SignedOut));
    }
    let url = format!("{}/oauth/token", issuer.trim_end_matches('/'));
    let form = [
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", client_id),
    ];
    let resp = agent
        .post(&url)
        .set("Accept", "application/json")
        .send_form(&form)
        .map_err(|e| match e {
            ureq::Error::Status(code, r) => decode_refresh_error(code, r),
            ureq::Error::Transport(t) => {
                ProviderError::retryable(format!("could not reach {url}: {t}"), true, None)
                    .of(ErrorKind::Offline)
            }
        })?;
    let raw = read_capped(resp)
        .map_err(|e| ProviderError::retryable(e, true, None))?;
    let val: Value = serde_json::from_slice(&raw)
        .map_err(|e| ProviderError::retryable(format!("invalid refresh response: {e}"), true, None))?;
    let access_token = non_empty(val.get("access_token"))
        .ok_or_else(|| ProviderError::permanent("refresh response missing access_token"))?;
    let new_refresh = non_empty(val.get("refresh_token"))
        .unwrap_or_else(|| refresh_token.to_string());
    let id_token = non_empty(val.get("id_token"));
    let account_id = jwt_account_id(&access_token)
        .or_else(|| id_token.as_deref().and_then(jwt_account_id));
    Ok(CodexTokens {
        access_token,
        refresh_token: new_refresh,
        id_token,
        account_id,
        last_refresh: Some(Utc::now().to_rfc3339()),
    })
}

fn needs_refresh(access_token: &str) -> bool {
    jwt_exp(access_token).is_some_and(|exp| now_secs() + CODEX_REFRESH_SKEW_S >= exp)
}

pub fn get_valid_access_token(
    agent: &ureq::Agent,
    s: &Settings,
    stale_token: Option<&str>,
    issuer_override: Option<&str>,
) -> Result<String, ProviderError> {
    if let Ok(tok) = env::var("CHELUS_CODEX_ACCESS_TOKEN") {
        let trimmed = tok.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    let current = load_tokens(s)
        .map_err(ProviderError::permanent)?
        .ok_or_else(|| {
            ProviderError::permanent(
                "not signed in to ChatGPT/Codex. Run `chelus login` (or `chelus login --import`).",
            )
            .of(ErrorKind::SignedOut)
        })?;
    if stale_token.is_none() && !needs_refresh(&current.access_token) {
        return Ok(current.access_token);
    }

    // Single-use refresh tokens require locking across concurrent processes.
    let _lock = FileLock::acquire(&lock_path(s))
        .map_err(|e| ProviderError::retryable(format!("could not lock codex_auth.lock: {e}"), true, None))?;
    let latest = load_tokens(s)
        .map_err(ProviderError::permanent)?
        .ok_or_else(|| {
            ProviderError::permanent("not signed in to ChatGPT/Codex. Run `chelus login`.")
                .of(ErrorKind::SignedOut)
        })?;

    // If another process already rotated the token while we waited for the lock, reuse it.
    let stale_differs = match stale_token {
        Some(st) => latest.access_token != st,
        None => true,
    };
    if stale_differs && !needs_refresh(&latest.access_token) {
        return Ok(latest.access_token);
    }

    let issuer = effective_issuer(issuer_override);
    let mut fresh = refresh_tokens(agent, &issuer, CODEX_CLIENT_ID, &latest.refresh_token)?;
    if fresh.id_token.is_none() {
        fresh.id_token = latest.id_token;
    }
    if fresh.account_id.is_none() {
        fresh.account_id = latest.account_id;
    }
    save_tokens(s, &fresh).map_err(ProviderError::permanent)?;
    Ok(fresh.access_token)
}
