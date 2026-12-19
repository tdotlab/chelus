use crate::store::Store;

pub const MAX_PURPOSE_CHARS: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Once,
    Session,
    Always,
    Deny,
}

impl Choice {
    pub fn as_str(self) -> &'static str {
        match self {
            Choice::Once => "once",
            Choice::Session => "session",
            Choice::Always => "always",
            Choice::Deny => "deny",
        }
    }

    pub fn from_answer(answer: &str) -> Choice {
        match answer.trim().to_ascii_lowercase().as_str() {
            "once" | "o" | "y" | "yes" => Choice::Once,
            "session" | "s" => Choice::Session,
            "always" | "a" => Choice::Always,
            _ => Choice::Deny,
        }
    }
}

pub const CHOICES_ONCE_DENY: &[Choice] = &[Choice::Once, Choice::Deny];
pub const CHOICES_FULL: &[Choice] = &[Choice::Once, Choice::Session, Choice::Always, Choice::Deny];

#[derive(Debug, Clone)]
pub struct ApprovalRequest {
    pub summary: String,
    pub title: String,
    pub purpose: String,
    pub detail: String,
    pub choices: Vec<Choice>,
    pub skill: Option<String>,
}

/// Sanitize and cap model-supplied `purpose` so it cannot spoof multi-line facts or push
/// real diffs/commands off the phone screen (Audit fix H7).
pub fn sanitize_purpose(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c == '\n' || c == '\r' || c == '\t' {
                ' '
            } else if c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = collapsed.chars();
    let truncated: String = chars.by_ref().take(MAX_PURPOSE_CHARS).collect();
    if chars.next().is_some() {
        format!("{truncated}...")
    } else {
        truncated
    }
}

impl ApprovalRequest {
    pub fn new(
        summary: impl Into<String>,
        title: impl Into<String>,
        purpose: impl Into<String>,
        detail: impl Into<String>,
        choices: &[Choice],
        skill: Option<String>,
    ) -> Self {
        let summary = summary.into();
        let title = title.into();
        let title = if title.is_empty() {
            summary.clone()
        } else {
            title
        };
        let purpose = sanitize_purpose(&purpose.into());
        Self {
            summary,
            title,
            purpose,
            detail: detail.into(),
            choices: choices.to_vec(),
            skill,
        }
    }

    pub fn simple(summary: impl Into<String>) -> Self {
        let s = summary.into();
        Self {
            title: s.clone(),
            summary: s,
            purpose: String::new(),
            detail: String::new(),
            choices: CHOICES_ONCE_DENY.to_vec(),
            skill: None,
        }
    }

    pub fn label(&self, choice: Choice) -> &'static str {
        match choice {
            Choice::Once => "Allow once",
            Choice::Session => {
                if self.skill.is_some() {
                    "Allow for this conversation"
                } else {
                    "Allow risky tools this conversation"
                }
            }
            Choice::Always => {
                if self.skill.is_some() {
                    "Always for this skill"
                } else {
                    "Always this action"
                }
            }
            Choice::Deny => "Deny",
        }
    }

    /// Render approval card with facts/detail BEFORE capped `purpose`, matching the security
    /// invariant documented in approval.py so untrusted model text cannot hide real effects.
    pub fn card(&self) -> String {
        let mut lines = vec![self.title.clone()];
        if !self.detail.is_empty() {
            lines.push(self.detail.clone());
        }
        if !self.purpose.is_empty() {
            lines.push(format!("Why (Chelus's words): {}", self.purpose));
        } else {
            lines.push("Why: (no reason given)".to_string());
        }
        lines.join("\n")
    }

    /// Clamp a returned choice to what this request actually allows (Audit fix).
    pub fn validate_choice(&self, choice: Choice) -> Choice {
        if self.choices.contains(&choice) {
            choice
        } else {
            Choice::Deny
        }
    }
}

pub fn manage(store: &Store, text: &str) -> String {
    let parts: Vec<&str> = text.split_whitespace().collect();
    if parts.is_empty() {
        let rows = store.tool_grants();
        if rows.is_empty() {
            return "No ordinary tool approvals saved.".to_string();
        }
        let mut lines = Vec::with_capacity(rows.len());
        for g in rows {
            if g.action_key == "*" {
                lines.push(format!(
                    "#{}: conversation #{} (ordinary risky tools)",
                    g.id, g.session_id
                ));
            } else {
                let short: String = g.action_key.chars().take(12).collect();
                lines.push(format!("#{}: always this action: {} [{}]", g.id, g.tool, short));
            }
        }
        return lines.join("\n");
    }
    if parts.len() == 1 && parts[0].eq_ignore_ascii_case("clear") {
        let n = store.revoke_tool(None);
        return format!("Cleared {n} ordinary tool approval(s).");
    }
    if parts.len() == 2 && parts[0].eq_ignore_ascii_case("revoke") {
        let raw = parts[1];
        if !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(id) = raw.parse::<i64>() {
                if id > 0 {
                    return if store.revoke_tool(Some(id)) > 0 {
                        format!("Revoked approval #{id}.")
                    } else {
                        "No such ordinary tool approval.".to_string()
                    };
                }
            }
        }
    }
    "Usage: /approvals [revoke ID|clear] (CLI: chelus approvals [revoke ID|clear])".to_string()
}
