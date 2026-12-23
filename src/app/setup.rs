//! First run: signing in, checking a key, and choosing a model.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::errors::{AppError, Reply};
use super::{lock, maybe, params, unknown, Act, App};
use crate::codex_auth::{self, CODEX_BASE_URL, CODEX_CLIENT_ID};
use crate::config::Settings;
use crate::provider::ProviderError;
use crate::providers::{self, Model, Provider, CUSTOM, CUSTOM_KEY_FILE};
use crate::setup::{default_codex_efforts, key_place, save_key_file, service_lines, write_config_updates};
use crate::store::now_secs;
use crate::stream::pause;

const CODE_LASTS_S: f64 = 900.0;
const FIRST_CODEX_MODEL: &str = "gpt-6-luna";

const EFFORTS: [&str; 6] = ["low", "medium", "high", "xhigh", "max", "ultra"];

/// A model from the last `model.list`, and the level to start it on.
pub struct Offer {
    id: String,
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
        "provider.list" => Act::Now(Ok(list_providers(&app.settings()))),
        "provider.use" => Act::Now(use_provider(app, &p)),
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
    known: Option<&'static Provider>,
    base_url: String,
    key_file: &'static str,
}

/// The id the app knows the current service by.
fn current(s: &Settings) -> &str {
    if s.is_codex() {
        "codex"
    } else if s.is_local() {
        "local"
    } else {
        providers::of(s).map_or(CUSTOM, |p| p.id)
    }
}

/// Every service the person can pick, in the order to show them.
fn list_providers(s: &Settings) -> Value {
    let now = current(s);
    let mut list: Vec<Value> = providers::PROVIDERS
        .iter()
        .map(|p| {
            json!({
                "id": p.id, "name": p.name, "note": p.note, "kind": "key", "key_url": p.key_url,
                "ready": key_place(s, p).is_some(), "active": now == p.id,
            })
        })
        .collect();
    list.push(json!({
        "id": "codex", "name": "ChatGPT", "note": "Sign in with a Plus or Pro plan, no key", "kind": "signin",
        "ready": codex_auth::load_tokens(s).ok().flatten().is_some(), "active": now == "codex",
    }));
    let mut other = json!({
        "id": CUSTOM, "name": "Another service", "note": "Anything OpenAI-compatible, by its address", "kind": "address",
        "ready": now == CUSTOM && crate::config::load_api_key(s).is_ok(), "active": now == CUSTOM,
    });
    if now == CUSTOM {
        other["base_url"] = json!(s.base_url);
    }
    list.push(other);
    json!({ "providers": list, "current": now })
}

