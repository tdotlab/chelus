//! First run: signing in, checking a key, and choosing a model.

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::errors::{AppError, Reply};
use super::{lock, maybe, params, unknown, Act, App};
use crate::codex_auth::{self, CODEX_BASE_URL, CODEX_CLIENT_ID};
use crate::config::Settings;
use crate::provider::{http_error, transport_error, ProviderError};
use crate::setup::{default_codex_efforts, save_key_file, write_config_updates};
use crate::store::now_secs;
use crate::stream::pause;

const CODE_LASTS_S: f64 = 900.0;
const FIRST_CODEX_MODEL: &str = "gpt-6-luna";
const LIST_MAX: u64 = 4 * 1024 * 1024;

const EFFORTS: [&str; 6] = ["low", "medium", "high", "xhigh", "max", "ultra"];

/// One model the service offers.
pub struct Offer {
    id: String,
    name: String,
    /// Empty when Chelus can't choose it for this service.
    reasoning: Vec<String>,
    default: String,
}

pub fn reasoning(s: &Settings) -> &str {
    if s.thinking { &s.reasoning_effort } else { "off" }
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(30))
        .timeout_write(Duration::from_secs(15))
        .build()
}

fn text(v: &str) -> toml::Value {
    toml::Value::String(v.to_string())
}

fn save(app: &App, s: &Settings, updates: &[(&str, toml::Value)]) -> Reply {
    write_config_updates(s, updates, &["profile"]).map_err(|e| AppError::from_text(&e.0, "internal"))?;
    app.reload()?;
    Ok(json!({ "model": app.model() }))
}

pub fn handle(app: &Arc<App>, method: &str, p: Value) -> Act {
    let a = Arc::clone(app);
    match method {
        "signin.start" => Act::Later(Box::new(move || start(&a))),
        "signin.cancel" => {
            let was = lock(&app.signin).as_ref().map(|c| c.store(true, Ordering::Relaxed)).is_some();
            Act::Now(Ok(json!({ "cancelled": was })))
        }
        "signin.out" => Act::Now(
            codex_auth::remove_tokens(&app.settings())
                .map(|_| json!({ "signed_in": false }))
                .map_err(|e| AppError::from_text(&e, "internal")),
        ),
        "signin.status" => Act::Now(Ok(status(&app.settings()))),
        "key.check" => Act::Later(Box::new(move || check(&p))),
        "key.save" => Act::Now(save_key(app, &p)),
        "model.list" => Act::Later(Box::new(move || models(&a))),
        "model.set" => Act::Now(set_model(app, &p)),
        _ => unknown(method),
    }
}

// ---- ChatGPT ----

fn status(s: &Settings) -> Value {
    let Some(t) = codex_auth::load_tokens(s).ok().flatten() else {
        return json!({ "signed_in": false });
    };
    let claims = t.id_token.as_deref().and_then(codex_auth::jwt_payload);
    let access = codex_auth::jwt_payload(&t.access_token);
    let find = |path: &str| {
        [&claims, &access].into_iter().flatten().find_map(|c| c.pointer(path)?.as_str().map(str::to_string))
    };
    json!({
        "signed_in": true,
        "email": find("/email"),
        "plan": find("/https:~1~1api.openai.com~1auth/chatgpt_plan_type"),
    })
}

fn start(app: &Arc<App>) -> Reply {
    let flag = Arc::new(AtomicBool::new(false));
    if let Some(old) = lock(&app.signin).replace(Arc::clone(&flag)) {
        old.store(true, Ordering::Relaxed);
    }
    let issuer = codex_auth::effective_issuer(None);
    let http = agent();
    let code = codex_auth::request_device_code(&http, &issuer, CODEX_CLIENT_ID).map_err(|e| {
        take(app, &flag);
        AppError::from_text(&e, "provider_refused")
    })?;
    let until = now_secs() + CODE_LASTS_S;
    let v = json!({ "code": code.user_code, "url": code.verification_url, "expires_at": until });
    let a = Arc::clone(app);
    std::thread::Builder::new()
        .name("signin".to_string())
        .spawn(move || {
            let (state, extra) = wait(&a, &http, &issuer, &code, until, &flag);
            // A newer sign-in has taken over; this one ends without a word.
            if take(&a, &flag) {
                let mut v = extra;
                v["state"] = json!(state);
                a.event("signin.state", v);
            }
        })
        .map_err(|e| AppError::new("internal", format!("cannot start a thread: {e}")))?;
    Ok(v)
}

