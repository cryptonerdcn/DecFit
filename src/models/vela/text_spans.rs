//! Author word units and span decoding, with explicit byte/code-point conversion.
use crate::tasks::ExtractedSpan;
use anyhow::{Result, bail};
use regex::Regex;
use std::sync::OnceLock;

fn cjk(c: char) -> bool {
    // Preserve the pinned author's literal range, including its 0x8c48 lower bound.
    matches!(c as u32,0x2e80..=0x2fff|0x3000..=0x303f|0x3040..=0x30ff|0x3100..=0x31ff|0x3400..=0x4dbf|0x4e00..=0x9fff|0xa000..=0xa4cf|0xac00..=0xd7af|0x8c48..=0xfaff|0xfe30..=0xfe4f|0xff00..=0xffef)
}
fn space(c: char) -> bool {
    c.is_whitespace() || matches!(c as u32, 0x1c..=0x1f)
}
fn word(c: char) -> bool {
    static WORD: OnceLock<Regex> = OnceLock::new();
    let mut buf = [0; 4];
    WORD.get_or_init(|| Regex::new(r"^[\p{L}\p{N}_]$").unwrap())
        .is_match(c.encode_utf8(&mut buf))
}
fn url_start(chars: &[char], i: usize) -> Option<usize> {
    for prefix in ["https://", "http://", "www."] {
        let n = prefix.len();
        if chars
            .get(i..i + n)
            .is_some_and(|s| s.iter().collect::<String>().eq_ignore_ascii_case(prefix))
        {
            return Some(i + n);
        }
    }
    None
}
fn url_end(chars: &[char], i: usize, units: bool) -> Option<usize> {
    let prefix = url_start(chars, i)?;
    let mut end = prefix;
    while end < chars.len()
        && !space(chars[end])
        && !cjk(chars[end])
        && (!units || !"]) }>「」『』\"'“”".replace(' ', "").contains(chars[end]))
    {
        end += 1;
    }
    let trail = if units {
        ".,;:!?"
    } else {
        ".,;:!?)]}>\"'”’»"
    };
    while end > prefix && trail.contains(chars[end - 1]) {
        end -= 1;
    }
    (end > prefix).then_some(end)
}

