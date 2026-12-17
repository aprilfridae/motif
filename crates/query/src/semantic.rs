//! Semantic audio query understanding and scoring.
//!
//! Parses natural producer language (150+ descriptors, phrases, BPM, and key)
//! into canonical acoustic concepts, then scores an [`AcousticProfile`] against
//! those concepts using physically measured features and calibrated tags.

use crate::audio_intel::{
    AcousticProfile, AcousticTag, SEMANTIC_DIM,
};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

const MATCH_THRESHOLD: f32 = 0.30;
const MIN_DESCRIPTOR_FLOOR: f32 = 0.25;
const EXCLUDE_SCORE: f32 = 0.42;

/// Parsed natural-language audio query.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SemanticAudioQuery {
    pub raw: String,
    /// Canonical acoustic descriptors, in query order (deduplicated).
    pub descriptors: Vec<String>,
    /// Alias of `descriptors` for callers that call concepts "concepts".
    pub concepts: Vec<String>,
    /// Canonical descriptors negated in the query (`-word`, `not word`, `no word`).
    #[serde(default)]
    pub excluded_descriptors: Vec<String>,
    /// Optional BPM target (center value for ranges).
    pub bpm: Option<f64>,
    /// Optional tolerance in BPM (wider for "around"/"about"/ranges).
    pub bpm_tolerance: Option<f64>,
    /// Optional key target, canonical e.g. `"F minor"`.
    pub key: Option<String>,
    pub key_root: Option<String>,
    pub key_mode: Option<String>,
    /// Leftover tokens that were not consumed by descriptors/BPM/key.
    pub residual_text: String,
}

impl SemanticAudioQuery {
    /// True when at least one acoustic or musical concept was understood.
    pub fn has_signal(&self) -> bool {
        !self.descriptors.is_empty() || self.bpm.is_some() || self.key.is_some()
    }

    /// True when the query carries no acoustic/musical concepts.
    pub fn is_empty(&self) -> bool {
        !self.has_signal()
    }
}

/// Result of scoring one audio profile against a semantic query.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SemanticMatch {
    pub score: f32,
    pub reasons: Vec<String>,
}