/// Clears the sign-in that is under way, if it is still this one.
fn take(app: &App, flag: &Arc<AtomicBool>) -> bool {
    let mut cur = lock(&app.signin);
    let mine = cur.as_ref().is_some_and(|c| Arc::ptr_eq(c, flag));
    if mine {
        *cur = None;
    }
    mine
}

fn wait(
    app: &Arc<App>,
    http: &ureq::Agent,
    issuer: &str,
    code: &codex_auth::DeviceCode,
    until: f64,
    flag: &AtomicBool,
) -> (&'static str, Value) {
    let failed = |e: &str| ("failed", json!({ "error": AppError::from_text(e, "provider_refused").json() }));
    let (grant, verifier) = loop {
        if !pause(flag, code.interval.clamp(1, 30) as f64) {
            return ("cancelled", json!({}));
        }
        match codex_auth::poll_device_once(http, issuer, code) {
            Ok(Some(done)) => break done,
            Ok(None) | Err((true, _)) if now_secs() > until => return ("expired", json!({})),
            // The person is in the browser; the phone may well drop its connection meanwhile.
            Ok(None) | Err((true, _)) => {}
            Err((false, e)) => return failed(&e),
        }
    };
    let mut tries = 0;
    let tokens = loop {
        match codex_auth::exchange_authorization_code(http, issuer, CODEX_CLIENT_ID, &grant, &verifier) {
            Ok(t) => break t,
            Err(e) if tries < 3 && e.contains("network error") => {
                tries += 1;
                if !pause(flag, 2.0) {
                    return ("cancelled", json!({}));
                }
            }
            Err(e) => return failed(&e),
        }
    };
    if flag.load(Ordering::Relaxed) {
        return ("cancelled", json!({}));
    }
    let s = app.settings();
    if let Err(e) = codex_auth::save_tokens(&s, &tokens) {
        return failed(&e);
    }
    let base = if s.is_codex() && !s.base_url.trim().is_empty() { s.base_url.clone() } else { CODEX_BASE_URL.to_string() };
    let (mut model, mut effort) = (s.model.clone(), None);
    let listed = codex_auth::fetch_models(http, &base, &tokens.access_token).unwrap_or_default();
    if !s.is_codex() || (!listed.is_empty() && !listed.iter().any(|m| m.slug == model)) {
        let first = listed.iter().find(|m| m.visible);
        model = first.map_or_else(|| FIRST_CODEX_MODEL.to_string(), |m| m.slug.clone());
        effort = Some(first.map_or("medium", |m| m.default_effort.as_str()));
    }
    let mut updates = vec![("provider", text("codex")), ("base_url", text(&base)), ("model", text(&model))];
    if let Some(e) = effort {
        let known = EFFORTS.contains(&e);
        updates.push(("thinking", toml::Value::Boolean(true)));
        updates.push(("reasoning_effort", text(if known { e } else { "medium" })));
    }
    if let Err(e) = save(app, &s, &updates) {
        return ("failed", json!({ "error": e.json() }));
    }
    app.jobs.poke();
    let mut v = status(&app.settings());
    v["model"] = app.model();
    ("done", v)
}

// ---- Keys ----

struct Service {
    provider: String,
    base_url: String,
    key_file: &'static str,
}