struct EmailIndex {
    ends: Vec<usize>,
    letters: Vec<bool>,
}
fn email_index(chars: &[char]) -> EmailIndex {
    static LETTER: OnceLock<Regex> = OnceLock::new();
    let letter = LETTER.get_or_init(|| Regex::new(r"(?i)^[a-z]$").unwrap());
    let mut index = EmailIndex {
        ends: vec![0; chars.len()],
        letters: chars
            .iter()
            .map(|c| {
                let mut buf = [0; 4];
                c.is_ascii_alphabetic()
                    || (!c.is_ascii() && letter.is_match(c.encode_utf8(&mut buf)))
            })
            .collect(),
    };
    let mut local_start = 0;
    for (at, c) in chars.iter().enumerate() {
        if *c == '@' {
            if at > local_start {
                let domain_start = at + 1;
                let mut cursor = domain_start;
                let mut matched = None;
                while cursor < chars.len()
                    && (index.letters[cursor]
                        || chars[cursor].is_ascii_digit()
                        || matches!(chars[cursor], '.' | '-'))
                {
                    if chars[cursor] == '.' && cursor > domain_start {
                        let mut end = cursor + 1;
                        while end < chars.len() && index.letters[end] {
                            end += 1;
                        }
                        if end - cursor > 2 {
                            // The original greedy domain alternative selects
                            // the last dot followed by at least two letters.
                            matched = Some(end);
                        }
                    }
                    cursor += 1;
                }
                if let Some(end) = matched {
                    for slot in &mut index.ends[local_start..at] {
                        *slot = end;
                    }
                }
            }
            local_start = at + 1;
        } else if !(index.letters[at]
            || c.is_ascii_digit()
            || matches!(*c, '.' | '_' | '%' | '+' | '-'))
        {
            local_start = at + 1;
        }
    }
    index
}
/// Exact ordered alternatives of schema_lib_r4._WORD; offsets are code points.
pub fn words(text: &str) -> Vec<(usize, usize)> {
    let chars = text.chars().collect::<Vec<_>>();
    // Index every possible email start in bounded forward passes. Searching
    // each remaining suffix repeats the same work for punctuation-only input.
    // Local parts and domains are separated by '@', so their scans do not
    // overlap one another; each letter run after a dot is visited once more.
    let email = email_index(&chars);
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let start = i;
        if let Some(end) = url_end(&chars, i, false) {
            i = end;
        } else if email.ends[i] != 0 {
            i = email.ends[i];
        } else if chars[i] == '@'
            && i + 1 < chars.len()
            && (email.letters[i + 1] || chars[i + 1].is_ascii_digit() || chars[i + 1] == '_')
        {
            i += 2;
            while i < chars.len()
                && (email.letters[i] || chars[i].is_ascii_digit() || chars[i] == '_')
            {
                i += 1;
            }
        } else if cjk(chars[i]) {
            i += 1;
        } else if word(chars[i]) {
            i += 1;
            while i < chars.len() && word(chars[i]) && !cjk(chars[i]) {
                i += 1;
            }
            while i + 1 < chars.len()
                && matches!(chars[i], '-' | '_')
                && word(chars[i + 1])
                && !cjk(chars[i + 1])
            {
                i += 1;
                while i < chars.len() && word(chars[i]) && !cjk(chars[i]) {
                    i += 1;
                }
            }
        } else if !space(chars[i]) {
            i += 1;
        } else {
            i += 1;
            continue;
        }
        out.push((start, i));
    }
    out
}
fn units(chars: &[char]) -> Vec<isize> {
    let mut result = vec![-1; chars.len() + 1];
    let mut i = 0;
    let mut unit = 0;
    while i < chars.len() {
        let start = i;
        if let Some(end) = url_end(chars, i, true) {
            i = end;
        } else if !cjk(chars[i])
            && ((word(chars[i]) && chars[i] != '_') || "@._-+".contains(chars[i]))
        {
            i += 1;
            while i < chars.len()
                && !cjk(chars[i])
                && ((word(chars[i]) && chars[i] != '_') || "@._-+".contains(chars[i]))
            {
                i += 1;
            }
        } else if !space(chars[i]) {
            i += 1;
        } else {
            i += 1;
            continue;
        }
        for v in &mut result[start..i] {
            *v = unit;
        }
        unit += 1;
    }
    result
}
pub fn token_offsets(text: &str, offsets: &[(usize, usize)]) -> Result<Vec<(usize, usize)>> {
    let mut map = vec![None; text.len() + 1];
    for (i, (byte, _)) in text.char_indices().enumerate() {
        map[byte] = Some(i);
    }
    map[text.len()] = Some(text.chars().count());
    offsets
        .iter()
        .map(
            |(a, b)| match (map.get(*a).and_then(|v| *v), map.get(*b).and_then(|v| *v)) {
                (Some(a), Some(b)) if a <= b => Ok((a, b)),
                _ => bail!("tokenizer offset does not map to an original UTF-8 character boundary"),
            },
        )
        .collect()
}
pub fn first_tokens(text: &str, offsets: &[(usize, usize)]) -> Vec<((usize, usize), usize)> {
    let mut max_end = 0;
    let ends = offsets
        .iter()
        .map(|(a, b)| {
            let e = if b > a { *b } else { 0 };
            max_end = max_end.max(e);
            max_end
        })
        .collect::<Vec<_>>();
    let mut out = Vec::new();
    for (a, b) in words(text) {
        let mut i = ends.partition_point(|end| *end <= a);
        while i < offsets.len() && offsets[i].1 <= offsets[i].0 {
            i += 1;
        }
        if i < offsets.len() && offsets[i].0 < b {
            out.push(((a, b), i));
        }
    }
    out
}
fn trim(chars: &[char], mut start: usize, mut end: usize) -> (usize, usize) {
    let edge = "[](){}<>「」『』【】《》〈〉\"'“”‘’«»‹›";
    while start < end && (space(chars[start]) || edge.contains(chars[start])) {
        start += 1;
    }
    while end > start && (space(chars[end - 1]) || edge.contains(chars[end - 1])) {
        end -= 1;
    }
    if url_start(chars, start).is_some() {
        if let Some(i) = (start..end).find(|i| cjk(chars[*i])) {
            end = i;
        }
        while end > start && ".,;:!?)".contains(chars[end - 1]) {
            end -= 1;
        }
    }
    while start < end && (space(chars[start]) || edge.contains(chars[start])) {
        start += 1;
    }
    while end > start && (space(chars[end - 1]) || edge.contains(chars[end - 1])) {
        end -= 1;
    }
    (start, end)
}
pub fn decode(
    probabilities: &[Vec<f32>],
    offsets: &[(usize, usize)],
    names: &[String],
    text: &str,
    threshold: f64,
) -> Result<Vec<ExtractedSpan>> {
    if probabilities.len() != offsets.len()
        || probabilities.iter().any(|p| {
            p.len() != names.len() || p.iter().any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
        })
    {
        bail!("invalid Vela span probability dimensions or values")
    }
    let chars = text.chars().collect::<Vec<_>>();
    if offsets.iter().any(|(a, b)| a > b || *b > chars.len()) {
        bail!("span word offset exceeds the original text")
    }
    if names.is_empty() {
        bail!("span names are empty")
    }
    let mut lab = Vec::new();
    let mut pk = Vec::new();
    let mut token_units = Vec::new();
    let u = units(&chars);
    for (p, (a, b)) in probabilities.iter().zip(offsets) {
        let mut k = 0;
        for i in 1..p.len() {
            if p[i] > p[k] {
                k = i;
            }
        }
        pk.push(p[k]);
        lab.push(if b > a && (p[k] as f64) > threshold {
            k as isize
        } else {
            -1
        });
        let mut f = *a;
        while f < *b && space(chars[f]) {
            f += 1;
        }
        token_units.push(if f < *b { u[f] } else { -1 });
    }
    let mut t = 0;
    while t < offsets.len() {
        if token_units[t] < 0 {
            t += 1;
            continue;
        }
        let mut end = t;
        while end + 1 < offsets.len()
            && (token_units[end + 1] == token_units[t] || offsets[end + 1].1 <= offsets[end + 1].0)
        {
            end += 1;
        }
        let active = (t..=end)
            .filter(|i| offsets[*i].1 > offsets[*i].0 && lab[*i] >= 0)
            .collect::<Vec<_>>();
        if !active.is_empty() {
            let mut scores = indexmap::IndexMap::<isize, f64>::new();
            for i in &active {
                *scores.entry(lab[*i]).or_default() += pk[*i] as f64;
            }
            let mut winner = lab[active[0]];
            let mut best = f64::NEG_INFINITY;
            for (label, score) in scores {
                if score > best {
                    winner = label;
                    best = score;
                }
            }
            for i in &active {
                lab[*i] = winner;
            }
            let (first, last) = (active[0], *active.last().unwrap());
            for i in first + 1..last {
                if offsets[i].1 > offsets[i].0 && lab[i] < 0 {
                    lab[i] = winner;
                }
            }
        }
        t = end + 1;
    }
    let mut spans = Vec::<(usize, usize, usize, Vec<usize>)>::new();
    let mut current: Option<(usize, usize, usize, Vec<usize>)> = None;
    for (t, ((a, b), label)) in offsets.iter().zip(lab).enumerate() {
        if b <= a {
            continue;
        }
        if let Some((c, _, end, indices)) = &mut current {
            if label == *c as isize {
                *end = *b;
                indices.push(t);
                continue;
            }
        }
        if let Some(span) = current.take() {
            spans.push(span);
        }
        if label >= 0 {
            current = Some((label as usize, *a, *b, vec![t]));
        }
    }
    if let Some(span) = current {
        spans.push(span)
    }
    let mut result = Vec::new();
    for (label, a, b, indices) in spans {
        let (a, b) = trim(&chars, a, b);
        if b <= a {
            continue;
        }
        let probability = indices
            .iter()
            .map(|i| probabilities[*i][label])
            .sum::<f32>()
            / indices.len() as f32;
        result.push(ExtractedSpan {
            label: names[label].clone(),
            start: a,
            end: b,
            text: chars[a..b].iter().collect(),
            probability: probability as f64,
        });
    }
    Ok(result)
}
