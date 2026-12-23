//! The API services Chelus knows by name: where they are, how they want to be asked, which models
//! they list and how hard those can be told to think.

use serde::Deserialize;
use serde_json::Value;

use crate::config::Settings;
use crate::provider::{http_error, transport_error, ProviderError};

/// The request format a service speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wire {
    /// OpenAI's chat completions, which nearly everyone copies.
    Chat,
    /// OpenAI's Responses API: the only one where its current models think and use tools.
    Responses,
    /// Anthropic's Messages API.
    Claude,
}

#[derive(Debug)]
pub struct Provider {
    pub id: &'static str,
    pub name: &'static str,
    pub note: &'static str,
    pub base_url: &'static str,
    pub key_env: &'static str,
    pub key_file: &'static str,
    /// Where a person gets a key.
    pub key_url: &'static str,
    /// Used when nobody picked a model.
    pub model: &'static str,
    /// Room for one answer, thinking included.
    pub max_tokens: i64,
    pub wire: Wire,
}

pub const CLAUDE_VERSION: &str = "2026-10-21";
/// Settings with this provider speak the Responses API at any `base_url`.
pub const RESPONSES_ALIAS: &str = "openai-responses";
/// Any other OpenAI-compatible service, with its own `base_url` and key.
pub const CUSTOM: &str = "custom";
pub const CUSTOM_KEY_FILE: &str = "custom.key";

/// In the order people see them.
pub static PROVIDERS: [Provider; 10] = [
    Provider {
        id: "openrouter",
        name: "OpenRouter",
        note: "One key for hundreds of models, some of them free",
        base_url: "https://openrouter.ai/api/v1",
        key_env: "OPENROUTER_API_KEY",
        key_file: "openrouter.key",
        key_url: "https://openrouter.ai/settings/keys",
        model: "openrouter/auto",
        max_tokens: 8192,
        wire: Wire::Chat,
    },
    Provider {
        id: "anthropic",
        name: "Anthropic",
        note: "Claude",
        base_url: "https://api.anthropic.com/v1",
        key_env: "ANTHROPIC_API_KEY",
        key_file: "anthropic.key",
        key_url: "https://platform.claude.com/settings/keys",
        model: "claude-opus-5-6",
        max_tokens: 16_000,
        wire: Wire::Claude,
    },
    Provider {
        id: "openai",
        name: "OpenAI",
        note: "GPT, with an API key (not a ChatGPT plan)",
        base_url: "https://api.openai.com/v1",
        key_env: "OPENAI_API_KEY",
        key_file: "openai.key",
        key_url: "https://platform.openai.com/api-keys",
        model: "gpt-6-luna",
        max_tokens: 16_000,
        wire: Wire::Responses,
    },
    Provider {
        id: "gemini",
        name: "Google Gemini",
        note: "Gemini, with a key from AI Studio",
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai",
        key_env: "GEMINI_API_KEY",
        key_file: "gemini.key",
        key_url: "https://aistudio.google.com/apikey",
        model: "gemini-flash-latest",
        max_tokens: 8192,
        wire: Wire::Chat,
    },
    Provider {
        id: "xai",
        name: "xAI",
        note: "Grok",
        base_url: "https://api.x.ai/v1",
        key_env: "XAI_API_KEY",
        key_file: "xai.key",
        key_url: "https://console.x.ai",
        model: "grok-4.7",
        max_tokens: 16_000,
        wire: Wire::Responses,
    },
    Provider {
        id: "deepseek",
        name: "DeepSeek",
        note: "Pay as you go, cheap",
        base_url: "https://api.deepseek.com",
        key_env: "DEEPSEEK_API_KEY",
        key_file: "deepseek.key",
        key_url: "https://platform.deepseek.com/api_keys",
        model: "deepseek-flash",
        max_tokens: 2048,
        wire: Wire::Chat,
    },
    Provider {
        id: "mistral",
        name: "Mistral",
        note: "Mistral Large, Medium and Small",
        base_url: "https://api.mistral.ai/v1",
        key_env: "MISTRAL_API_KEY",
        key_file: "mistral.key",
        key_url: "https://console.mistral.ai/api-keys",
        model: "mistral-medium-latest",
        max_tokens: 8192,
        wire: Wire::Chat,
    },
    Provider {
        id: "groq",
        name: "Groq",
        note: "Open models, very fast",
        base_url: "https://api.groq.com/openai/v1",
        key_env: "GROQ_API_KEY",
        key_file: "groq.key",
        key_url: "https://console.groq.com/keys",
        model: "openai/gpt-oss-120b",
        // Groq counts the room asked for against its per-minute limit.
        max_tokens: 4096,
        wire: Wire::Chat,
    },
    Provider {
        id: "moonshot",
        name: "Moonshot AI",
        note: "Kimi",
        base_url: "https://api.moonshot.ai/v1",
        key_env: "MOONSHOT_API_KEY",
        key_file: "moonshot.key",
        key_url: "https://platform.kimi.ai/console/api-keys",
        model: "kimi-k3",
        max_tokens: 16_000,
        wire: Wire::Chat,
    },
    Provider {
        id: "zai",
        name: "Z.ai",
        note: "GLM",
        base_url: "https://api.z.ai/api/paas/v4",
        key_env: "ZAI_API_KEY",
        key_file: "zai.key",
        key_url: "https://z.ai/manage-apikey/apikey-list",
        model: "glm-5.4",
        max_tokens: 8192,
        wire: Wire::Chat,
    },
];

