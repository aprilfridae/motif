use serde::{Deserialize, Serialize};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BpmRange {
    pub min: f32,
    pub max: f32,
}

impl BpmRange {
    fn parse(input: &str) -> Option<Self> {
        let (lo, hi) = input
            .split_once("..")
            .or_else(|| input.split_once('-'))
            .unwrap_or((input, input));
        let min = lo.parse().ok()?;
        let max: f32 = hi.parse().ok()?;
        (min > 0. && min <= max && max.is_finite()).then_some(Self { min, max })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChipKind {
    Phrase,
    Term,
    Exclusion,
    Bpm,
    Key,
    Extension,
    Kind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryChip {
    pub kind: ChipKind,
    pub label: String,
    /// UTF-8 byte offsets into the original query.
    pub span: Range<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ParsedQuery {
    pub raw: String,
    pub exact_phrases: Vec<String>,
    pub terms: Vec<String>,
    pub negated_terms: Vec<String>,
    pub bpm: Option<BpmRange>,
    pub key: Option<String>,
    pub extensions: Vec<String>,
    pub kinds: Vec<String>,
    pub chips: Vec<QueryChip>,
    pub is_literal_id: bool,
}

impl ParsedQuery {
    pub fn without_chip(&self, index: usize) -> Self {
        let Some(chip) = self.chips.get(index) else {
            return self.clone();
        };
        let mut raw = self.raw.clone();
        if raw.get(chip.span.clone()) != Some(&chip.label) {
            return self.clone();
        }
        raw.replace_range(chip.span.clone(), "");
        parse_query(raw.trim())
    }
}

fn mode(s: &str) -> Option<&'static str> {
    match s {
        "M" => Some("maj"),
        _ => match s.to_ascii_lowercase().as_str() {
            "m" | "min" | "minor" => Some("min"),
            "maj" | "major" => Some("maj"),
            _ => None,
        },
    }
}

fn parse_key(input: &str, rest: &str) -> Option<(String, usize)> {
    let mut chars = input.chars();
    let root = chars.next()?.to_ascii_uppercase();
    if !('A'..='G').contains(&root) {
        return None;
    }
    let accidental = match chars.clone().next() {
        Some('#' | '♯') => "#",
        Some('b' | '♭') => "b",
        _ => "",
    };
    if !accidental.is_empty() {
        chars.next();
    }
    let suffix = chars.as_str();
    let (quality, extra) = if suffix.is_empty() {
        let next = rest.split_whitespace().next().unwrap_or_default();
        if let Some(m) = mode(next) {
            (m, rest.len() - rest.trim_start().len() + next.len())
        } else {
            ("maj", 0)
        }
    } else {
        (mode(suffix.strip_prefix(':').unwrap_or(suffix))?, 0)
    };
    Some((format!("{root}{accidental}:{quality}"), extra))
}

fn constraint(q: &mut ParsedQuery, word: &str, rest: &str) -> Option<(ChipKind, usize)> {
    let (field, value) = word.split_once(':')?;
    if value.is_empty() {
        return None;
    }
    let kind = match field.to_ascii_lowercase().as_str() {
        "bpm" => {
            q.bpm = Some(BpmRange::parse(value)?);
            ChipKind::Bpm
        }
        "key" => {
            let (key, extra) = parse_key(value, rest)?;
            q.key = Some(key);
            return Some((ChipKind::Key, extra));
        }
        "ext" if !value.trim_start_matches('.').is_empty() => {
            q.extensions
                .push(value.trim_start_matches('.').to_lowercase());
            ChipKind::Extension
        }
        "kind" => {
            q.kinds.push(value.to_lowercase());
            ChipKind::Kind
        }
        _ => return None,
    };
    Some((kind, 0))
}

/// Standalone drum-machine model numbers and compact BPM values are musical
/// concepts, not catalog IDs.
fn is_musical_numeric_token(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    let base = lower.strip_suffix('s').unwrap_or(&lower);
    if matches!(base, "808" | "909" | "707" | "606" | "303") {
        return true;
    }
    if let Some(prefix) = lower.strip_suffix("bpm") {
        return !prefix.is_empty() && prefix.chars().all(|c| c.is_ascii_digit());
    }
    false
}

/// Unknown or incomplete constraints remain searchable text. The last valid
/// BPM and key win, so removing a chip can restore the preceding value.
pub fn parse_query(raw: &str) -> ParsedQuery {
    let mut q = ParsedQuery {
        raw: raw.into(),
        ..Default::default()
    };
    let mut rest = raw.trim_start();
    while !rest.is_empty() {
        let start = raw.len() - rest.len();
        let negative = rest.starts_with('-') && rest[1..].starts_with(|c: char| !c.is_whitespace());
        let body = if negative { &rest[1..] } else { rest };
        let quoted = body.starts_with('"');
        let (word, tail) = if let Some(after) = body.strip_prefix('"') {
            after.split_once('"').unwrap_or((after, ""))
        } else {
            body.split_at(
                body.find(|c: char| c.is_whitespace() || c == '"')
                    .unwrap_or(body.len()),
            )
        };
        rest = tail;
        if word.is_empty() {
            rest = rest.trim_start();
            continue;
        }
        let kind = if negative {
            q.negated_terms.push(word.into());
            ChipKind::Exclusion
        } else if quoted {
            q.exact_phrases.push(word.into());
            ChipKind::Phrase
        } else if let Some((kind, extra)) = constraint(&mut q, word, rest) {
            rest = &rest[extra..];
            kind
        } else {
            q.terms.push(word.into());
            ChipKind::Term
        };
        let span = start..raw.len() - rest.len();
        q.chips.push(QueryChip {
            kind,
            label: raw[span.clone()].into(),
            span,
        });
        rest = rest.trim_start();
    }
    q.is_literal_id = !q.exact_phrases.is_empty()
        || q.terms.last().is_some_and(|s| {
            s.rsplit_once('.').is_some_and(|(stem, ext)| {
                !stem.is_empty() && !ext.is_empty() && ext.chars().all(char::is_alphanumeric)
            }) || (q.terms.len() == 1
                && !is_musical_numeric_token(s)
                && (s.contains('_') || s.chars().any(|c| c.is_ascii_digit())))
        });
    q
}