/// Full producer-language phrase table (canonical descriptors and synonyms).
/// Phrases are normalized to lowercase space-separated tokens; longer phrases
/// are matched first. Total entries: 250+.
const PHRASES: &[(&str, &[&str])] = &[
    // --- distorted / overdriven / saturated / gritty / fuzzy ---
    ("distorted", &["distorted"]),
    ("distortion", &["distorted"]),
    ("distort", &["distorted"]),
    ("dist", &["distorted"]),
    ("dirty", &["distorted"]),
    ("crunchy", &["distorted"]),
    ("crunch", &["distorted"]),
    ("crunched", &["distorted"]),
    ("gnarly", &["distorted"]),
    ("filthy", &["distorted"]),
    ("nasty", &["distorted"]),
    ("wrecked", &["distorted"]),
    ("shredded", &["distorted"]),
    ("destroyed", &["distorted"]),
    ("crushed", &["distorted"]),
    ("ripped", &["distorted"]),
    ("torn", &["distorted"]),
    ("smashed", &["distorted"]),
    ("pummeled", &["distorted"]),
    ("clipped", &["distorted", "saturated"]),
    ("clipping", &["distorted", "saturated"]),
    ("clip", &["distorted"]),
    ("overdriven", &["overdriven"]),
    ("overdrive", &["overdriven"]),
    ("overdriving", &["overdriven"]),
    ("driven", &["overdriven"]),
    ("cranked", &["overdriven"]),
    ("pushed", &["overdriven"]),
    ("redlined", &["overdriven"]),
    ("redline", &["overdriven"]),
    ("gainy", &["overdriven"]),
    ("high gain", &["overdriven"]),
    ("gain", &["overdriven"]),
    ("saturated", &["saturated"]),
    ("saturate", &["saturated"]),
    ("saturation", &["saturated"]),
    ("sat", &["saturated"]),
    ("blown out", &["saturated", "distorted"]),
    ("blownout", &["saturated", "distorted"]),
    ("blown", &["saturated"]),
    ("hot", &["saturated"]),
    ("slammed", &["saturated", "distorted"]),
    ("gritty", &["gritty"]),
    ("grit", &["gritty"]),
    ("gravelly", &["gritty"]),
    ("gravel", &["gritty"]),
    ("rugged", &["gritty"]),
    ("harsh", &["gritty"]),
    ("abrasive", &["gritty"]),
    ("coarse", &["gritty"]),
    ("jagged", &["gritty"]),
    ("raspy", &["gritty"]),
    ("rasp", &["gritty"]),
    ("sandpaper", &["gritty"]),
    ("scrappy", &["gritty"]),
    ("fuzzy", &["fuzzy"]),
    ("fuzz", &["fuzzy"]),
    ("fuzzed", &["fuzzy"]),
    ("fizzy", &["fuzzy"]),
    ("buzzy", &["fuzzy"]),
    ("buzz", &["fuzzy"]),
    ("buzzing", &["fuzzy"]),
    ("sizzling", &["fuzzy"]),
    ("sizzle", &["fuzzy"]),
    ("crackly", &["fuzzy"]),
    ("crackle", &["fuzzy"]),
    ("crackling", &["fuzzy"]),
    // --- heavy / aggressive / clean / soft ---
    ("heavy", &["heavy"]),
    ("heaviest", &["heavy"]),
    ("weighty", &["heavy"]),
    ("massive", &["heavy"]),
    ("huge", &["heavy"]),
    ("fat", &["heavy"]),
    ("phat", &["heavy"]),
    ("thick", &["heavy"]),
    ("chunky", &["heavy"]),
    ("colossal", &["heavy"]),
    ("monstrous", &["heavy"]),
    ("beefy", &["heavy"]),
    ("bulky", &["heavy"]),
    ("hefty", &["heavy"]),
    ("dense", &["heavy"]),
    ("solid", &["heavy"]),
    ("powerful", &["heavy"]),
    ("aggressive", &["aggressive"]),
    ("aggression", &["aggressive"]),
    ("aggro", &["aggressive"]),
    ("intense", &["aggressive"]),
    ("fierce", &["aggressive"]),
    ("brutal", &["aggressive"]),
    ("savage", &["aggressive"]),
    ("violent", &["aggressive"]),
    ("pounding", &["aggressive"]),
    ("raging", &["aggressive"]),
    ("fiery", &["aggressive"]),
    ("hard", &["aggressive"]),
    ("hard hitting", &["aggressive", "punchy"]),
    ("hardhitting", &["aggressive", "punchy"]),
    ("edgy", &["aggressive"]),
    ("clean", &["clean"]),
    ("cleans", &["clean"]),
    ("pristine", &["clean"]),
    ("pure", &["clean"]),
    ("clear", &["clean"]),
    ("crystal clear", &["clean", "crisp"]),
    ("crystal", &["clean"]),
    ("transparent", &["clean"]),
    ("unprocessed", &["clean"]),
    ("untouched", &["clean"]),
    ("spotless", &["clean"]),
    ("hifi", &["clean"]),
    ("hi fi", &["clean"]),
    ("high fidelity", &["clean"]),
    ("polished", &["clean"]),
    ("soft", &["soft"]),
    ("softly", &["soft"]),
    ("gentle", &["soft"]),
    ("gently", &["soft"]),
    ("mellow", &["soft"]),
    ("smooth", &["soft"]),
    ("smoothly", &["soft"]),
    ("silky", &["soft"]),
    ("tender", &["soft"]),
    ("delicate", &["soft"]),
    ("quiet", &["soft"]),
    ("subtle", &["soft"]),
    // --- bass / sub-bass / 808 / reese / kick / snare / hats ---
    ("bass", &["bass"]),
    ("bassy", &["bass"]),
    ("bassline", &["bass"]),
    ("bassist", &["bass"]),
    ("low end", &["bass"]),
    ("lowend", &["bass"]),
    ("lows", &["bass"]),
    ("low", &["bass"]),
    ("bottom end", &["bass"]),
    ("bottom", &["bass"]),
    ("low frequency", &["bass"]),
    ("low frequencies", &["bass"]),
    ("sub bass", &["sub-bass", "bass"]),
    ("subbass", &["sub-bass", "bass"]),
    ("sub", &["sub-bass", "bass"]),
    ("subs", &["sub-bass", "bass"]),
    ("subby", &["sub-bass"]),
    ("deep bass", &["deep", "bass"]),
    ("deep sub", &["deep", "sub-bass"]),
    ("sub frequency", &["sub-bass"]),
    ("sub frequencies", &["sub-bass"]),
    ("super low", &["sub-bass"]),
    ("ultra low", &["sub-bass"]),
    ("808", &["808"]),
    ("808s", &["808"]),
    ("808 bass", &["808", "bass"]),
    ("808 sub", &["808", "sub-bass"]),
    ("reese", &["reese"]),
    ("reese bass", &["reese", "bass"]),
    ("reesy", &["reese"]),
    ("kick", &["kick"]),
    ("kicks", &["kick"]),
    ("kick drum", &["kick"]),
    ("kickdrum", &["kick"]),
    ("kik", &["kick"]),
    ("kiks", &["kick"]),
    ("bass drum", &["kick"]),
    ("bassdrum", &["kick"]),
    ("thump", &["kick"]),
    ("thumper", &["kick"]),
    ("909 kick", &["kick"]),
    ("808 kick", &["kick", "808"]),
    ("snare", &["snare"]),
    ("snares", &["snare"]),
    ("snr", &["snare"]),
    ("snare drum", &["snare"]),
    ("snaredrum", &["snare"]),
    ("hi hat", &["hi-hat"]),
    ("hihat", &["hi-hat"]),
    ("hihats", &["hi-hat"]),
    ("hi hats", &["hi-hat"]),
    ("hat", &["hi-hat"]),
    ("hats", &["hi-hat"]),
    ("hh", &["hi-hat"]),
    ("closed hat", &["hi-hat"]),
    ("closed hats", &["hi-hat"]),
    ("open hat", &["hi-hat"]),
    ("open hats", &["hi-hat"]),
    ("high hat", &["hi-hat"]),
    ("cymbal", &["cymbal"]),
    ("cymbals", &["cymbal"]),
    ("cym", &["cymbal"]),
    ("cyms", &["cymbal"]),
    ("crash", &["cymbal"]),
    ("crash cymbal", &["cymbal"]),
    ("ride", &["cymbal"]),
    ("ride cymbal", &["cymbal"]),
    ("splash", &["cymbal"]),
    ("china cymbal", &["cymbal"]),
    // --- percussion / drums / pads / synths ---
    ("percussion", &["percussion"]),
    ("perc", &["percussion"]),
    ("percussive", &["percussion"]),
    ("drums", &["percussion"]),
    ("drum", &["percussion"]),
    ("drumkit", &["percussion"]),
    ("drum kit", &["percussion"]),
    ("drum loop", &["percussion", "loop"]),
    ("beat loop", &["percussion", "loop"]),
    ("beat", &["percussion"]),
    ("beats", &["percussion"]),
    ("groove", &["percussion", "loop"]),
    ("clap", &["percussion"]),
    ("claps", &["percussion"]),
    ("handclap", &["percussion"]),
    ("handclaps", &["percussion"]),
    ("shaker", &["percussion"]),
    ("shakers", &["percussion"]),
    ("tambourine", &["percussion"]),
    ("tom", &["percussion"]),
    ("toms", &["percussion"]),
    ("conga", &["percussion"]),
    ("congas", &["percussion"]),
    ("bongo", &["percussion"]),
    ("bongos", &["percussion"]),
    ("rim", &["percussion"]),
    ("rimshot", &["percussion"]),
    ("pad", &["pad"]),
    ("pads", &["pad"]),
    ("padscape", &["pad"]),
    ("string pad", &["pad"]),
    ("pad synth", &["pad", "synth"]),
    ("synth", &["synth"]),
    ("synths", &["synth"]),
    ("synthesizer", &["synth"]),
    ("synthesiser", &["synth"]),
    ("synthetic", &["synth"]),
    ("supersaw", &["synth"]),
    ("saw wave", &["synth"]),
    ("square wave", &["synth"]),
    ("analog", &["synth"]),
    ("analogue", &["synth"]),
    ("polysynth", &["synth"]),
    ("poly synth", &["synth"]),
    ("soft synth", &["synth"]),
    ("lead", &["lead"]),
    ("leads", &["lead"]),
    ("lead synth", &["lead", "synth"]),
    ("melody", &["lead"]),
    ("melodic", &["lead"]),
    ("topline", &["lead"]),
    ("solo", &["lead"]),
    ("arp", &["lead"]),
    ("arpeggio", &["lead"]),
    ("arpeggiated", &["lead"]),
    ("pluck", &["lead"]),
    ("plucks", &["lead"]),
    ("plucky", &["lead"]),
    ("sequence", &["lead"]),
    ("riff", &["lead"]),
    ("hook", &["lead"]),
    ("keys", &["keys"]),
    ("keyboard", &["keys"]),
    ("keyboards", &["keys"]),
    ("piano", &["keys"]),
    ("pianos", &["keys"]),
    ("pianistic", &["keys"]),
    ("electric piano", &["keys"]),
    ("rhodes", &["keys"]),
    ("wurli", &["keys"]),
    ("organ", &["keys"]),
    ("organs", &["keys"]),
    ("clav", &["keys"]),
    ("clavi", &["keys"]),
    ("clavinet", &["keys"]),
    ("harpsichord", &["keys"]),
    ("acoustic piano", &["keys"]),
    ("grand piano", &["keys"]),
    ("upright piano", &["keys"]),
    ("vocal", &["vocal"]),
    ("vocals", &["vocal"]),
    ("vocalist", &["vocal"]),
    ("voice", &["vocal"]),
    ("voices", &["vocal"]),
    ("acapella", &["vocal"]),
    ("acappella", &["vocal"]),
    ("a cappella", &["vocal"]),
    ("singing", &["vocal"]),
    ("sung", &["vocal"]),
    ("singer", &["vocal"]),
    ("choir", &["vocal"]),
    ("chant", &["vocal"]),
    ("chants", &["vocal"]),
    ("spoken", &["vocal"]),
    ("speech", &["vocal"]),
    ("rap", &["vocal"]),
    ("rapping", &["vocal"]),
    ("vox", &["vocal"]),
    ("vocal chop", &["vocal"]),
    ("vocal chops", &["vocal"]),
    // --- fx / dark / warm / bright / crisp / airy ---
    ("fx", &["fx"]),
    ("effect", &["fx"]),
    ("effects", &["fx"]),
    ("sfx", &["fx"]),
    ("riser", &["fx"]),
    ("risers", &["fx"]),
    ("sweep", &["fx"]),
    ("sweeps", &["fx"]),
    ("swept", &["fx"]),
    ("transition", &["fx"]),
    ("transitions", &["fx"]),
    ("impact", &["fx"]),
    ("impacts", &["fx"]),
    ("whoosh", &["fx"]),
    ("whooshes", &["fx"]),
    ("zap", &["fx"]),
    ("laser", &["fx"]),
    ("glitch", &["fx"]),
    ("glitchy", &["fx"]),
    ("texture", &["fx"]),
    ("textures", &["fx"]),
    ("foley", &["fx"]),
    ("dark", &["dark"]),
    ("darkness", &["dark"]),
    ("darkened", &["dark"]),
    ("moody", &["dark"]),
    ("gloomy", &["dark"]),
    ("murky", &["dark"]),
    ("somber", &["dark"]),
    ("sombre", &["dark"]),
    ("shadowy", &["dark"]),
    ("dim", &["dark"]),
    ("night", &["dark"]),
    ("nocturnal", &["dark"]),
    ("eerie", &["dark"]),
    ("ominous", &["dark"]),
    ("bleak", &["dark"]),
    ("warm", &["warm"]),
    ("warmth", &["warm"]),
    ("warmish", &["warm"]),
    ("cozy", &["warm"]),
    ("cosy", &["warm"]),
    ("rich", &["warm"]),
    ("lush", &["warm"]),
    ("bright", &["bright"]),
    ("brightness", &["bright"]),
    ("shiny", &["bright"]),
    ("sparkling", &["bright"]),
    ("gleaming", &["bright"]),
    ("vivid", &["bright"]),
    ("luminous", &["bright"]),
    ("sunny", &["bright"]),
    ("brilliant", &["bright"]),
    ("shimmering", &["bright"]),
    ("shimmer", &["bright"]),
    ("shines", &["bright"]),
    ("crisp", &["crisp"]),
    ("crispy", &["crisp"]),
    ("crisply", &["crisp"]),
    ("crystalline", &["crisp"]),
    ("detailed", &["crisp"]),
    ("articulate", &["crisp"]),
    ("defined", &["crisp"]),
    ("high definition", &["crisp"]),
    ("air", &["airy"]),
    ("airy", &["airy"]),
    ("airiness", &["airy"]),
    ("breathy", &["airy"]),
    ("breezy", &["airy"]),
    ("spacious", &["airy"]),
    ("open", &["airy"]),
    ("open top", &["airy"]),
    ("top end", &["airy"]),
    // --- dynamics / tone ---
    ("punchy", &["punchy"]),
    ("punch", &["punchy"]),
    ("punching", &["punchy"]),
    ("punchiness", &["punchy"]),
    ("impactful", &["punchy"]),
    ("slap", &["punchy"]),
    ("slappy", &["punchy"]),
    ("smack", &["punchy"]),
    ("knocking", &["punchy"]),
    ("transient", &["punchy"]),
    ("transients", &["punchy"]),
    ("attack", &["punchy"]),
    ("snappy", &["snappy"]),
    ("snap", &["snappy"]),
    ("snaps", &["snappy"]),
    ("cracking", &["snappy"]),
    ("crack", &["snappy"]),
    ("popping", &["snappy"]),
    ("pop", &["snappy"]),
    ("tight", &["tight"]),
    ("tightly", &["tight"]),
    ("tightness", &["tight"]),
    ("focused", &["tight"]),
    ("precise", &["tight"]),
    ("controlled", &["tight"]),
    ("dry", &["tight"]),
    ("boomy", &["boomy"]),
    ("boom", &["boomy"]),
    ("booms", &["boomy"]),
    ("booming", &["boomy"]),
    ("thud", &["boomy"]),
    ("thuddy", &["boomy"]),
    ("rumble", &["boomy"]),
    ("rumbling", &["boomy"]),
    ("rumbly", &["boomy"]),
    ("deep", &["deep"]),
    ("deeply", &["deep"]),
    ("depth", &["deep"]),
    ("lo fi", &["lo-fi"]),
    ("lofi", &["lo-fi"]),
    ("low fidelity", &["lo-fi"]),
    ("low fi", &["lo-fi"]),
    ("vintage", &["lo-fi"]),
    ("retro", &["lo-fi"]),
    ("tape", &["lo-fi"]),
    ("tapey", &["lo-fi"]),
    ("dusty", &["lo-fi"]),
    ("degraded", &["lo-fi"]),
    ("bitcrushed", &["lo-fi"]),
    ("bit crush", &["lo-fi"]),
    ("bitcrush", &["lo-fi"]),
    ("grainy", &["lo-fi"]),
    ("noisy", &["noisy"]),
    ("noise", &["noisy"]),
    ("noises", &["noisy"]),
    ("hiss", &["noisy"]),
    ("hissy", &["noisy"]),
    ("static", &["noisy"]),
    ("staticky", &["noisy"]),
    ("ambient", &["ambient"]),
    ("ambience", &["ambient"]),
    ("ambiance", &["ambient"]),
    ("drone", &["ambient"]),
    ("drones", &["ambient"]),
    ("wash", &["ambient"]),
    ("washes", &["ambient"]),
    ("soundscape", &["ambient"]),
    ("soundscapes", &["ambient"]),
    ("meditative", &["ambient"]),
    ("chill", &["ambient"]),
    ("chillout", &["ambient"]),
    ("calm", &["ambient"]),
    ("calming", &["ambient"]),
    ("relaxed", &["ambient"]),
    ("relaxing", &["ambient"]),
    ("atmospheric", &["atmospheric"]),
    ("atmosphere", &["atmospheric"]),
    ("atmospheres", &["atmospheric"]),
    ("cinematic", &["atmospheric"]),
    ("epic", &["atmospheric"]),
    ("ethereal", &["atmospheric"]),
    ("dreamy", &["atmospheric"]),
    ("spacy", &["atmospheric"]),
    ("spacey", &["atmospheric"]),
    ("cosmic", &["atmospheric"]),
    ("floating", &["atmospheric"]),
    // --- tempo / mode / form ---
    ("fast", &["fast"]),
    ("faster", &["fast"]),
    ("quick", &["fast"]),
    ("quickly", &["fast"]),
    ("speedy", &["fast"]),
    ("rapid", &["fast"]),
    ("uptempo", &["fast"]),
    ("up tempo", &["fast"]),
    ("high tempo", &["fast"]),
    ("energetic", &["fast"]),
    ("driving", &["fast"]),
    ("slow", &["slow"]),
    ("slower", &["slow"]),
    ("slowly", &["slow"]),
    ("sluggish", &["slow"]),
    ("downtempo", &["slow"]),
    ("down tempo", &["slow"]),
    ("low tempo", &["slow"]),
    ("lazy", &["slow"]),
    ("laid back", &["slow"]),
    ("laidback", &["slow"]),
    ("major", &["major"]),
    ("maj", &["major"]),
    ("happy", &["major"]),
    ("uplifting", &["major"]),
    ("joyful", &["major"]),
    ("cheerful", &["major"]),
    ("minor", &["minor"]),
    ("sad", &["minor"]),
    ("melancholy", &["minor"]),
    ("melancholic", &["minor"]),
    ("one shot", &["one-shot"]),
    ("oneshot", &["one-shot"]),
    ("single hit", &["one-shot"]),
    ("one hit", &["one-shot"]),
    ("hit sample", &["one-shot"]),
    ("loop", &["loop"]),
    ("loops", &["loop"]),
    ("looping", &["loop"]),
    ("looped", &["loop"]),
    ("repeating", &["loop"]),
    ("repeat", &["loop"]),
    ("cyclic", &["loop"]),
    ("cycle", &["loop"]),
    ("loopable", &["loop"]),
    ("song", &["song"]),
    ("songs", &["song"]),
    ("track", &["song"]),
    ("tracks", &["song"]),
    ("full track", &["song"]),
    ("full song", &["song"]),
    ("full length", &["song"]),
    ("long form", &["song"]),
    ("music", &["song"]),
    ("tune", &["song"]),
    ("piece", &["song"]),
];

