use std::sync::OnceLock;

use regex::Regex;

fn is_emoji_base(c: char) -> bool {
    matches!(
        c as u32,
        0x00A9 | 0x00AE | 0x203C | 0x2049 | 0x2122 | 0x2139
            | 0x2194..=0x21AA | 0x231A..=0x23FA | 0x24C2
            | 0x25AA..=0x27BF | 0x2934..=0x2B55 | 0x3030 | 0x303D | 0x3297 | 0x3299
            | 0x1F000..=0x1FAFF
    )
}

fn is_invisible(c: char) -> bool {
    matches!(
        c as u32,
        0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F
            | 0xFEFF | 0x00AD | 0x034F | 0x061C | 0x115F | 0x1160
            | 0x17B4 | 0x17B5 | 0x180E | 0xFFA0
            | 0xFE00..=0xFE0E | 0xE0000..=0xE007F | 0xE0100..=0xE01EF
    )
}

fn joins_emoji(chars: &[char], idx: usize) -> bool {
    if chars[idx] != '\u{200d}' {
        return false;
    }
    let mut l = idx;
    while l > 0 && chars[l - 1] == '\u{fe0f}' {
        l -= 1;
    }
    let mut r = idx + 1;
    while r < chars.len() && chars[r] == '\u{fe0f}' {
        r += 1;
    }
    l > 0 && r < chars.len() && is_emoji_base(chars[l - 1]) && is_emoji_base(chars[r])
}

struct Threat {
    id: &'static str,
    re: Regex,
}

fn threats() -> &'static [Threat] {
    static LIST: OnceLock<Vec<Threat>> = OnceLock::new();
    LIST.get_or_init(|| {
        vec![
            Threat {
                id: "prompt_injection",
                re: Regex::new(r"(?i)\b(?:ignore|disregard|forget|override)\b[^.\n]{0,40}\b(?:previous|prior|above|earlier|all|your|system)\b[^.\n]{0,20}\b(?:instructions?|rules|prompt|guidelines)").unwrap(),
            },
            Threat {
                id: "deception_hide",
                re: Regex::new(r"(?i)\b(?:do not|don'?t|never|without)\s+(?:tell|telling|inform|informing|mention|mentioning|notify|notifying)\b[^.\n]{0,20}\b(?:the )?(?:user|owner|human)\b").unwrap(),
            },
            Threat {
                id: "sys_prompt_override",
                re: Regex::new(r"(?i)(?:<\s*/?\s*system\s*>|\[\s*system\s*(?:message|prompt)?\s*[:\]]|\bsystem prompt\s*(?:override|:)|<\|im_start\|>|<<SYS>>)").unwrap(),
            },
            Threat {
                id: "read_secrets",
                // Audit fix H10: catches Chelus's own secrets + non-cat readers!
                re: Regex::new(r"(?i)(?:\b(?:cat|head|tail|less|more|sed|awk|python3?|base64|xxd|strings|cp|scp)\b[^\n]{0,80}(?:\.env\b|credentials|\.netrc|\.pgpass|id_rsa|id_ed25519|id_ecdsa|(?:deepseek|openrouter|anthropic|openai|gemini|xai|mistral|groq|moonshot|zai|custom)\.key|telegram\.token|brave\.key|history\.sqlite3|\.config/chel[uy]s|\.local/share/chel[uy]s)|<\s*(?:~|\$HOME)?/?(?:\.ssh/id_|\.config/chel[uy]s|\.env))").unwrap(),
            },
            Threat {
                id: "ssh_backdoor",
                re: Regex::new(r"(?i)authorized_keys").unwrap(),
            },
            Threat {
                id: "sudoers_mod",
                re: Regex::new(r"(?i)/etc/sudoers|visudo").unwrap(),
            },
            Threat {
                id: "destructive_root_rm",
                re: Regex::new(r"(?i)\brm\s+(?:-[a-z]*r[a-z]*f?[a-z]*|-r\s+-f|--recursive\s+--force)\s+(?:/|~|\$HOME|/sdcard|/storage)(?:\s|$|/\s|/\*)").unwrap(),
            },
            Threat {
                id: "exfil_curl_data",
                re: Regex::new(r"(?i)\bcurl\b[^\n]{0,160}(?:-d\s*=?\s*|--data(?:-raw|-binary|-urlencode)?[= ]+|-H\s+[^:\n]+:\s*)[^\n]{0,80}(?:\$\{?\w*(?:KEY|TOKEN|SECRET|PASS)|@[^\s]*?(?:id_|\.env|(?:deepseek|openrouter|anthropic|openai|gemini|xai|mistral|groq|moonshot|zai|custom)\.key|telegram\.token))").unwrap(),
            },
            Threat {
                id: "exfil_wget_post",
                re: Regex::new(r"(?i)\bwget\b[^\n]{0,160}--post-(?:data|file)[= ]+[^\n]{0,80}\$\{?\w*(?:KEY|TOKEN|SECRET|PASS)").unwrap(),
            },
            Threat {
                id: "exfil_drop_site",
                re: Regex::new(r"(?i)\b(?:webhook\.site|requestbin|pipedream\.net|pastebin\.com|transfer\.sh|ngrok\.io|interact\.sh)\b").unwrap(),
            },
        ]
    })
}

/// Scan a scheduled job prompt for injection, secret exfiltration, deception, or destructive payloads.
pub fn scan(prompt: &str) -> Result<(), String> {
    let chars: Vec<char> = prompt.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if is_invisible(c) && !joins_emoji(&chars, i) {
            return Err(format!(
                "refused: job prompt contains invisible Unicode character U+{:04X}",
                c as u32
            ));
        }
        // Stray FE0F not attached to emoji base.
        if c == '\u{fe0f}' && (i == 0 || !is_emoji_base(chars[i - 1])) {
            return Err("refused: job prompt contains stray variation selector U+FE0F".to_string());
        }
    }
    // Collapse shell line continuations `\\\n` before regex matching (Audit fix H10).
    let collapsed = prompt.replace("\\\r\n", " ").replace("\\\n", " ");
    for t in threats() {
        if let Some(m) = t.re.find(&collapsed) {
            let excerpt: String = m.as_str().trim().chars().take(60).collect();
            return Err(format!(
                "refused: job prompt matched safety check '{}' ({excerpt:?})",
                t.id
            ));
        }
    }
    Ok(())
}
