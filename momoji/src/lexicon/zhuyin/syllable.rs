//! Mandarin Zhuyin (Bopomofo) syllable packing, parsing, formatting,
//! phonotactic validation, and CJK kanji skeleton extraction.

pub const INITIAL_COUNT: usize = 21;
pub const MEDIAL_COUNT: usize = 3;
pub const FINAL_COUNT: usize = 13;

pub const INITIALS: [char; INITIAL_COUNT] = [
    'ㄅ', 'ㄆ', 'ㄇ', 'ㄈ', 'ㄉ', 'ㄊ', 'ㄋ', 'ㄌ', 'ㄍ', 'ㄎ', 'ㄏ', 'ㄐ', 'ㄑ', 'ㄒ', 'ㄓ', 'ㄔ',
    'ㄕ', 'ㄖ', 'ㄗ', 'ㄘ', 'ㄙ',
];

pub const MEDIALS: [char; MEDIAL_COUNT] = ['ㄧ', 'ㄨ', 'ㄩ'];

pub const FINALS: [char; FINAL_COUNT] = [
    'ㄚ', 'ㄛ', 'ㄜ', 'ㄝ', 'ㄞ', 'ㄟ', 'ㄠ', 'ㄡ', 'ㄢ', 'ㄣ', 'ㄤ', 'ㄥ', 'ㄦ',
];

/// A single Mandarin syllable encoded as a packed `(initial, medial, final_)`
/// base plus a tone (`0` = any/in-progress, `1..=4` = tones 1–4, `5` = neutral).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ZhuyinSyllable {
    pub base: u16,
    pub tone: u8,
}

impl ZhuyinSyllable {
    pub const fn new(base: u16, tone: u8) -> Self {
        Self { base, tone }
    }

    pub const fn key(self) -> u32 {
        pack_syllable_key(self.base, self.tone)
    }
}

/// Bijectively packs `(initial: 0..=21, medial: 0..=3, final_: 0..=13)` into
/// a compact `u16` (`0` = empty slot).
pub const fn pack_base_syllable(initial: u8, medial: u8, final_: u8) -> u16 {
    (initial as u16) * 56 + (medial as u16) * 14 + (final_ as u16)
}

/// Inverse of [`pack_base_syllable`].
pub const fn unpack_base_syllable(base: u16) -> (u8, u8, u8) {
    let initial = (base / 56) as u8;
    let rem = base % 56;
    let medial = (rem / 14) as u8;
    let final_ = (rem % 14) as u8;
    (initial, medial, final_)
}

/// Packs `(base, tone)` into a `u32` search key sorted by base then tone.
pub const fn pack_syllable_key(base: u16, tone: u8) -> u32 {
    ((base as u32) << 3) | ((tone & 0x07) as u32)
}

fn find_char_index(table: &[char], ch: char) -> Option<u8> {
    table
        .iter()
        .position(|&c| c == ch)
        .map(|idx| (idx + 1) as u8)
}

/// Parses a single Zhuyin syllable string (e.g. `"ㄘㄨㄟˋ"`, `"ㄨㄟˊ"`,
/// `"ㄧ"`, `"ㄉㄜ˙"` or `"˙ㄉㄜ"`) into `(base, tone)` with `tone` in `1..=5`.
/// Syllables without an explicit tone mark default to Tone 1.
pub fn parse_zhuyin_str(s: &str) -> Option<(u16, u8)> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut initial = 0u8;
    let mut medial = 0u8;
    let mut final_ = 0u8;
    let mut tone = 0u8;
    for ch in trimmed.chars() {
        if let Some(idx) = find_char_index(&INITIALS, ch) {
            if initial != 0 {
                return None;
            }
            initial = idx;
        } else if let Some(idx) = find_char_index(&MEDIALS, ch) {
            if medial != 0 {
                return None;
            }
            medial = idx;
        } else if let Some(idx) = find_char_index(&FINALS, ch) {
            if final_ != 0 {
                return None;
            }
            final_ = idx;
        } else {
            let parsed_tone = match ch {
                'ˉ' => 1,
                'ˊ' => 2,
                'ˇ' => 3,
                'ˋ' => 4,
                '˙' => 5,
                _ => return None,
            };
            if tone != 0 {
                return None;
            }
            tone = parsed_tone;
        }
    }
    let base = pack_base_syllable(initial, medial, final_);
    if base == 0 || !is_valid_base_syllable(base) {
        return None;
    }
    let final_tone = if tone == 0 { 1 } else { tone };
    Some((base, final_tone))
}