pub fn find(id: &str) -> Option<&'static Provider> {
    let id = if id == RESPONSES_ALIAS { "openai" } else { id };
    PROVIDERS.iter().find(|p| p.id == id)
}

fn host_of(url: &str) -> Option<String> {
    url::Url::parse(url).ok()?.host_str().map(str::to_ascii_lowercase)
}

/// The service that answers at this address, if it is one Chelus knows.
pub fn by_address(base_url: &str) -> Option<&'static Provider> {
    let host = host_of(base_url)?;
    PROVIDERS.iter().find(|p| host_of(p.base_url).as_deref() == Some(host.as_str()))
}

/// Which service the settings mean. `provider = "openai"` has always stood for any compatible
/// service, so there the address decides. None: a custom or local server, or ChatGPT.
pub fn of(s: &Settings) -> Option<&'static Provider> {
    if s.is_local() || s.is_codex() || s.provider == CUSTOM {
        return None;
    }
    if s.provider == "openai" {
        return by_address(&s.base_url);
    }
    find(&s.provider)
}

/// The service's name for people.
pub fn label(s: &Settings) -> &'static str {
    if s.is_codex() {
        return "ChatGPT (Codex OAuth)";
    }
    if s.is_local() {
        return "Local server";
    }
    of(s).map_or("OpenAI-compatible API", |p| p.name)
}

pub fn is_known(id: &str) -> bool {
    id == CUSTOM || find(id).is_some()
}

// ---- Thinking

const RANK: [&str; 6] = ["low", "medium", "high", "xhigh", "max", "ultra"];
pub const ALL_LEVELS: &[&str] = &["off", "low", "medium", "high", "xhigh", "max"];

/// What to tell the service about thinking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Think {
    /// Nothing: the model has no such setting, or none that is known.
    Unsaid,
    Off,
    Level(&'static str),
}

/// First two numbers after `prefix`, as in gpt-5.6 or claude-opus-4-8.
fn version(id: &str, prefix: &str) -> Option<(u32, u32)> {
    let rest = &id[id.find(prefix)? + prefix.len()..];
    let mut nums = rest.split(['.', '-', '_', ':']).map(|n| {
        // A date such as 20251001 isn't a version.
        if n.len() <= 2 { n.parse::<u32>().ok() } else { None }
    });
    Some((nums.next()??, nums.next().flatten().unwrap_or(0)))
}

