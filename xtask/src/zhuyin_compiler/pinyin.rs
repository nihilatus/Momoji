//! Mandarin Pinyin to packed Zhuyin `(base, tone)` conversion.

use momoji::lexicon::zhuyin::{is_valid_base_syllable, pack_base_syllable};

const INITIAL_PREFIXES: &[(&str, u8)] = &[
    ("zh", 15),
    ("ch", 16),
    ("sh", 17),
    ("b", 1),
    ("p", 2),
    ("m", 3),
    ("f", 4),
    ("d", 5),
    ("t", 6),
    ("n", 7),
    ("l", 8),
    ("g", 9),
    ("k", 10),
    ("h", 11),
    ("j", 12),
    ("q", 13),
    ("x", 14),
    ("r", 18),
    ("z", 19),
    ("c", 20),
    ("s", 21),
];

/// Converts a single Pinyin syllable (uppercase or lowercase, NFC/NFD tone
/// marks, trailing digit `1..=5`, or unmarked neutral tone `5`) into a
/// validated packed Zhuyin `(base, tone)` pair (`tone` in `1..=5`).
pub fn pinyin_to_zhuyin(pinyin: &str) -> Option<(u16, u8)> {
    let (normalized, tone) = normalize_pinyin_and_tone(pinyin)?;
    if normalized.is_empty() {
        return None;
    }

    let (initial, medial, final_) = match normalized.as_str() {
        // Zero-initial `y*` syllables (`ㄧ*` and `ㄩ*`).
        "yi" => (0, 1, 0),
        "ya" => (0, 1, 1),
        "yo" => (0, 1, 2),
        "ye" => (0, 1, 4),
        "yai" => (0, 1, 5),
        "yao" => (0, 1, 7),
        "you" => (0, 1, 8),
        "yan" => (0, 1, 9),
        "yin" => (0, 1, 10),
        "yang" => (0, 1, 11),
        "ying" => (0, 1, 12),
        "yu" | "yü" => (0, 3, 0),
        "yue" | "yüe" => (0, 3, 4),
        "yuan" | "yüan" => (0, 3, 9),
        "yun" | "yün" => (0, 3, 10),
        "yong" => (0, 3, 12),
        // Zero-initial `w*` syllables (`ㄨ*`).
        "wu" => (0, 2, 0),
        "wa" => (0, 2, 1),
        "wo" => (0, 2, 2),
        "wai" => (0, 2, 5),
        "wei" => (0, 2, 6),
        "wan" => (0, 2, 9),
        "wen" => (0, 2, 10),
        "wang" => (0, 2, 11),
        "weng" => (0, 2, 12),
        // Bare `er`.
        "er" => (0, 0, 13),
        other => {
            let (initial, rime) = split_initial(other);
            let (medial, final_) = map_rime(initial, rime)?;
            (initial, medial, final_)
        }
    };

    let base = pack_base_syllable(initial, medial, final_);
    if !is_valid_base_syllable(base) {
        return None;
    }
    Some((base, tone))
}

fn normalize_pinyin_and_tone(input: &str) -> Option<(String, u8)> {
    let mut trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut digit_tone: Option<u8> = None;
    if let Some(last) = trimmed.chars().last() {
        if matches!(last, '1'..='5') {
            digit_tone = Some((last as u8) - b'0');
            trimmed = &trimmed[..trimmed.len() - last.len_utf8()];
        }
    }
    if trimmed.is_empty() {
        return None;
    }

    let lowered = trimmed.to_lowercase().replace("u:", "ü");
    let mut out = String::with_capacity(lowered.len());
    let mut mark_tone: Option<u8> = None;

    for ch in lowered.chars() {
        // Handle NFD combining tone marks emitted by some Unicode sources.
        if let Some(tone) = combining_tone(ch) {
            set_tone(&mut mark_tone, tone)?;
            continue;
        }
        if ch == '\u{0302}' {
            // Combining circumflex turns preceding `e` into `ê`.
            if out.ends_with('e') {
                out.pop();
                out.push('ê');
                continue;
            }
            return None;
        }
        if ch == '\u{0308}' {
            // Combining diaeresis turns preceding `u` into `ü`.
            if out.ends_with('u') {
                out.pop();
                out.push('ü');
                continue;
            }
            return None;
        }

        let (plain, tone) = decode_accented_char(ch)?;
        if let Some(t) = tone {
            set_tone(&mut mark_tone, t)?;
        }
        out.push(plain);
    }

    let tone = match (mark_tone, digit_tone) {
        (Some(m), Some(d)) if m != d => return None,
        (Some(m), _) => m,
        (None, Some(d)) => d,
        // Standard accented Pinyin marks tones 1-4; unmarked syllables are neutral (5).
        (None, None) => 5,
    };
    Some((out, tone))
}

