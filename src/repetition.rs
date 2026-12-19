use std::collections::HashMap;

pub const MIN_CHARS: usize = 400;
pub const WINDOW: usize = 60;
pub const MIN_REPEATS: usize = 5;
pub const DOMINANCE: f64 = 0.5;
const ANCHORS: usize = 32;
const MATCHES_PER_ANCHOR: usize = 8;

/// Zero-copy repetition detector matching Hermes/Chelus rules:
/// detects single-line echo, 60-char window dominance, and periodic runs.
/// Operates on UTF-8 char boundaries without cloning substrings.
pub fn is_repetition_dominated(text: &str) -> bool {
    let char_offsets: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    let n = char_offsets.len();
    if n < MIN_CHARS {
        return false;
    }
    one_line_dominates(text, n)
        || window_dominates(text, &char_offsets, n)
        || periodic_run_dominates(text, &char_offsets, n)
}

fn one_line_dominates(text: &str, n: usize) -> bool {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    let threshold = (n as f64) * DOMINANCE;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let c = counts.entry(line).or_insert(0);
        *c += 1;
        if *c >= MIN_REPEATS {
            let line_chars = line.chars().count();
            if (*c * line_chars) as f64 >= threshold {
                return true;
            }
        }
    }
    false
}

fn window_dominates(text: &str, offsets: &[usize], n: usize) -> bool {
    let needed = MIN_REPEATS.max((((n as f64) * DOMINANCE) / (WINDOW as f64)).ceil() as usize);
    let mut seen: HashMap<&str, usize> = HashMap::new();
    let text_len = text.len();
    for i in 0..=(n - WINDOW) {
        let b0 = offsets[i];
        let b1 = if i + WINDOW < n {
            offsets[i + WINDOW]
        } else {
            text_len
        };
        let key = &text[b0..b1];
        let c = seen.entry(key).or_insert(0);
        *c += 1;
        if *c >= needed {
            return true;
        }
    }
    false
}

fn char_slice<'a>(text: &'a str, offsets: &[usize], start: usize, len: usize) -> &'a str {
    let b0 = offsets[start];
    let b1 = if start + len < offsets.len() {
        offsets[start + len]
    } else {
        text.len()
    };
    &text[b0..b1]
}

fn periodic_run_dominates(text: &str, offsets: &[usize], n: usize) -> bool {
    if n <= WINDOW {
        return false;
    }
    let last = n - WINDOW;
    let step = (last.div_ceil(ANCHORS - 1)).max(1);
    let mut starts: Vec<usize> = (0..=last).step_by(step).collect();
    if starts.last().copied() != Some(last) {
        starts.push(last);
    }
    let chars: Vec<char> = text.chars().collect();
    let mut rejected: Vec<(usize, usize, usize)> = Vec::new();
    let threshold = (n as f64) * DOMINANCE;

    for start in starts {
        let anchor = char_slice(text, offsets, start, WINDOW);
        let mut frm_byte = if start + 1 < n {
            offsets[start + 1]
        } else {
            text.len()
        };
        for _ in 0..MATCHES_PER_ANCHOR {
            if frm_byte >= text.len() {
                break;
            }
            let Some(rel) = text[frm_byte..].find(anchor) else {
                break;
            };
            let hit_byte = frm_byte + rel;
            let Ok(hit_char) = offsets.binary_search(&hit_byte) else {
                break;
            };
            let period = hit_char - start;
            frm_byte = if hit_char + 1 < n {
                offsets[hit_char + 1]
            } else {
                text.len()
            };
            if rejected
                .iter()
                .any(|&(lo, hi, p)| lo <= start && start < hi && period % p == 0)
            {
                continue;
            }
            let mut left = start;
            while left > 0 && chars[left - 1] == chars[left - 1 + period] {
                left -= 1;
            }
            let mut right = start + WINDOW;
            while right + period < n && chars[right] == chars[right + period] {
                right += 1;
            }
            let length = right + period - left;
            if length >= MIN_REPEATS * period && (length as f64) >= threshold {
                return true;
            }
            rejected.push((left, right + period, period));
        }
    }
    false
}