/// (version, line) of a Claude model; None for a name that doesn't say.
pub fn claude_version(id: &str) -> Option<((u32, u32), &'static str)> {
    ["opus", "sonnet", "haiku", "fable", "mythos"]
        .into_iter()
        .find_map(|line| Some((version(id, &format!("{line}-"))?, line)))
}

/// The levels a model takes, going by its name. Empty: it has no such setting.
pub fn levels(p: &Provider, model: &str) -> &'static [&'static str] {
    let id = model.to_ascii_lowercase();
    match p.id {
        "openrouter" => ALL_LEVELS,
        "anthropic" => match claude_version(&id) {
            Some((v, "haiku")) if v < (5, 0) => &["off", "low", "medium", "high"],
            Some((v, _)) if v < (4, 6) => &["off", "low", "medium", "high"],
            Some(((4, 6), _)) => &["off", "low", "medium", "high", "max"],
            Some((v, _)) if v < (5, 0) => ALL_LEVELS,
            Some(((5, 0), "sonnet") | (_, "haiku")) => ALL_LEVELS,
            // These always think; low is as little as they go.
            _ => &["low", "medium", "high", "xhigh", "max"],
        },
        "openai" => match version(&id, "gpt-") {
            Some(v) if v >= (5, 6) => ALL_LEVELS,
            Some(v) if v >= (5, 2) => &["off", "low", "medium", "high", "xhigh"],
            Some(v) if v >= (5, 0) => &["low", "medium", "high"],
            Some(_) => &[],
            None if id.starts_with('o') && id.as_bytes().get(1).is_some_and(u8::is_ascii_digit) => {
                &["low", "medium", "high"]
            }
            None => &[],
        },
        "gemini" => {
            if id.contains("gemini-2.5-flash") {
                &["off", "low", "medium", "high"]
            } else if id.contains("gemini-2.0") || id.contains("gemini-1") || id.contains("gemma") {
                &[]
            } else {
                &["low", "medium", "high"]
            }
        }
        "xai" => {
            if id.contains("non-reasoning") {
                &[]
            } else if id.contains("grok-4.3") {
                &["off", "low", "medium"]
            } else {
                &["low", "medium", "high", "xhigh"]
            }
        }
        "deepseek" => &["off", "low", "high", "max"],
        "mistral" => {
            if id.contains("mistral-large") {
                &["low", "medium", "high"]
            } else if id.contains("mistral-medium") || id.contains("mistral-small") {
                &["off", "high"]
            } else if id.contains("glm-5") {
                &["low", "high", "max"]
            } else {
                &[]
            }
        }
        "groq" => {
            if id.contains("gpt-oss") || id.contains("muse-spark") {
                &["low", "medium", "high"]
            } else if id.contains("qwen") {
                &["off", "low", "medium", "high"]
            } else {
                &[]
            }
        }
        "moonshot" => {
            if id.contains("kimi-k2") {
                &["off", "high"]
            } else if id.contains("kimi-k") {
                &["low", "high", "max"]
            } else {
                &[]
            }
        }
        "zai" => match version(&id, "glm-") {
            Some(v) if v >= (5, 3) => &["low", "high", "max"],
            Some((5, 2)) => &["off", "high", "max"],
            Some(v) if v >= (4, 6) => &["off", "high"],
            _ => &[],
        },
        _ => &[],
    }
}