/// Tokenizes raw query text into positive tokens and tokens negated with a
/// leading `-`, or a standalone `not` / `no` marker. Hyphens inside words
/// (e.g. `lo-fi`) stay word separators as before.
fn preprocess_signed(raw: &str) -> (Vec<String>, Vec<String>) {
    let lower = raw.to_lowercase();
    let chars: Vec<char> = lower.chars().collect();
    let mut positive = Vec::new();
    let mut negative = Vec::new();
    let mut negate_next = false;
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        let mut token_neg = false;
        if ch == '-' {
            if i + 1 < chars.len() && chars[i + 1].is_alphanumeric() {
                token_neg = true;
                i += 1;
            } else {
                i += 1;
                continue;
            }
        } else if !(ch.is_alphanumeric() || ch == '#' || ch == '.') {
            i += 1;
            continue;
        }
        let mut tok = String::new();
        while i < chars.len() {
            let c = chars[i];
            if c.is_alphanumeric() || c == '#' || c == '.' {
                tok.push(c);
                i += 1;
            } else if c == '-' || c == '_' || c == '\'' || c == '/' || c == ':' {
                i += 1;
                break;
            } else {
                break;
            }
        }
        if tok.is_empty() {
            continue;
        }
        if !token_neg && (tok == "not" || tok == "no") {
            negate_next = true;
            continue;
        }
        let is_negated = token_neg || negate_next;
        negate_next = false;
        if is_negated {
            negative.push(tok);
        } else {
            positive.push(tok);
        }
    }
    (positive, negative)
}