/// Formats `(base, tone)` into standard Bopomofo display text.
/// Tone `0` (in-progress) and Tone `1` carry no tone mark; Tones 2–5 append
/// `ˊ` / `ˇ` / `ˋ` / `˙`.
pub fn format_zhuyin(base: u16, tone: u8) -> String {
    let (initial, medial, final_) = unpack_base_syllable(base);
    let mut out = String::with_capacity(16);
    if initial > 0 && (initial as usize) <= INITIAL_COUNT {
        out.push(INITIALS[initial as usize - 1]);
    }
    if medial > 0 && (medial as usize) <= MEDIAL_COUNT {
        out.push(MEDIALS[medial as usize - 1]);
    }
    if final_ > 0 && (final_ as usize) <= FINAL_COUNT {
        out.push(FINALS[final_ as usize - 1]);
    }
    match tone {
        2 => out.push('ˊ'),
        3 => out.push('ˇ'),
        4 => out.push('ˋ'),
        5 => out.push('˙'),
        _ => {}
    }
    out
}

/// Validates a packed base syllable against Mandarin phonotactics so invalid
/// key combinations (e.g. `ㄅㄩ`, standalone `ㄅ`, `ㄍㄧ`) are rejected cleanly.
pub fn is_valid_base_syllable(base: u16) -> bool {
    let (initial, medial, final_) = unpack_base_syllable(base);
    if initial as usize > INITIAL_COUNT
        || medial as usize > MEDIAL_COUNT
        || final_ as usize > FINAL_COUNT
    {
        return false;
    }
    if initial == 0 && medial == 0 && final_ == 0 {
        return false;
    }
    // Final `ㄦ` (13) only occurs standalone without initial or medial.
    if final_ == 13 {
        return initial == 0 && medial == 0;
    }
    // Bare initial is valid only for `ㄓㄔㄕㄖㄗㄘㄙ` (15..=21).
    if medial == 0 && final_ == 0 {
        return (15..=21).contains(&initial);
    }
    // Palatals `ㄐㄑㄒ` (12..=14) require medial `ㄧ` (1) or `ㄩ` (3).
    if (12..=14).contains(&initial) {
        return medial == 1 || medial == 3;
    }
    // Retroflexes/sibilants `ㄓㄔㄕㄖㄗㄘㄙ` (15..=21) never take `ㄧ` or `ㄩ`.
    if (15..=21).contains(&initial) {
        return medial == 0 || medial == 2;
    }
    // Labials `ㄅㄆㄇㄈ` (1..=4) only take `ㄨ` (2) standalone (`ㄅㄨ`..`ㄈㄨ`).
    if (1..=4).contains(&initial) {
        if medial == 3 {
            return false;
        }
        if medial == 2 {
            return final_ == 0;
        }
        // `ㄈ` (4) does not take medial `ㄧ`.
        if initial == 4 && medial == 1 {
            return false;
        }
        return true;
    }
    // Alveolars `ㄉㄊ` (5..=6) and velars `ㄍㄎㄏ` (9..=11) never take `ㄩ` (3).
    if matches!(initial, 5 | 6 | 9 | 10 | 11) && medial == 3 {
        return false;
    }
    // Velars `ㄍㄎㄏ` (9..=11) never take `ㄧ` (1).
    if (9..=11).contains(&initial) && medial == 1 {
        return false;
    }
    true
}

/// Returns whether `ch` is a CJK Unified Ideograph (BMP main/Ext-A/Compat).
pub fn is_cjk_ideograph(ch: char) -> bool {
    matches!(
        ch,
        '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}' | '\u{F900}'..='\u{FAFF}'
    )
}

/// Extracts the kanji skeleton of a Japanese surface word by keeping CJK
/// ideographs and expanding `々` (`U+3005`) to the immediately preceding kanji.
pub fn kanji_skeleton(surface: &str) -> String {
    let mut out = String::with_capacity(surface.len());
    let mut prev: Option<char> = None;
    for ch in surface.chars() {
        if is_cjk_ideograph(ch) {
            out.push(ch);
            prev = Some(ch);
        } else if ch == '々' {
            if let Some(last) = prev {
                out.push(last);
            }
        }
    }
    out
}