/// Thinking for a model nobody has chosen a level for yet.
fn fresh_level(levels: &[impl AsRef<str>]) -> [(&'static str, toml::Value); 2] {
    let (on, level) = providers::first_level(levels);
    [("thinking", toml::Value::Boolean(on)), ("reasoning_effort", text(level))]
}

/// Goes over to a service that already has its key or sign-in.
fn use_provider(app: &App, p: &Value) -> Reply {
    let s = app.settings();
    let id = params(p, "provider")?;
    let model = maybe(p, "model").map(good_model).transpose()?;
    let same = current(&s) == id;
    let mut updates = if id == "codex" {
        if codex_auth::load_tokens(&s).ok().flatten().is_none() {
            return Err(AppError::new("signed_out", "Chelus isn't signed in to ChatGPT yet."));
        }
        let model = model.unwrap_or_else(|| if same { s.model.clone() } else { FIRST_CODEX_MODEL.to_string() });
        let base = if same { s.base_url.clone() } else { CODEX_BASE_URL.to_string() };
        vec![("provider", text("codex")), ("base_url", text(&base)), ("model", text(&model))]
    } else if same && id != "local" {
        // Only the model can change; the address may be one of the person's own.
        vec![("model", text(model.as_deref().unwrap_or(&s.model)))]
    } else if let Some(known) = providers::PROVIDERS.iter().find(|x| x.id == id) {
        if key_place(&s, known).is_none() {
            return Err(AppError::new("signed_out", format!("Chelus has no key for {} yet.", known.name)));
        }
        let mut lines = service_lines(&s, known);
        let model = model.unwrap_or_else(|| known.model.to_string());
        lines.extend(fresh_level(providers::levels(known, &model)));
        lines.push(("model", text(&model)));
        lines
    } else {
        return Err(AppError::bad("There is no saved service by that name."));
    };
    if id == "codex" && !same {
        updates.extend(fresh_level(&["medium"]));
    }
    let v = save(app, &s, &updates)?;
    app.jobs.poke();
    Ok(v)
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
    let id = params(p, "provider")?;
    let named = providers::PROVIDERS.iter().find(|x| x.id == id);
    let (base_url, key_file) = match (named, base) {
        (Some(p), base) => (base.unwrap_or_else(|| p.base_url.to_string()), p.key_file),
        (None, Some(base)) if id == CUSTOM => (base, CUSTOM_KEY_FILE),
        (None, None) if id == CUSTOM => return Err(AppError::bad("base_url is missing")),
        _ => return Err(AppError::bad("There is no provider by that name; provider.list has them.")),
    };
    // `openai` has always stood for any compatible service, so there the address decides.
    let known = if id == "openai" { providers::by_address(&base_url) } else { named };
    // A key must not go to one service while it is meant for another.
    if id != "openai" && providers::by_address(&base_url).is_some_and(|other| other.id != id) {
        return Err(AppError::bad("That address belongs to another service in the list."));
    }
    Ok((Service { provider: id.to_string(), known, base_url, key_file }, key))
}

/// What to call a service in messages.
pub(super) fn host_of(base: &str) -> String {
    if let Some(p) = providers::by_address(base) {
        return p.name.to_string();
    }
    url::Url::parse(base).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_else(|| base.to_string())
}

fn check(p: &Value) -> Reply {
    let (sv, key) = service(p)?;
    let http = agent();
    let failed = |e: ProviderError| AppError::from_provider(&e, &host_of(&sv.base_url));
    let list = providers::fetch_models(&http, sv.known, &sv.base_url, &key).map_err(failed)?;
    let checked = match &list {
        Some(_) => providers::key_works(&http, sv.known, &sv.base_url, &key).map_err(failed)? == Some(true),
        None => false,
    };
    let names: Vec<&str> = list.iter().flatten().map(|m| m.id.as_str()).collect();
    let usual = sv.known.filter(|_| names.is_empty()).map(providers::usual_models).unwrap_or_default();
    let rows: Vec<Value> = list.iter().flatten().chain(&usual).map(row).collect();
    Ok(json!({ "ok": true, "checked": checked, "models": names, "list": rows }))
}

fn save_key(app: &App, p: &Value) -> Reply {
    let (sv, key) = service(p)?;
    let s = app.settings();
    let model = match maybe(p, "model") {
        Some(m) => good_model(m)?,
        None if s.provider == sv.provider && s.base_url == sv.base_url => s.model.clone(),
        None => match sv.known {
            Some(p) => p.model.to_string(),
            None => return Err(AppError::bad("model is missing")),
        },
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
    if s.provider != sv.provider || s.base_url != sv.base_url {
        match sv.known.filter(|p| p.id != "deepseek") {
            Some(p) => updates.extend(fresh_level(providers::levels(p, &model))),
            None => {
                updates.push(("thinking", toml::Value::Boolean(false)));
                updates.push(("reasoning_effort", text("high")));
            }
        }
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

fn row(m: &Model) -> Value {
    json!({ "id": m.id, "name": m.name, "reasoning": m.levels })
}

fn models(app: &App) -> Reply {
    let s = &*app.settings();
    let from = |e: ProviderError| AppError::from_provider(&e, &super::host(s));
    let known = providers::of(s);
    let mut mine = Model::named(known, &s.model);
    let mut usual: Vec<(String, String)> = Vec::new();
    let mut list: Vec<Model> = if s.is_codex() {
        let own = |efforts: &[(String, String)]| {
            std::iter::once("off".to_string()).chain(
                // A level Chelus doesn't know is one it couldn't save either.
                efforts.iter().map(|e| e.0.clone()).filter(|e| EFFORTS.contains(&e.as_str())),
            )
            .collect::<Vec<_>>()
        };
        let default = own(&default_codex_efforts());
        mine.levels = default.clone();
        let http = agent();
        let token = codex_auth::get_valid_access_token(&http, s, None, None).map_err(from)?;
        codex_auth::fetch_models(&http, &s.base_url, &token)
            .map_err(|e| AppError::from_text(&e, "provider_refused"))?
            .into_iter()
            .filter(|m| m.visible)
            .map(|m| {
                let mut levels = own(&m.efforts);
                if levels.len() < 2 {
                    levels = default.clone();
                }
                if levels.contains(&m.default_effort) {
                    usual.push((m.slug.clone(), m.default_effort.clone()));
                }
                Model { levels, id: m.slug, name: m.display_name }
            })
            .collect()
    } else {
        let key = crate::config::load_api_key(s).map_err(|e| AppError::from_text(&e.0, "signed_out"))?;
        let got = providers::fetch_models(&agent(), known, &s.base_url, &key).map_err(from)?.unwrap_or_default();
        if got.is_empty() { known.map(providers::usual_models).unwrap_or_default() } else { got }
    };
    if !list.iter().any(|m| m.id == s.model) {
        list.insert(0, mine);
    }
    *lock(&app.offered) = list
        .iter()
        .map(|m| {
            let default = match usual.iter().find(|u| u.0 == m.id) {
                Some(u) => u.1.clone(),
                None => match providers::first_level(&m.levels) {
                    (true, level) => level.to_string(),
                    (false, _) => "off".to_string(),
                },
            };
            Offer { id: m.id.clone(), reasoning: m.levels.clone(), default }
        })
        .collect();
    Ok(json!({ "models": list.iter().map(row).collect::<Vec<_>>(), "current": s.model, "reasoning": reasoning(s) }))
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
