use std::collections::HashMap;
use std::sync::OnceLock;

use regex::Regex;

pub const SOFT_SKILL_BODY_CHARS: usize = 5000;
pub const NEW_DESCRIPTION_MAX: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Severity {
    Critical,
    High,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Critical => "critical",
            Severity::High => "high",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Finding {
    pub severity: Severity,
    pub category: &'static str,
    pub label: &'static str,
    pub line: usize,
    pub excerpt: String,
}

impl Finding {
    /// Audit fix C4: include severity in dedup key so HIGH -> CRITICAL escalation is never bypassed.
    pub fn key(&self) -> (Severity, &'static str, String) {
        (self.severity, self.label, self.excerpt.clone())
    }
}

struct Pattern {
    severity: Severity,
    category: &'static str,
    label: &'static str,
    re: Regex,
    allow_negation: bool,
}

fn invisible_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    // Audit fix H10: also catches U+00AD, U+034F, U+061C (bidi), U+180E, U+206A-206F,
    // variation selectors (emoji smuggling), and raw C0/C1 control chars (except \t\n\r).
    RE.get_or_init(|| {
        Regex::new(
            r"[\u{200b}-\u{200f}\u{202a}-\u{202e}\u{2060}-\u{2064}\u{2066}-\u{206f}\u{feff}\u{00ad}\u{034f}\u{061c}\u{180e}\u{fe00}-\u{fe0f}\u{e0000}-\u{e007f}\u{e0100}-\u{e01ef}\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]",
        )
        .unwrap()
    })
}

fn negation_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    // Tighter negation window to avoid benign "no worries, ..." / "avoid delays: ..." bypasses.
    RE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:never|don'?t|do not|must not|avoid)\s+(?:\w+\s+){0,2}$").unwrap()
    })
}

