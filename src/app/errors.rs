//! Errors the app can act on: a fixed `type`, a sentence for the screen, and the raw cause.

use serde_json::{json, Map, Value};

use crate::provider::{ErrorKind, ProviderError};
use crate::store::now_secs;

#[derive(Debug, Clone)]
pub struct AppError {
    pub kind: &'static str,
    pub message: String,
    pub extra: Map<String, Value>,
}

pub type Reply = Result<Value, AppError>;

impl AppError {
    pub fn new(kind: &'static str, message: impl Into<String>) -> Self {
        Self { kind, message: message.into(), extra: Map::new() }
    }

    pub fn bad(message: impl Into<String>) -> Self {
        Self::new("bad_request", message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new("not_found", message)
    }

    pub fn with(mut self, key: &str, val: Value) -> Self {
        self.extra.insert(key.to_string(), val);
        self
    }

    /// An error known only by its text, such as one from a tool, a job or the file system.
    pub fn from_text(text: &str, otherwise: &'static str) -> Self {
        let kind = classify(text).unwrap_or(otherwise);
        let message = if matches!(kind, "failed" | "internal" | "bad_request" | "not_found" | "changed") {
            text.to_string()
        } else {
            sentence(kind, "the model service")
        };
        let e = Self::new(kind, message);
        if e.message == text { e } else { e.with("detail", json!(text)) }
    }

    pub fn from_provider(e: &ProviderError, host: &str) -> Self {
        let kind = match e.kind {
            ErrorKind::Offline => "offline",
            ErrorKind::Timeout => "timeout",
            ErrorKind::SignedOut => "signed_out",
            ErrorKind::KeyRejected => "key_rejected",
            ErrorKind::NoCredit => "no_credit",
            ErrorKind::RateLimited => "rate_limited",
            ErrorKind::ProviderDown => "provider_down",
            ErrorKind::ProviderRefused => "provider_refused",
            ErrorKind::Busy => "busy",
            ErrorKind::Stopped => "stopped",
            ErrorKind::Internal => return Self::from_text(&e.message, "internal"),
        };
        let mut out = Self::new(kind, sentence(kind, host)).with("detail", json!(crate::compaction::redact(&e.message, true)));
        if let (ErrorKind::RateLimited, Some(secs)) = (e.kind, e.retry_after) {
            out = out.with("retry_at", json!(now_secs() + secs));
        }
        out
    }

    pub fn json(&self) -> Value {
        let mut m = self.extra.clone();
        m.insert("type".to_string(), json!(self.kind));
        m.insert("message".to_string(), json!(self.message));
        Value::Object(m)
    }
}

fn sentence(kind: &str, host: &str) -> String {
    match kind {
        "offline" => format!("Couldn't reach {host}. This device may have no connection."),
        "timeout" => format!("{host} took too long to answer."),
        "signed_out" => "Chelus isn't signed in to a model.".to_string(),
        "key_rejected" => format!("{host} turned the key down."),
        "no_credit" => format!("The account at {host} is out of credit."),
        "rate_limited" => format!("{host} is asking Chelus to slow down."),
        "provider_down" => format!("{host} is having problems of its own."),
        "provider_refused" => format!("{host} refused the request."),
        "phone_full" => "This device is out of space.".to_string(),
        "base_damaged" => "The Linux tools are missing or damaged.".to_string(),
        "busy" => "That conversation is already working.".to_string(),
        "stopped" => "You stopped this.".to_string(),
        _ => "Something went wrong inside Chelus.".to_string(),
    }
}

pub fn classify(text: &str) -> Option<&'static str> {
    let t = text.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    Some(if has(&["cancelled by the owner", "cancelled with /stop"]) {
        "stopped"
    } else if has(&["no space left", "disk is full", "os error 28", "enough free space"]) {
        "phone_full"
    } else if has(&["dpkg was interrupted", "unmet dependencies", "failed to run bash", "failed to run sh"]) {
        "base_damaged"
    } else if has(&["not signed in", "chelus login", "no api key configured", "token refresh failed"]) {
        "signed_out"
    } else if has(&["api key was rejected", "returned http 401"]) {
        "key_rejected"
    } else if has(&["out of balance", "insufficient_quota"]) {
        "no_credit"
    } else if has(&["rate limited", "http 429"]) {
        "rate_limited"
    } else if has(&["provider server error", "returned http 5"]) {
        "provider_down"
    } else if has(&["returned http 4"]) {
        "provider_refused"
    } else if has(&[
        "could not reach", "network error", "dns failed", "broke off", "could not resolve",
        "failed to fetch", "temporary failure resolving", "network is unreachable",
    ]) {
        "offline"
    } else if has(&["timed out", "took longer than"]) {
        "timeout"
    } else {
        return None;
    })
}