fn parse_number(tok: &str) -> Option<f64> {
    let cleaned = tok.trim_matches(|c: char| !c.is_ascii_digit() && c != '.');
    if cleaned.is_empty() {
        return None;
    }
    cleaned.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn mode_from_word(s: &str) -> Option<&'static str> {
    match s {
        "major" | "maj" => Some("major"),
        "minor" | "min" => Some("minor"),
        _ => None,
    }
}

fn canonical_root(letter: char, accidental: Option<char>) -> Option<String> {
    let base = letter.to_ascii_uppercase();
    let natural = match base {
        'C' => "C",
        'D' => "D",
        'E' => "E",
        'F' => "F",
        'G' => "G",
        'A' => "A",
        'B' => "B",
        _ => return None,
    };
    let sharp = format!("{natural}#");
    let result = match (natural, accidental) {
        ("C", Some('b')) => "B".to_string(),
        ("D", Some('b')) => "C#".to_string(),
        ("E", Some('b')) => "D#".to_string(),
        ("F", Some('b')) => "E".to_string(),
        ("G", Some('b')) => "F#".to_string(),
        ("A", Some('b')) => "G#".to_string(),
        ("B", Some('b')) => "A#".to_string(),
        (_, Some('#')) => sharp,
        (_, Some('s')) => sharp,
        (_, None) => natural.to_string(),
        _ => return None,
    };
    Some(result)
}

fn parse_combined_key_token(tok: &str) -> Option<(String, String)> {
    let chars: Vec<char> = tok.chars().collect();
    if chars.len() < 2 {
        return None;
    }
    let letter = chars[0];
    if !('a'..='g').contains(&letter) {
        return None;
    }
    let mut idx = 1usize;
    let mut accidental = None;
    if idx < chars.len() && (chars[idx] == '#' || chars[idx] == 'b') {
        accidental = Some(chars[idx]);
        idx += 1;
    }
    if idx >= chars.len() {
        return None;
    }
    let rest: String = chars[idx..].iter().collect();
    let mode = match rest.as_str() {
        "major" | "maj" => "major",
        "minor" | "min" => "minor",
        "m" => "minor",
        _ => return None,
    };
    let root = canonical_root(letter, accidental)?;
    Some((root, mode.to_string()))
}