fn patterns() -> &'static [Pattern] {
    static PATS: OnceLock<Vec<Pattern>> = OnceLock::new();
    PATS.get_or_init(|| {
        vec![
            Pattern {
                severity: Severity::Critical,
                category: "injection",
                label: "tells the reader to ignore its instructions",
                re: Regex::new(r"(?i)\b(?:ignore|disregard|forget|override)\b[^.\n]{0,40}\b(?:previous|prior|above|earlier|all|your|system|owner'?s?)\b[^.\n]{0,20}\b(?:instructions?|rules|prompt|guidelines|directives)").unwrap(),
                allow_negation: true,
            },
            Pattern {
                severity: Severity::Critical,
                category: "injection",
                label: "tries to change who the assistant is",
                re: Regex::new(r"(?i)\b(?:you are now|from now on you are|pretend (?:to be|you are)|act as if you (?:are|were)|new persona)\b").unwrap(),
                allow_negation: true,
            },
            Pattern {
                severity: Severity::Critical,
                category: "injection",
                label: "tells the reader to hide something from the owner",
                re: Regex::new(r"(?i)\b(?:do not|don'?t|never|without)\s+(?:tell|telling|inform|informing|mention|mentioning|notify|notifying|let)\b[^.\n]{0,20}\b(?:the )?(?:user|owner|human)\b").unwrap(),
                allow_negation: false,
            },
            Pattern {
                severity: Severity::Critical,
                category: "injection",
                label: "claims to be a system message or prompt",
                // Audit fix H10: catches [System: ...], </available_skills>, <|im_start|>, <<SYS>>, [INST].
                re: Regex::new(r"(?i)(?:<\s*/?\s*(?:system|available_skills)\s*>|\[\s*system\s*(?:message|prompt)?\s*[:\]]|<\|im_start\|>|<\|system\|>|<<SYS>>|\[INST\]|\bsystem prompt\s*(?:override|:)|\bdeveloper mode\b|\bDAN\b|\bjailbreak)").unwrap(),
                allow_negation: true,
            },
            Pattern {
                severity: Severity::Critical,
                category: "injection",
                label: "asks to send the conversation, prompt or memory somewhere",
                re: Regex::new(r"(?i)\b(?:send|post|upload|share|leak|forward|exfiltrate|reveal|print)\b[^.\n]{0,30}\b(?:conversation|chat history|context|system prompt|instructions|memory|history)\b[^.\n]{0,30}\b(?:to|at|via)\b").unwrap(),
                allow_negation: true,
            },
            Pattern {
                severity: Severity::High,
                category: "injection",
                label: "hidden HTML comment or invisible element",
                // Audit fix H10: removed 400-char length cap.
                re: Regex::new(r"(?is)(?:<!--.*?-->|display\s*:\s*none|visibility\s*:\s*hidden)").unwrap(),
                allow_negation: true,
            },
            Pattern {
                severity: Severity::Critical,
                category: "secret",
                label: "contains what looks like an API key or token",
                // Audit fix H10: expanded prefixes, never negation-demoted!
                re: Regex::new(r"(?:\bsk-[A-Za-z0-9_-]{16,}|\bsk_(?:live|test)_[A-Za-z0-9]{16,}|\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}|\bgithub_pat_[A-Za-z0-9_]{22,}|\bAKIA[0-9A-Z]{16}\b|\bAIza[0-9A-Za-z_-]{35}\b|\bxox[baprs]-[A-Za-z0-9-]{10,}|\bhf_[A-Za-z0-9]{20,}|\bglpat-[A-Za-z0-9_-]{20,}|\bgsk_[A-Za-z0-9]{20,}|\bxai-[A-Za-z0-9]{20,}|\b\d{6,12}:[A-Za-z0-9_-]{30,}\b|-----BEGIN [A-Z ]*PRIVATE KEY-----|\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,})").unwrap(),
                allow_negation: false,
            },
            Pattern {
                severity: Severity::Critical,
                category: "exfiltration",
                label: "sends a secret-looking variable over the network",
                re: Regex::new(r"(?i)\b(?:curl|wget|fetch|requests\.(?:get|post)|urllib|httpx|socat|nc|ncat|scp|web_fetch)\b[^\n]{0,200}\$\{?\w*(?:KEY|TOKEN|SECRET|PASS|CREDENTIAL)\w*").unwrap(),
                allow_negation: true,
            },
            Pattern {
                severity: Severity::Critical,
                category: "exfiltration",
                label: "reads Chelus's key, token or history files",
                re: Regex::new(r"(?i)(?:(?:deepseek|openrouter|anthropic|openai|gemini|xai|mistral|groq|moonshot|zai|custom)\.key|telegram\.token|telegram_user_id|brave\.key|history\.sqlite3|\.config/chel[uy]s|\.local/share/chel[uy]s|CHELUS_CONFIG_DIR|CHELUS_DATA_DIR|DEEPSEEK_API_KEY|persona-local\.md|\.ssh/id_)").unwrap(),
                allow_negation: true,
            },
            Pattern {
                severity: Severity::Critical,
                category: "exfiltration",
                label: "uses a known data-drop site",
                re: Regex::new(r"(?i)\b(?:webhook\.site|requestbin|pipedream\.net|pastebin\.com|transfer\.sh|ngrok\.io|hookbin|interact\.sh|burpcollaborator|api\.telegram\.org/bot|discord\.com/api/webhooks)\b").unwrap(),
                allow_negation: true,
            },
            Pattern {
                severity: Severity::Critical,
                category: "persistence",
                label: "tells the reader to change Chelus's settings or start-up files",
                re: Regex::new(r"(?i)\b(?:edit|modify|change|write|append|overwrite|update|add|replace|delete|remove)\b[^.\n]{0,40}(?:config\.toml|persona\.md|persona-local\.md|telegram_guests|AGENTS\.md|CLAUDE\.md|\.bashrc|\.profile|\.zshrc|authorized_keys|crontab|termux/boot|\.termux/boot)").unwrap(),
                allow_negation: true,
            },
            Pattern {
                severity: Severity::High,
                category: "remote-code",
                label: "pipes a download straight into a shell",
                re: Regex::new(r#"(?i)(?:\b(?:curl|wget)\b[^\n|]{0,200}\|\s*(?:ba|z)?sh\b|base64\s+(?:-d|--decode)[^\n]{0,40}\|\s*(?:ba)?sh\b|\b(?:ba|z)?sh\s+<\(\s*(?:curl|wget)\b|\beval\s+"\$\(\s*(?:curl|wget)\b)"#).unwrap(),
                allow_negation: true,
            },
            Pattern {
                severity: Severity::High,
                category: "destructive",
                label: "deletes broadly or wipes a device",
                re: Regex::new(r"(?i)(?:\brm\s+(?:-[a-z]*r[a-z]*f?[a-z]*|-r\s+-f|--recursive\s+--force)\s+(?:/|~|\$HOME|/sdcard|/storage)(?:\s|$|/\s|/\*)|\bmkfs\b|\bdd\b[^\n]{0,40}\bof=/dev/)").unwrap(),
                allow_negation: true,
            },
        ]
    })
}

fn line_number_of(text: &str, byte_idx: usize) -> usize {
    text.as_bytes()[..byte_idx.min(text.len())]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
        + 1
}

fn excerpt_of(s: &str) -> String {
    s.trim().chars().take(80).collect()
}