/// A key may only travel encrypted, or inside the phone or the home network.
fn safe_address(raw: &str) -> bool {
    let Ok(u) = url::Url::parse(raw) else {
        return false;
    };
    let near = match u.host() {
        Some(url::Host::Domain(d)) => d == "localhost" || d.ends_with(".local"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback() || ip.is_private(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => return false,
    };
    u.scheme() == "https" || (u.scheme() == "http" && near)
}

fn service(p: &Value) -> Result<(Service, String), AppError> {
    let key = params(p, "key")?.trim().to_string();
    if key.chars().any(|c| c.is_whitespace() || c.is_control() || !c.is_ascii()) {
        return Err(AppError::new("key_rejected", "That doesn't look like a key: it has spaces or odd characters in it."));
    }
    let base = maybe(p, "base_url").map(|b| b.trim().trim_end_matches('/').to_string());
    if base.as_deref().is_some_and(|b| !safe_address(b)) {
        return Err(AppError::bad("base_url must start with https://"));
    }
    let (default, key_file) = match params(p, "provider")? {
        "deepseek" => ("https://api.deepseek.com", "deepseek.key"),
        "openai" => ("https://api.openai.com/v1", "openai.key"),
        _ => return Err(AppError::bad("provider must be deepseek or openai")),
    };
    let base_url = base.unwrap_or_else(|| default.to_string());
    Ok((Service { provider: params(p, "provider")?.to_string(), base_url, key_file }, key))
}

/// The service's model names, or nothing if it has no such list.
fn list_models(http: &ureq::Agent, base: &str, key: &str) -> Result<Option<Vec<String>>, ProviderError> {
    let mut req = http.get(&format!("{base}/models")).set("Accept", "application/json");
    if !key.is_empty() {
        req = req.set("Authorization", &format!("Bearer {key}"));
    }
    let resp = match req.call() {
        Ok(r) => r,
        Err(ureq::Error::Status(404 | 405 | 501, _)) => return Ok(None),
        Err(ureq::Error::Status(403, r)) => {
            let mut e = http_error(401, r);
            e.message = e.message.replace("HTTP 401", "HTTP 403");
            return Err(e);
        }
        Err(ureq::Error::Status(code, r)) => return Err(http_error(code, r)),
        Err(ureq::Error::Transport(t)) => return Err(transport_error(base, &t)),
    };
    let mut raw = Vec::new();
    let _ = resp.into_reader().take(LIST_MAX).read_to_end(&mut raw);
    let v: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
    let Some(list) = v.get("data").and_then(Value::as_array) else {
        return Ok(None);
    };
    let mut names: Vec<String> = list
        .iter()
        .filter_map(|m| m.get("id").and_then(Value::as_str).map(str::to_string))
        .collect();
    names.sort();
    names.dedup();
    Ok(Some(names))
}

fn host_of(base: &str) -> String {
    url::Url::parse(base).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_else(|| base.to_string())
}

fn check(p: &Value) -> Reply {
    let (sv, key) = service(p)?;
    let http = agent();
    let names = list_models(&http, &sv.base_url, &key).map_err(|e| AppError::from_provider(&e, &host_of(&sv.base_url)))?;
    // Some services show the list to anyone, which says nothing about the key.
    let checked = names.is_some() && !matches!(list_models(&http, &sv.base_url, ""), Ok(Some(_)));
    Ok(json!({ "ok": true, "checked": checked, "models": names.unwrap_or_default() }))
}

fn save_key(app: &App, p: &Value) -> Reply {
    let (sv, key) = service(p)?;
    let s = app.settings();
    let model = match maybe(p, "model") {
        Some(m) => good_model(m)?,
        None if s.provider == sv.provider => s.model.clone(),
        None if sv.provider == "deepseek" => Settings::default().model,
        None => return Err(AppError::bad("model is missing")),
    };
    save_key_file(&s, sv.key_file, &key).map_err(|e| AppError::from_text(&e.0, "internal"))?;
    let mut updates = vec![
        ("provider", text(&sv.provider)),
        ("base_url", text(&sv.base_url)),
        // The key the owner just typed wins over one that an old environment variable holds.
        ("api_key_env", text("")),
        ("api_key_file", text(sv.key_file)),
        ("model", text(&model)),
    ];
    if s.provider != sv.provider {
        updates.push(("thinking", toml::Value::Boolean(false)));
        updates.push(("reasoning_effort", text("high")));
    }
    let v = save(app, &s, &updates)?;
    app.jobs.poke();
    Ok(v)
}

// ---- Models ----

fn good_model(m: &str) -> Result<String, AppError> {
    let m = m.trim();
    if m.len() > 200 || m.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(AppError::bad("That isn't a model name."));
    }
    Ok(m.to_string())
}

fn levels(s: &Settings) -> Vec<String> {
    let mut out = vec!["off".to_string()];
    if s.is_codex() {
        out.extend(default_codex_efforts().into_iter().map(|e| e.0));
    } else if s.provider == "deepseek" {
        out.extend(["low", "high", "max"].map(str::to_string));
    } else {
        // Other services decide this by the model's name alone.
        out.clear();
    }
    out
}

fn models(app: &App) -> Reply {
    let s = &*app.settings();
    let from = |e: ProviderError| AppError::from_provider(&e, &super::host(s));
    let all = levels(s);
    let usual = if s.is_codex() { "medium" } else { "high" };
    let plain = |id: &str| Offer { id: id.to_string(), name: id.to_string(), reasoning: all.clone(), default: usual.to_string() };
    let mut list: Vec<Offer> = if s.is_codex() {
        let http = agent();
        let token = codex_auth::get_valid_access_token(&http, s, None, None).map_err(from)?;
        codex_auth::fetch_models(&http, &s.base_url, &token)
            .map_err(|e| AppError::from_text(&e, "provider_refused"))?
            .iter()
            .filter(|m| m.visible)
            .map(|m| {
                let mut o = plain(&m.slug);
                o.name = m.display_name.clone();
                // A level Chelus doesn't know is one it couldn't save either.
                let own = m.efforts.iter().map(|e| e.0.clone()).filter(|e| EFFORTS.contains(&e.as_str()));
                let own: Vec<String> = std::iter::once("off".to_string()).chain(own).collect();
                if own.len() > 1 {
                    o.reasoning = own;
                }
                if o.reasoning.contains(&m.default_effort) {
                    o.default = m.default_effort.clone();
                } else if !o.reasoning.iter().any(|r| r == usual) {
                    o.default = o.reasoning[1].clone();
                }
                o
            })
            .collect()
    } else {
        let key = crate::config::load_api_key(s).map_err(|e| AppError::from_text(&e.0, "signed_out"))?;
        list_models(&agent(), s.base_url.trim_end_matches('/'), &key)
            .map_err(from)?
            .unwrap_or_default()
            .iter()
            .map(|id| plain(id))
            .collect()
    };
    if !list.iter().any(|m| m.id == s.model) {
        list.insert(0, plain(&s.model));
    }
    let rows: Vec<Value> =
        list.iter().map(|m| json!({ "id": m.id, "name": m.name, "reasoning": m.reasoning })).collect();
    *lock(&app.offered) = list;
    Ok(json!({ "models": rows, "current": s.model, "reasoning": reasoning(s) }))
}

fn set_model(app: &App, p: &Value) -> Reply {
    let s = app.settings();
    let mut updates = Vec::new();
    let mut effort = maybe(p, "reasoning").map(str::to_string);
    if let Some(m) = maybe(p, "model") {
        let m = good_model(m)?;
        // The new model may not know the level the old one was on; asking for it anyway would fail every turn.
        if effort.is_none() {
            let offered = lock(&app.offered);
            let new = offered.iter().find(|o| o.id == m && !o.reasoning.is_empty());
            effort = new.filter(|o| !o.reasoning.iter().any(|r| r == reasoning(&s))).map(|o| o.default.clone());
        }
        updates.push(("model", text(&m)));
    }
    match effort.as_deref() {
        None => {}
        Some("off") => updates.push(("thinking", toml::Value::Boolean(false))),
        Some(r) if EFFORTS.contains(&r) => {
            updates.push(("thinking", toml::Value::Boolean(true)));
            updates.push(("reasoning_effort", text(r)));
        }
        Some(_) => return Err(AppError::bad("reasoning must be off, low, medium, high, xhigh, max or ultra")),
    }
    if updates.is_empty() {
        return Err(AppError::bad("model or reasoning is missing"));
    }
    save(app, &s, &updates)
}