/// Canonicalizes key spellings such as `"Fm"`, `"F:min"`, `"f minor"`,
/// `"C#m"`, `"Db minor"`, `"Cmaj"`, and `"C"` into `"F minor"`, `"C# minor"`,
/// `"C major"`, etc.
pub fn canonicalize_musical_key(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut normalized = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        match ch {
            ':' | '_' | '-' | '/' => normalized.push(' '),
            _ => normalized.push(ch),
        }
    }
    let tokens: Vec<&str> = normalized.split_whitespace().collect();
    if tokens.is_empty() {
        return None;
    }
    let first = tokens[0];
    let mut chars = first.chars();
    let root_letter = chars.next()?;
    let upper = root_letter.to_ascii_uppercase();
    if !('A'..='G').contains(&upper) {
        return None;
    }
    let rest_chars: Vec<char> = chars.collect();
    let mut idx = 0usize;
    let mut accidental: Option<char> = None;
    if idx < rest_chars.len() {
        match rest_chars[idx] {
            '#' | '♯' => {
                accidental = Some('#');
                idx += 1;
            }
            'b' | '♭' => {
                accidental = Some('b');
                idx += 1;
            }
            _ => {}
        }
    }
    let mut remainder: String = rest_chars[idx..].iter().collect();
    let rem_lower = remainder.to_ascii_lowercase();
    if accidental.is_none() && rem_lower.starts_with("sharp") {
        accidental = Some('#');
        remainder = remainder[5..].to_string();
    } else if accidental.is_none() && rem_lower.starts_with("flat") {
        accidental = Some('b');
        remainder = remainder[4..].to_string();
    }
    let mut token_idx = 1usize;
    let mut mode: Option<&'static str> = None;
    let rem_raw = remainder.trim();
    if !rem_raw.is_empty() {
        if rem_raw == "M" {
            mode = Some("major");
        } else {
            mode = match rem_raw.to_ascii_lowercase().as_str() {
                "m" | "min" | "minor" => Some("minor"),
                "maj" | "major" => Some("major"),
                _ => return None,
            };
        }
    }
    if mode.is_none() && token_idx < tokens.len() && accidental.is_none() {
        let nxt = tokens[token_idx].to_ascii_lowercase();
        if nxt == "sharp" {
            accidental = Some('#');
            token_idx += 1;
        } else if nxt == "flat" {
            accidental = Some('b');
            token_idx += 1;
        }
    }
    if mode.is_none() && token_idx < tokens.len() {
        let nraw = tokens[token_idx];
        if nraw == "M" {
            mode = Some("major");
            token_idx += 1;
        } else {
            mode = match nraw.to_ascii_lowercase().as_str() {
                "m" | "min" | "minor" => Some("minor"),
                "maj" | "major" => Some("major"),
                _ => None,
            };
            if mode.is_some() {
                token_idx += 1;
            }
        }
    }
    let mode = mode.unwrap_or("major");
    if token_idx < tokens.len() {
        return None;
    }
    let root = canonical_root(root_letter, accidental)?;
    Some(format!("{root} {mode}"))
}