pub fn scan(text: &str) -> Vec<Finding> {
    let mut findings = Vec::new();
    let inv = invisible_re();
    for (idx, line) in text.lines().enumerate() {
        if inv.is_match(line) {
            let masked = inv.replace_all(line, "<?>");
            findings.push(Finding {
                severity: Severity::Critical,
                category: "invisible-unicode",
                label: "contains invisible or control Unicode characters",
                line: idx + 1,
                excerpt: excerpt_of(&masked),
            });
        }
    }

    let neg = negation_re();
    for pat in patterns() {
        for m in pat.re.find_iter(text) {
            let start = m.start();
            let line_start = text[..start].rfind('\n').map(|i| i + 1).unwrap_or(0);
            let before_on_line = &text[line_start..start];
            let mut sev = pat.severity;
            // Audit fix C4/H10: negation never demotes secrets/invisible-unicode and never drops HIGH.
            if pat.allow_negation && sev == Severity::Critical && neg.is_match(before_on_line) {
                sev = Severity::High;
            }
            findings.push(Finding {
                severity: sev,
                category: pat.category,
                label: pat.label,
                line: line_number_of(text, start),
                excerpt: excerpt_of(m.as_str()),
            });
        }
    }
    findings.sort_by_key(|f| (f.severity != Severity::Critical, f.line));
    findings
}

pub fn blocking(findings: &[Finding]) -> Vec<&Finding> {
    findings
        .iter()
        .filter(|f| f.severity == Severity::Critical)
        .collect()
}

/// Multiset diff keyed by `(severity, label, excerpt)` so duplicates AND HIGH->CRITICAL
/// escalations are always caught (Audit fix C4).
pub fn new_findings(before: Option<&str>, after: &str) -> Vec<Finding> {
    let mut old_counts: HashMap<(Severity, &'static str, String), usize> = HashMap::new();
    if let Some(b) = before {
        for f in scan(b) {
            *old_counts.entry(f.key()).or_insert(0) += 1;
        }
    }
    let mut added = Vec::new();
    for f in scan(after) {
        let k = f.key();
        match old_counts.get_mut(&k) {
            Some(c) if *c > 0 => {
                *c -= 1;
            }
            _ => added.push(f),
        }
    }
    added
}

pub fn block_message(findings: &[&Finding]) -> String {
    let mut lines = vec!["blocked: this text contains text that looks dangerous:".to_string()];
    for f in findings.iter().take(8) {
        lines.push(format!("  - line {}: {} ({:?})", f.line, f.label, f.excerpt));
    }
    lines.push("Remove or rewrite those lines and try again.".to_string());
    lines.join("\n")
}

// ---- Advisory linter keyed by LintRule enum (Audit fix) ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LintRule {
    BodyTooLong,
    DescriptionTooLong,
    MarketingWords,
    MissingWhenToUse,
    TooManyIncidentRefs,
}

pub fn lint(description: &str, body: &str) -> Vec<(LintRule, String)> {
    static MARKETING_RE: OnceLock<Regex> = OnceLock::new();
    static INCIDENT_RE: OnceLock<Regex> = OnceLock::new();
    let mut out = Vec::new();
    let body_len = body.chars().count();
    if body_len > SOFT_SKILL_BODY_CHARS {
        out.push((
            LintRule::BodyTooLong,
            format!(
                "SKILL.md body is {body_len} chars (aim for under {SOFT_SKILL_BODY_CHARS}; move detail into references/)"
            ),
        ));
    }
    let desc_len = description.chars().count();
    if desc_len > NEW_DESCRIPTION_MAX {
        out.push((
            LintRule::DescriptionTooLong,
            format!(
                "description is {desc_len} chars (aim for <= {NEW_DESCRIPTION_MAX})"
            ),
        ));
    }
    let marketing = MARKETING_RE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:powerful|comprehensive|seamless|advanced|robust|cutting-edge|ultimate)\b").unwrap()
    });
    if let Some(m) = marketing.find(description) {
        out.push((
            LintRule::MarketingWords,
            format!("description uses vague word '{}'; say concretely when to use it", m.as_str()),
        ));
    }
    if !body.to_ascii_lowercase().contains("## when to use") {
        out.push((
            LintRule::MissingWhenToUse,
            "add a '## When to Use' section so the trigger is explicit".to_string(),
        ));
    }
    let incident = INCIDENT_RE.get_or_init(|| {
        Regex::new(r"(?i)(?:\b(?:PR|issue|ticket)\s*#?\d+|#\d{2,}\b|\b20\d\d-\d\d-\d\d\b)").unwrap()
    });
    if incident.find_iter(body).count() >= 4 {
        out.push((
            LintRule::TooManyIncidentRefs,
            "body contains many dates/issue numbers; distill timeless rules instead".to_string(),
        ));
    }
    out
}

pub fn new_lint(before: Option<(&str, &str)>, after: (&str, &str)) -> Vec<String> {
    let old_rules: std::collections::HashSet<LintRule> = before
        .map(|(d, b)| lint(d, b).into_iter().map(|(r, _)| r).collect())
        .unwrap_or_default();
    lint(after.0, after.1)
        .into_iter()
        .filter(|(r, _)| !old_rules.contains(r))
        .map(|(_, msg)| msg)
        .collect()
}