/// The nearest level the model has to the one in the settings.
pub fn think(levels: &[&'static str], on: bool, wanted: &str) -> Think {
    let on_levels: Vec<&'static str> = levels.iter().copied().filter(|l| *l != "off").collect();
    let Some(lowest) = on_levels.first() else {
        return Think::Unsaid;
    };
    if !on {
        return if levels.contains(&"off") { Think::Off } else { Think::Level(lowest) };
    }
    if let Some(l) = on_levels.iter().find(|l| **l == wanted) {
        return Think::Level(l);
    }
    if wanted == "medium" && on_levels.contains(&"high") {
        return Think::Level("high");
    }
    let rank = |l: &str| RANK.iter().position(|r| *r == l).unwrap_or(1);
    let best = on_levels.iter().rev().find(|l| rank(l) <= rank(wanted));
    Think::Level(best.unwrap_or(lowest))
}

pub fn think_of(p: &Provider, s: &Settings) -> Think {
    think(levels(p, &s.model), s.thinking, &s.reasoning_effort)
}

/// What a fresh start with this model should be set to: (thinking, level).
pub fn first_level(levels: &[impl AsRef<str>]) -> (bool, &'static str) {
    let has = |l: &str| levels.iter().any(|x| x.as_ref() == l);
    if has("medium") {
        (true, "medium")
    } else if has("off") || levels.is_empty() {
        (false, "medium")
    } else {
        (true, "low")
    }
}

/// Whether earlier turns must come back with their thinking, so it has to be kept.
pub fn keeps_thinking(p: &Provider, model: &str) -> bool {
    match p.id {
        "deepseek" | "moonshot" | "zai" | "mistral" => true,
        "openrouter" => ["deepseek/", "moonshotai/", "z-ai/"].iter().any(|m| model.starts_with(m)),
        _ => false,
    }
}

// ---- The lists of models

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub id: String,
    pub name: String,
    /// With `off` where thinking can be turned off. Empty: no such setting.
    pub levels: Vec<String>,
}

impl Model {
    pub fn named(p: Option<&Provider>, id: &str) -> Self {
        let levels = p.map_or(&[][..], |p| levels(p, id));
        Self { id: id.to_string(), name: id.to_string(), levels: levels.iter().map(|l| l.to_string()).collect() }
    }
}

/// Names to offer when the service has no list, or can't be asked for it now.
pub fn usual_models(p: &Provider) -> Vec<Model> {
    let names: &[&str] = match p.id {
        "zai" => &["glm-5.4", "glm-5.3", "glm-5.3-flash", "glm-5.2", "glm-5.1", "glm-5", "glm-4.7", "glm-4.6"],
        _ => std::slice::from_ref(&p.model),
    };
    names.iter().map(|id| Model::named(Some(p), id)).collect()
}

// Only what is needed is read, straight from the network: OpenRouter's list is over a megabyte.
#[derive(Deserialize)]
struct Listing {
    data: Option<Vec<Row>>,
}