fn sorted_phrases() -> &'static [(Vec<&'static str>, &'static [&'static str])] {
    static SORTED: OnceLock<Vec<(Vec<&'static str>, &'static [&'static str])>> = OnceLock::new();
    SORTED.get_or_init(|| {
        let mut order: Vec<usize> = (0..PHRASES.len()).collect();
        order.sort_by(|&a, &b| {
            let wa = PHRASES[a].0.split(' ').count();
            let wb = PHRASES[b].0.split(' ').count();
            wb.cmp(&wa)
                .then_with(|| PHRASES[b].0.len().cmp(&PHRASES[a].0.len()))
        });
        order
            .into_iter()
            .map(|pi| {
                let p_tokens: Vec<&'static str> = PHRASES[pi].0.split(' ').collect();
                (p_tokens, PHRASES[pi].1)
            })
            .collect()
    })
}

/// Matches the phrase table against normalized tokens and returns per-token
/// labels plus a mask of tokens consumed by matched phrases.
fn match_phrase_labels(tokens: &[String]) -> (Vec<Vec<String>>, Vec<bool>) {
    let mut matched_labels = vec![Vec::new(); tokens.len()];
    let mut removed = vec![false; tokens.len()];
    if tokens.is_empty() {
        return (matched_labels, removed);
    }
    for (p_tokens, labels) in sorted_phrases() {
        let plen = p_tokens.len();
        if plen == 0 || plen > tokens.len() {
            continue;
        }
        let mut pos = 0usize;
        while pos + plen <= tokens.len() {
            let mut hit = true;
            for k in 0..plen {
                if removed[pos + k] || tokens[pos + k] != p_tokens[k] {
                    hit = false;
                    break;
                }
            }
            if hit {
                for k in 0..plen {
                    removed[pos + k] = true;
                }
                for &lab in *labels {
                    matched_labels[pos].push(lab.to_string());
                }
                pos += plen;
            } else {
                pos += 1;
            }
        }
    }
    (matched_labels, removed)
}

/// Parses natural-language audio queries into canonical descriptors + BPM/key.
pub fn parse_semantic_audio_query(raw_query: &str) -> SemanticAudioQuery {
    let (tokens, negative_tokens) = preprocess_signed(raw_query);
    let mut consumed = vec![false; tokens.len()];
    let mut bpm: Option<f64> = None;
    let mut bpm_tolerance: Option<f64> = None;

    // --- Natural BPM extraction ---
    let mut i = 0usize;
    while i < tokens.len() {
        let tok = tokens[i].as_str();
        if tok == "bpm" {
            // Range or plain number in the following token.
            if i + 1 < tokens.len() {
                let nx = tokens[i + 1].as_str();
                if let Some(sep) = nx.find("..") {
                    let lo = parse_number(&nx[..sep]);
                    let hi = parse_number(&nx[sep + 2..]);
                    if let (Some(lo), Some(hi)) = (lo, hi) {
                        if lo > 0.0 && hi >= lo {
                            bpm = Some((lo + hi) * 0.5);
                            bpm_tolerance = Some(((hi - lo) * 0.5 + 2.0).max(4.0));
                            consumed[i] = true;
                            consumed[i + 1] = true;
                            i += 2;
                            continue;
                        }
                    }
                } else if let Some(v) = parse_number(nx) {
                    if v > 0.0 && v <= 400.0 {
                        let wide = i > 0
                            && matches!(
                                tokens[i - 1].as_str(),
                                "around" | "about" | "approx" | "roughly" | "near" | "~"
                            );
                        bpm = Some(v.round());
                        bpm_tolerance = Some(if wide { 10.0 } else { 6.0 });
                        consumed[i] = true;
                        consumed[i + 1] = true;
                        i += 2;
                        continue;
                    }
                }
            }
        } else if let Some(prefix) = tok.strip_suffix("bpm") {
            if !prefix.is_empty() {
                if let Some(v) = parse_number(prefix) {
                    if v > 0.0 && v <= 400.0 {
                        bpm = Some(v.round());
                        bpm_tolerance = Some(6.0);
                        consumed[i] = true;
                    }
                }
            }
        } else if let Some(v) = parse_number(tok) {
            if v > 0.0 && v <= 400.0 && v.fract() == 0.0 && i + 1 < tokens.len() && tokens[i + 1] == "bpm" {
                let wide = i > 0
                    && matches!(
                        tokens[i - 1].as_str(),
                        "around" | "about" | "approx" | "roughly" | "near" | "~"
                    );
                bpm = Some(v.round());
                bpm_tolerance = Some(if wide { 10.0 } else { 6.0 });
                consumed[i] = true;
                consumed[i + 1] = true;
                i += 2;
                continue;
            }
        }
        i += 1;
    }

    // --- Natural key extraction ---
    let mut key: Option<String> = None;
    let mut key_root: Option<String> = None;
    let mut key_mode: Option<String> = None;
    let mut i = 0usize;
    while i < tokens.len() && key.is_none() {
        if consumed[i] {
            i += 1;
            continue;
        }
        let tok = tokens[i].as_str();
        // Combined form: f#m, dm, c#minor, fmaj, ...
        if let Some((root, mode)) = parse_combined_key_token(tok) {
            key = Some(format!("{root} {mode}"));
            key_root = Some(root);
            key_mode = Some(mode);
            consumed[i] = true;
            break;
        }
        // Space form: <root>[#|b] ["sharp"|"flat"] <major|minor|maj|min|m>
        let mut chars = tok.chars();
        if let Some(letter) = chars.next() {
            if ('a'..='g').contains(&letter) {
                let rest: String = chars.collect();
                let root_acc: Option<(char, Option<char>)> = if rest.is_empty() {
                    Some((letter, None))
                } else if rest.len() == 1 && (rest == "#" || rest == "b") {
                    Some((letter, rest.chars().next()))
                } else {
                    None
                };
                if let Some((l, mut acc)) = root_acc {
                    let mut mode_idx = i + 1;
                    if mode_idx < tokens.len() && !consumed[mode_idx] {
                        let next = tokens[mode_idx].as_str();
                        if next == "sharp" {
                            acc = Some('#');
                            mode_idx += 1;
                        } else if next == "flat" {
                            acc = Some('b');
                            mode_idx += 1;
                        }
                    }
                    if mode_idx < tokens.len() && !consumed[mode_idx] {
                        let mode_tok = tokens[mode_idx].as_str();
                        let mode = mode_from_word(mode_tok).or_else(|| {
                            if mode_tok == "m" {
                                Some("minor")
                            } else {
                                None
                            }
                        });
                        if let Some(mode) = mode {
                            if let Some(root) = canonical_root(l, acc) {
                                key = Some(format!("{root} {mode}"));
                                key_root = Some(root);
                                key_mode = Some(mode.to_string());
                                for c in &mut consumed[i..=mode_idx] {
                                    *c = true;
                                }
                                break;
                            }
                        }
                    }
                }
            }
        }
        i += 1;
    }

    // --- Descriptor phrase matching (longest phrases first) ---
    let remaining: Vec<String> = tokens
        .iter()
        .enumerate()
        .filter(|(idx, _)| !consumed[*idx])
        .map(|(_, t)| t.clone())
        .collect();
    let (matched_labels, leftover_removed) = match_phrase_labels(&remaining);

    let mut descriptors: Vec<String> = Vec::new();
    for labs in matched_labels {
        for lab in labs {
            if !descriptors.contains(&lab) {
                descriptors.push(lab);
            }
        }
    }
    let (neg_labels, _) = match_phrase_labels(&negative_tokens);
    let mut excluded_descriptors: Vec<String> = Vec::new();
    for labs in neg_labels {
        for lab in labs {
            if !excluded_descriptors.contains(&lab) {
                excluded_descriptors.push(lab);
            }
        }
    }
    let residual_text = tokens
        .iter()
        .enumerate()
        .filter(|(idx, _)| !consumed[*idx])
        .enumerate()
        .filter_map(|(ri, (_, t))| {
            if ri < leftover_removed.len() && !leftover_removed[ri] {
                Some(t.clone())
            } else {
                None
            }
        })
        .collect::<Vec<_>>()
        .join(" ");

    SemanticAudioQuery {
        raw: raw_query.to_string(),
        concepts: descriptors.clone(),
        descriptors,
        excluded_descriptors,
        bpm,
        bpm_tolerance,
        key,
        key_root,
        key_mode,
        residual_text,
    }
}

fn tag_value(tags: &[AcousticTag], label: &str) -> Option<f32> {
    tags.iter()
        .find(|t| t.label == label)
        .map(|t| t.score.clamp(0.0, 1.0))
}

/// Computes a concept match score [0, 1] from profile features (plus vector hints).
fn feature_score(label: &str, p: &AcousticProfile, vec: &[f32; SEMANTIC_DIM]) -> f32 {
    let sub = p.sub_bass.clamp(0.0, 1.0);
    let bass = p.bass.clamp(0.0, 1.0);
    let low_mid = p.low_mid.clamp(0.0, 1.0);
    let mid = p.mid.clamp(0.0, 1.0);
    let high_mid = p.high_mid.clamp(0.0, 1.0);
    let presence = p.presence.clamp(0.0, 1.0);
    let air = p.air.clamp(0.0, 1.0);
    let low_total = ((sub + bass).max(vec[25].clamp(0.0, 1.0) * 0.9)).clamp(0.0, 1.0);
    let sat = p
        .saturation_index
        .max(vec[7].clamp(0.0, 1.0) * 0.95)
        .clamp(0.0, 1.0);
    let rough = p
        .spectral_roughness
        .max(vec[8].clamp(0.0, 1.0) * 0.9)
        .clamp(0.0, 1.0);
    let tonal = p.tonalness.clamp(0.0, 1.0);
    let flat = p.spectral_flatness.clamp(0.0, 1.0);
    let trans = p.transient_sharpness.clamp(0.0, 1.0);
    let centroid = p.spectral_centroid_hz.max(1.0);
    let darkness = 1.0 - (centroid / 800.0).clamp(0.0, 1.0);
    let attack_slow = (p.attack_ms / 160.0).clamp(0.0, 1.0);
    let hi_energy = ((presence * 0.85 + air + high_mid * 0.35) * 0.8).clamp(0.0, 1.0);
    let bright_hz = (p.spectral_centroid_hz / 6000.0).clamp(0.0, 1.0);
    let crest_term = ((2.6 - p.crest_factor_db) / 1.8).clamp(0.0, 1.0);
    let clip = p.clip_ratio.clamp(0.0, 1.0);
    let clean_score = ((1.0 - sat * 1.15).clamp(0.0, 1.0)
        * (1.0 - flat * 0.55).clamp(0.0, 1.0)
        * (1.0 - rough * 0.35).clamp(0.0, 1.0))
    .clamp(0.0, 1.0);
    let bass_score = (low_total
        * (0.28
            + 0.62 * (1.0 - (centroid / 700.0).clamp(0.0, 1.0))
            + 0.10 * sub))
    .clamp(0.0, 1.0);
    let one_shot = p.duration_class == "one-shot";
    let short_gate = if one_shot { 1.0 } else { 0.25 };
    let snare_body =
        (low_mid * 0.50 + mid + high_mid * 0.85 + presence * 0.35 + bass * 0.25).clamp(0.0, 1.0);
    let snare_short = if one_shot { 0.8 } else { 0.15 };
    let hat_short = if one_shot { 0.8 } else { 0.12 };

    match label {
        "distorted" => (sat * 0.88 + rough * 0.12).clamp(0.0, 1.0),
        "overdriven" => (sat * 0.84 + clip.min(0.4) * 0.16).clamp(0.0, 1.0),
        "saturated" => (sat * 0.80 + crest_term * 0.20).clamp(0.0, 1.0),
        "gritty" => (sat * 0.62 + rough * 0.38).clamp(0.0, 1.0),
        "fuzzy" => (sat * 0.48 + rough * 0.52).clamp(0.0, 1.0),
        "heavy" => (low_total * (0.58 + 0.42 * sat)).clamp(0.0, 1.0),
        "aggressive" => {
            (sat * 0.55 + trans * 0.25 + rough * 0.12 + hi_energy * 0.10).clamp(0.0, 1.0)
        }
        "clean" => clean_score,
        "soft" => (clean_score * (1.0 - trans * 0.35)).clamp(0.0, 1.0),
        "bass" => bass_score,
        "sub-bass" => ((sub * 1.25).clamp(0.0, 1.0)
            * (0.75 + 0.25 * tonal)
            * (1.0 - trans * 0.25))
            .clamp(0.0, 1.0),
        "808" => (low_total * (0.55 + 0.45 * sat) * (0.72 + 0.28 * tonal)).clamp(0.0, 1.0),
        "reese" => 0.0,
        "kick" => (low_total * (0.35 + 0.65 * trans) * short_gate).clamp(0.0, 1.0),
        "snare" => {
            let snare_energy = (snare_body * 0.75 + rough * 0.45).clamp(0.0, 1.0);
            (snare_energy
                * (0.45 + 0.55 * trans)
                * (0.50 + 0.50 * rough)
                * snare_short)
            .clamp(0.0, 1.0)
        }
        "hi-hat" => (hi_energy
            * (0.35 + 0.65 * trans)
            * (0.55 + 0.45 * rough)
            * hat_short)
            .clamp(0.0, 1.0),
        "cymbal" => {
            (hi_energy * rough * (0.25 + 0.75 * trans) * (1.0 - hat_short * 0.5)).clamp(0.0, 1.0)
        }
        "percussion" => {
            (trans * (0.55 + 0.45 * (1.0 - tonal * 0.5)) * if one_shot { 1.0 } else { 0.25 })
                .clamp(0.0, 1.0)
        }
        "pad" => (attack_slow
            * (0.45 + 0.55 * tonal)
            * (1.0 - flat * 0.6)
            * if p.duration_class == "one-shot" { 0.55 } else { 1.0 })
        .clamp(0.0, 1.0),
        "synth" => (tonal
            * (1.0 - flat * 0.5)
            * if one_shot { 0.72 } else { 1.0 })
        .clamp(0.0, 1.0),
        "lead" => {
            let lead_band = (mid * 0.8 + high_mid * 0.75 + presence * 0.35).clamp(0.0, 1.0);
            (lead_band * tonal * if one_shot { 0.7 } else { 1.0 }).clamp(0.0, 1.0)
        }
        "keys" => {
            let key_band = (low_mid * 0.75 + mid + high_mid * 0.25).clamp(0.0, 1.0);
            (tonal
                * clean_score
                * (1.0 - attack_slow * 0.75)
                * (0.55 + 0.45 * (1.0 - bright_hz))
                * (0.25 + 0.75 * key_band))
            .clamp(0.0, 1.0)
        }
        "vocal" => p.vocal_presence.clamp(0.0, 1.0),
        "fx" => {
            ((1.0 - tonal) * (0.42 + 0.35 * flat) * if one_shot { 0.45 } else { 1.0 })
                .clamp(0.0, 1.0)
        }
        "dark" => (darkness * 0.85 + low_total * 0.15).clamp(0.0, 1.0),
        "warm" => {
            let warm_band =
                (low_mid + mid * 0.6 + bass * 0.35 + sub * 0.15).clamp(0.0, 1.0);
            (warm_band
                * (1.0 - sat * 0.35)
                * (1.0 - (p.spectral_centroid_hz / 2500.0).clamp(0.0, 1.0) * 0.55))
                .clamp(0.0, 1.0)
        }
        "bright" => {
            let bright_log =
                ((p.spectral_centroid_hz.max(100.0) / 100.0).log10() / 2.0).clamp(0.0, 1.0);
            (hi_energy * 0.55 + bright_log * 0.55 - sat * 0.1).clamp(0.0, 1.0)
        }
        "crisp" => {
            (hi_energy * (0.45 + 0.55 * trans) * (0.5 + 0.5 * tonal)).clamp(0.0, 1.0)
        }
        "airy" => (air * 0.85 + presence * 0.35).clamp(0.0, 1.0),
        "punchy" => {
            (trans * (0.55 + 0.45 * low_total) * if one_shot { 1.0 } else { 0.65 }).clamp(0.0, 1.0)
        }
        "snappy" => {
            (trans * (0.35 + 0.65 * snare_body) * (0.55 + 0.45 * rough)).clamp(0.0, 1.0)
        }
        "tight" => (trans * (0.55 + 0.45 * short_gate)).clamp(0.0, 1.0),
        "boomy" => (low_total
            * (0.4 + 0.6 * darkness)
            * (0.6 + 0.4 * (sub * 1.5).clamp(0.0, 1.0)))
        .clamp(0.0, 1.0),
        "deep" => (low_total * (1.0 - (centroid / 500.0).clamp(0.0, 1.0) * 0.45)).clamp(0.0, 1.0),
        "lo-fi" => {
            (rough * 0.55 + (1.0 - tonal) * 0.25 + flat * 0.2).clamp(0.0, 1.0)
        }
        "noisy" => (rough * 0.50 + flat * 0.55).clamp(0.0, 1.0),
        "ambient" => (attack_slow
            * tonal
            * (1.0 - trans * 0.5)
            * if one_shot { 0.55 } else { 1.0 })
        .clamp(0.0, 1.0),
        "atmospheric" => (((1.0 - tonal) * (1.0 - trans * 0.45) + attack_slow * 0.25)
            * if one_shot { 0.55 } else { 1.0 })
        .clamp(0.0, 1.0),
        "fast" => p
            .bpm
            .map(|b| ((b - 110.0) / 40.0).clamp(0.0, 1.0) as f32)
            .unwrap_or(0.0),
        "slow" => p
            .bpm
            .map(|b| ((105.0 - b) / 35.0).clamp(0.0, 1.0) as f32)
            .unwrap_or(0.0),
        "major" => {
            if p.mode.as_deref() == Some("major") {
                p.key_confidence.clamp(0.0, 1.0)
            } else {
                0.0
            }
        }
        "minor" => {
            if p.mode.as_deref() == Some("minor") {
                p.key_confidence.clamp(0.0, 1.0)
            } else {
                0.0
            }
        }
        "one-shot" => {
            if p.duration_class == "one-shot" {
                0.95
            } else {
                0.0
            }
        }
        "loop" => {
            if p.duration_class == "loop" {
                0.9
            } else {
                0.0
            }
        }
        "song" => {
            if p.duration_class == "track" {
                0.95
            } else {
                0.0
            }
        }
        _ => 0.0,
    }
}

fn descriptor_score(
    label: &str,
    profile: &AcousticProfile,
    vec: &[f32; SEMANTIC_DIM],
    tags: &[AcousticTag],
) -> f32 {
    let feat = feature_score(label, profile, vec);
    let tag = tag_value(tags, label).unwrap_or(0.0);
    feat.max(tag).clamp(0.0, 1.0)
}

/// Scores an analyzed audio profile against a parsed semantic query.
///
/// Returns `None` when the query has no acoustic/musical concepts, the audio
/// is silent or contradicted by the query, or the final match score is below
/// the quality threshold.
pub fn score_audio_semantic(
    q: &SemanticAudioQuery,
    profile: &AcousticProfile,
    vec: &[f32; SEMANTIC_DIM],
    tags: &[AcousticTag],
    bpm: Option<f64>,
    key: Option<&str>,
) -> Option<SemanticMatch> {
    if !q.has_signal() || profile.is_silent {
        return None;
    }

    // Negated descriptors (`bass -distorted`, `not clean`) exclude matches.
    for label in &q.excluded_descriptors {
        if descriptor_score(label, profile, vec, tags) >= EXCLUDE_SCORE {
            return None;
        }
    }

    let mut desc_scores_stack = [0.0f32; 16];
    let mut desc_scores_heap: Vec<f32> = Vec::new();
    let use_heap = q.descriptors.len() > desc_scores_stack.len();
    if use_heap {
        desc_scores_heap.reserve(q.descriptors.len());
    }
    let mut product = 1.0f64;
    let mut min_score = 1.0f32;
    let mut n_scores = 0usize;

    for (idx, label) in q.descriptors.iter().enumerate() {
        let s = descriptor_score(label, profile, vec, tags);
        if s < MIN_DESCRIPTOR_FLOOR {
            return None;
        }
        if use_heap {
            desc_scores_heap.push(s);
        } else {
            desc_scores_stack[idx] = s;
        }
        let clamped = s.clamp(0.0, 1.0);
        product *= (clamped as f64).max(1e-6);
        if clamped < min_score {
            min_score = clamped;
        }
        n_scores += 1;
    }

    let mut bpm_score: Option<(f64, f32)> = None;
    if let Some(target) = q.bpm {
        let tol = q.bpm_tolerance.unwrap_or(8.0).max(1.0);
        let actual = bpm.or(profile.bpm);
        // A tempo query cannot match an unmeasured/one-shot signal.
        let actual = actual?;
        let mut s = 0.0f32;
        let candidates = [(actual, 1.0f64), (actual * 0.5, 0.72f64), (actual * 2.0, 0.72f64)];
        for (cand, scale) in candidates {
            let diff = (target - cand).abs();
            if diff <= tol {
                let v = ((1.0 - diff / tol) * scale).clamp(0.0, 1.0) as f32;
                if v > s {
                    s = v;
                }
            }
        }
        bpm_score = Some((target, s));
        let clamped = s.clamp(0.0, 1.0);
        product *= (clamped as f64).max(1e-6);
        if clamped < min_score {
            min_score = clamped;
        }
        n_scores += 1;
    }

    let mut matched_key: Option<&str> = None;
    if let Some(target_key) = q.key.as_deref() {
        let target_canon = canonicalize_musical_key(target_key)?;
        let actual_key = key.or(profile.musical_key.as_deref());
        let actual_canon = actual_key.and_then(canonicalize_musical_key)?;
        if actual_canon != target_canon {
            return None;
        }
        matched_key = Some(target_key);
        // s = 1.0: product *= 1.0, min_score unchanged
        n_scores += 1;
    }

    if n_scores == 0 {
        return None;
    }
    // Conjunctive combination: geometric mean (penalizes any weak facet)
    // blended with an explicit min-score penalty (rejects contradictions).
    let geo = product.powf(1.0 / n_scores as f64) as f32;
    let blended = 0.65 * geo + 0.35 * min_score;
    let min_penalty = 0.55 + 0.45 * min_score;
    let score = (blended * min_penalty).clamp(0.0, 1.0);
    if score < MATCH_THRESHOLD {
        return None;
    }

    // Format reasons only for candidates that pass the threshold.
    let mut reasons = Vec::with_capacity(n_scores);
    let d_scores: &[f32] = if use_heap {
        &desc_scores_heap
    } else {
        &desc_scores_stack[..q.descriptors.len()]
    };
    for (label, &s) in q.descriptors.iter().zip(d_scores.iter()) {
        reasons.push(format!("acoustic:{} ({}%)", label, (s * 100.0).round() as i32));
    }
    if let Some((target, s)) = bpm_score {
        reasons.push(format!(
            "bpm:{} ({}%)",
            target.round() as i64,
            (s * 100.0).round() as i32
        ));
    }
    if let Some(target_key) = matched_key {
        reasons.push(format!("key:{} (100%)", target_key));
    }
    Some(SemanticMatch { score, reasons })
}