fn combining_tone(ch: char) -> Option<u8> {
    match ch {
        '\u{0304}' => Some(1),
        '\u{0301}' => Some(2),
        '\u{030C}' => Some(3),
        '\u{0300}' => Some(4),
        _ => None,
    }
}

fn set_tone(slot: &mut Option<u8>, tone: u8) -> Option<()> {
    match *slot {
        Some(prev) if prev != tone => None,
        _ => {
            *slot = Some(tone);
            Some(())
        }
    }
}

fn decode_accented_char(ch: char) -> Option<(char, Option<u8>)> {
    let mapped = match ch {
        'v' => ('ü', None),
        'a'..='z' | 'ê' | 'ü' => (ch, None),
        'ā' => ('a', Some(1)),
        'á' => ('a', Some(2)),
        'ǎ' => ('a', Some(3)),
        'à' => ('a', Some(4)),
        'ē' => ('e', Some(1)),
        'é' => ('e', Some(2)),
        'ě' => ('e', Some(3)),
        'è' => ('e', Some(4)),
        'ī' => ('i', Some(1)),
        'í' => ('i', Some(2)),
        'ǐ' => ('i', Some(3)),
        'ì' => ('i', Some(4)),
        'ō' => ('o', Some(1)),
        'ó' => ('o', Some(2)),
        'ǒ' => ('o', Some(3)),
        'ò' => ('o', Some(4)),
        'ū' => ('u', Some(1)),
        'ú' => ('u', Some(2)),
        'ǔ' => ('u', Some(3)),
        'ù' => ('u', Some(4)),
        'ǖ' => ('ü', Some(1)),
        'ǘ' => ('ü', Some(2)),
        'ǚ' => ('ü', Some(3)),
        'ǜ' => ('ü', Some(4)),
        'ế' => ('ê', Some(2)),
        'ề' => ('ê', Some(4)),
        'ń' => ('n', Some(2)),
        'ň' => ('n', Some(3)),
        'ǹ' => ('n', Some(4)),
        'ḿ' => ('m', Some(2)),
        _ => return None,
    };
    Some(mapped)
}

fn split_initial(syl: &str) -> (u8, &str) {
    for &(prefix, initial) in INITIAL_PREFIXES {
        if let Some(rest) = syl.strip_prefix(prefix) {
            return (initial, rest);
        }
    }
    (0, syl)
}

fn map_rime(initial: u8, rime: &str) -> Option<(u8, u8)> {
    // Bare retroflex / sibilant apical vowels: `zhi/chi/shi/ri/zi/ci/si`.
    if (15..=21).contains(&initial) && rime == "i" {
        return Some((0, 0));
    }

    // `j/q/x` always pair `u` with palatal `ü` (medial 3); `n/l` treat ASCII `ue` as `üe`.
    let is_palatal = (12..=14).contains(&initial);
    let is_nl = matches!(initial, 7 | 8);
    if is_palatal {
        match rime {
            "u" | "ü" => return Some((3, 0)),
            "ue" | "üe" => return Some((3, 4)),
            "uan" | "üan" => return Some((3, 9)),
            "un" | "ün" => return Some((3, 10)),
            "iong" => return Some((3, 12)),
            _ => {}
        }
    } else if is_nl && rime == "ue" {
        return Some((3, 4));
    }

    let pair = match rime {
        // Bare finals (no medial).
        "a" => (0, 1),
        "o" => (0, 2),
        "e" => (0, 3),
        "ê" => (0, 4),
        "ai" => (0, 5),
        "ei" => (0, 6),
        "ao" => (0, 7),
        "ou" => (0, 8),
        "an" => (0, 9),
        "en" => (0, 10),
        "ang" => (0, 11),
        "eng" => (0, 12),
        // Medial `ㄧ` (1).
        "i" => (1, 0),
        "ia" => (1, 1),
        "io" => (1, 2),
        "ie" => (1, 4),
        "iai" => (1, 5),
        "iao" => (1, 7),
        "iu" | "iou" => (1, 8),
        "ian" => (1, 9),
        "in" => (1, 10),
        "iang" => (1, 11),
        "ing" => (1, 12),
        // Medial `ㄨ` (2).
        "u" => (2, 0),
        "ua" => (2, 1),
        "uo" => (2, 2),
        "uai" => (2, 5),
        "ui" | "uei" => (2, 6),
        "uan" => (2, 9),
        "un" | "uen" => (2, 10),
        "uang" => (2, 11),
        "ong" | "ueng" => (2, 12),
        // Medial `ㄩ` (3).
        "ü" => (3, 0),
        "üe" => (3, 4),
        "üan" => (3, 9),
        "ün" => (3, 10),
        "iong" => (3, 12),
        _ => return None,
    };
    Some(pair)
}