#[derive(Deserialize)]
struct Row {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    created: Option<f64>,
    #[serde(default)]
    capabilities: Option<Capabilities>,
    #[serde(default)]
    reasoning: Option<Reasoning>,
    #[serde(default)]
    supported_parameters: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct Capabilities {
    /// Mistral
    #[serde(default)]
    function_calling: Option<bool>,
    /// Anthropic
    #[serde(default)]
    effort: Option<Value>,
    #[serde(default)]
    thinking: Option<Value>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Reasoning {
    Known {
        #[serde(default)]
        mandatory: bool,
        #[serde(default)]
        supported_efforts: Option<Vec<Option<String>>>,
    },
    Other(serde::de::IgnoredAny),
}

const LIST_MAX: u64 = 8 * 1024 * 1024;

/// Names of models that can't hold a conversation with tools.
const NOT_CHAT: [&str; 22] = [
    "embed", "whisper", "tts", "audio", "realtime", "transcribe", "image", "imagine", "veo", "moderation", "dall-e",
    "sora", "guard", "ocr", "aqa", "lyria", "orpheus", "live", "robotics", "instruct", "search", "computer-use",
];

fn usable(p: &Provider, id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    let right_kind = match p.id {
        "openrouter" => return true,
        "openai" => id.starts_with("gpt-") || (id.starts_with('o') && id.as_bytes().get(1).is_some_and(u8::is_ascii_digit)),
        "gemini" => id.starts_with("gemini-"),
        "xai" => id.starts_with("grok-"),
        _ => true,
    };
    right_kind && (p.id == "deepseek" || !NOT_CHAT.iter().any(|w| id.contains(w)))
}

fn row_levels(p: &Provider, row: &Row) -> Vec<String> {
    let own = |l: &[&str]| l.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    if p.wire == Wire::Claude {
        if let Some(c) = &row.capabilities {
            let yes = |v: &Option<Value>, path: &str| {
                v.as_ref().and_then(|v| v.pointer(path)).and_then(Value::as_bool).unwrap_or(false)
            };
            if yes(&c.effort, "/supported") {
                let mut out: Vec<String> = ["low", "medium", "high", "xhigh", "max"]
                    .iter()
                    .filter(|l| yes(&c.effort, &format!("/{l}/supported")))
                    .map(|l| l.to_string())
                    .collect();
                if levels(p, &row.id).contains(&"off") && yes(&c.thinking, "/types/disabled/supported") {
                    out.insert(0, "off".to_string());
                }
                return out;
            }
        }
        return own(levels(p, &row.id));
    }
    if p.id == "openrouter" {
        let named = |w: &str| row.supported_parameters.as_ref().is_none_or(|l| l.iter().any(|x| x == w));
        if row.supported_parameters.is_some() && !named("reasoning") && row.reasoning.is_none() {
            return Vec::new();
        }
        let (mandatory, efforts) = match &row.reasoning {
            Some(Reasoning::Known { mandatory, supported_efforts }) => (*mandatory, supported_efforts.as_ref()),
            _ => (false, None),
        };
        let takes = |l: &str| efforts.is_none_or(|e| e.iter().flatten().any(|x| x == l));
        return ALL_LEVELS
            .iter()
            .filter(|l| if **l == "off" { !mandatory } else { takes(l) })
            .map(|l| l.to_string())
            .collect();
    }
    own(levels(p, &row.id))
}

/// Puts the key where the service looks for it.
pub fn sign(req: ureq::Request, p: Option<&Provider>, key: &str) -> ureq::Request {
    let claude = p.is_some_and(|p| p.wire == Wire::Claude);
    let req = if claude { req.set("anthropic-version", CLAUDE_VERSION) } else { req };
    match (key.is_empty(), claude) {
        (true, _) => req,
        (false, true) => req.set("x-api-key", key),
        (false, false) => req.set("Authorization", &format!("Bearer {key}")),
    }
}

/// The service's models, best guess for a default first, or nothing if it has no such list.
pub fn fetch_models(
    http: &ureq::Agent,
    p: Option<&Provider>,
    base: &str,
    key: &str,
) -> Result<Option<Vec<Model>>, ProviderError> {
    let base = base.trim_end_matches('/');
    let query = match p.map(|p| p.id) {
        Some("openrouter") => "?supported_parameters=tools&sort=most-popular",
        Some("anthropic") => "?limit=1000",
        _ => "",
    };
    let req = http.get(&format!("{base}/models{query}")).set("Accept", "application/json");
    let resp = match sign(req, p, key).call() {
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
    use std::io::Read;
    let body = std::io::BufReader::new(resp.into_reader().take(LIST_MAX));
    let Ok(Listing { data: Some(mut rows) }) = serde_json::from_reader(body) else {
        return Ok(None);
    };
    for r in &mut rows {
        if let Some(short) = r.id.strip_prefix("models/") {
            r.id = short.to_string();
        }
    }
    rows.retain(|r| {
        !r.id.is_empty()
            && p.is_none_or(|p| usable(p, &r.id))
            && r.capabilities.as_ref().is_none_or(|c| c.function_calling != Some(false))
    });
    if !matches!(p.map(|p| p.id), Some("openrouter" | "anthropic")) {
        // Newest first where the service says when; the rest by name.
        rows.sort_by(|a, b| {
            let when = |r: &Row| r.created.unwrap_or(0.0);
            when(b).total_cmp(&when(a)).then_with(|| a.id.cmp(&b.id))
        });
    }
    let mut seen = std::collections::HashSet::new();
    rows.retain(|r| seen.insert(r.id.clone()));
    Ok(Some(
        rows.into_iter()
            .map(|r| {
                let levels = p.map(|p| row_levels(p, &r)).unwrap_or_default();
                let name = if p.is_some_and(|p| matches!(p.id, "openrouter" | "anthropic")) {
                    r.display_name.or(r.name)
                } else {
                    None
                };
                Model { name: name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| r.id.clone()), id: r.id, levels }
            })
            .collect(),
    ))
}

/// Whether the service accepts the key, without paying for an answer. None: it can't be told.
/// Call this once the list of models came back.
pub fn key_works(http: &ureq::Agent, p: Option<&Provider>, base: &str, key: &str) -> Result<Option<bool>, ProviderError> {
    let base = base.trim_end_matches('/');
    if p.is_some_and(|p| p.id == "openrouter") {
        // Its list is open to anyone; this address tells about the key itself.
        return match sign(http.get(&format!("{base}/key")), p, key).call() {
            Ok(_) => Ok(Some(true)),
            Err(ureq::Error::Status(401 | 403, r)) => Err(http_error(401, r)),
            Err(_) => Ok(None),
        };
    }
    // A list that is shown without a key says nothing about the key.
    let open = match sign(http.get(&format!("{base}/models")), p, "").call() {
        Ok(_) => true,
        Err(ureq::Error::Status(..)) => false,
        Err(_) => return Ok(None),
    };
    Ok(if open { None } else { Some(true) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_service_is_whole_and_has_a_file_and_address_of_its_own() {
        for (i, p) in PROVIDERS.iter().enumerate() {
            assert!(p.base_url.starts_with("https://") && !p.base_url.ends_with('/'), "{}", p.id);
            assert!(p.key_url.starts_with("https://"));
            assert!(usable(p, p.model), "{}", p.id);
            assert_eq!(by_address(p.base_url).unwrap().id, p.id);
            for q in &PROVIDERS[i + 1..] {
                assert!(p.id != q.id && p.key_file != q.key_file && p.key_env != q.key_env);
            }
        }
    }

    #[test]
    fn levels_follow_the_model() {
        let l = |p: &str, m: &str| levels(find(p).unwrap(), m).to_vec();
        assert_eq!(l("anthropic", "claude-opus-5-6")[0], "low");
        assert_eq!(l("anthropic", "claude-sonnet-5"), ALL_LEVELS);
        assert_eq!(l("anthropic", "claude-haiku-5-5"), ALL_LEVELS);
        assert_eq!(l("anthropic", "claude-haiku-4-5-20251001"), ["off", "low", "medium", "high"]);
        assert_eq!(l("anthropic", "claude-something-new")[0], "low");
        assert_eq!(l("openai", "gpt-6.3-astra"), ALL_LEVELS);
        assert_eq!(l("openai", "gpt-5"), ["low", "medium", "high"]);
        assert!(l("openai", "gpt-4.1").is_empty() && l("openai", "gpt-4o").is_empty());
        assert_eq!(l("openai", "o3")[0], "low");
        assert_eq!(l("zai", "glm-5.4"), ["low", "high", "max"]);
        assert_eq!(l("zai", "glm-4.7"), ["off", "high"]);
        assert!(l("groq", "llama-3.3-70b-versatile").is_empty());
    }

    #[test]
    fn a_level_the_model_lacks_becomes_the_nearest_it_has() {
        assert_eq!(think(&["low", "high", "max"], true, "medium"), Think::Level("high"));
        assert_eq!(think(&["low", "high", "max"], true, "ultra"), Think::Level("max"));
        assert_eq!(think(&["low", "medium", "high"], true, "xhigh"), Think::Level("high"));
        assert_eq!(think(&["off", "high"], true, "low"), Think::Level("high"));
        assert_eq!(think(&["low", "medium"], false, "high"), Think::Level("low"));
        assert_eq!(think(&["off", "high"], false, "high"), Think::Off);
        assert_eq!(think(&[], true, "high"), Think::Unsaid);
    }
}
