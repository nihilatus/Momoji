use crate::ime::mozc_dict::{DictToken, PosRole};
use crate::ime::user_dict::{MOZC_POS_NUMBER_ARABIC, MOZC_POS_NUMBER_KANJI};

const MAX_DIGITS: usize = 12;
const MAX_NUMBER: u64 = 999_999_999_999;

const DIGIT_ARABIC_COST: i32 = 2000;
const DIGIT_POS_KANJI_COST: i32 = 2150;
const DIGIT_READING_KANJI_COST: i32 = 2250;
const DIGIT_FULLWIDTH_COST: i32 = 2400;
const KANA_NUMBER_LATTICE_COST: i32 = 4800;
const KANA_NUMBER_ARABIC_COST: i32 = 4850;
const KANA_NUMBER_POS_KANJI_COST: i32 = 4900;
const KANA_NUMBER_FULLWIDTH_COST: i32 = 4950;

/// Converts ASCII digits `'0'..='9'` to full-width `'０'..='９'`.
pub(crate) fn digits_to_fullwidth(digits: &str) -> String {
    digits
        .chars()
        .map(|ch| {
            if ch.is_ascii_digit() {
                char::from_u32(ch as u32 + 0xFEE0).unwrap_or(ch)
            } else {
                ch
            }
        })
        .collect()
}

/// Converts ASCII digits to positional kanji (`"2026"` -> `"二〇二六"`),
/// which works cleanly in vertical Japanese typesetting.
pub(crate) fn digits_to_positional_kanji(digits: &str) -> String {
    const MAP: [char; 10] = ['〇', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
    digits
        .bytes()
        .filter_map(|b| {
            if b.is_ascii_digit() {
                Some(MAP[(b - b'0') as usize])
            } else {
                None
            }
        })
        .collect()
}

fn format_under_10000(mut n: u64) -> String {
    const DIGITS: [char; 10] = ['〇', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
    const UNITS: &[(u64, char)] = &[(1000, '千'), (100, '百'), (10, '十')];
    let mut out = String::new();
    for &(unit, ch) in UNITS {
        let d = n / unit;
        if d > 0 {
            if d > 1 {
                out.push(DIGITS[d as usize]);
            }
            out.push(ch);
            n %= unit;
        }
    }
    if n > 0 {
        out.push(DIGITS[n as usize]);
    }
    out
}

/// Formats an integer into standard Japanese place-value kanji
/// (`2026` -> `"二千二十六"`, `12000` -> `"一万二千"`, `0` -> `"零"`).
pub(crate) fn number_to_kanji_reading(mut n: u64) -> String {
    if n == 0 {
        return "零".to_string();
    }
    let mut out = String::new();
    let oku = n / 100_000_000;
    if oku > 0 {
        out.push_str(&format_under_10000(oku));
        out.push('億');
        n %= 100_000_000;
    }
    let man = n / 10_000;
    if man > 0 {
        out.push_str(&format_under_10000(man));
        out.push('万');
        n %= 10_000;
    }
    if n > 0 {
        out.push_str(&format_under_10000(n));
    }
    out
}

/// Emits lattice tokens for an ASCII digit run starting at `start_byte`
/// using real Mozc `名詞,数` POS IDs (`2044` Arabic, `2046` Kanji) so
/// prefixes (`第`) and counters (`章`, `年`, `人`) connect natively.
///
/// This is used for digits typed inside an existing `PreEdit`, such as
/// `だい2しょう`. In `Idle`, number keys intentionally commit ASCII digits
/// directly; they do not enter romaji pre-edit or call this rewriter.
pub(crate) fn digit_run_tokens(text: &str, start_byte: usize) -> Vec<DictToken> {
    if start_byte >= text.len() || !text.is_char_boundary(start_byte) {
        return Vec::new();
    }
    if start_byte > 0 && text[..start_byte].ends_with(|c: char| c.is_ascii_digit()) {
        return Vec::new();
    }
    let tail = &text[start_byte..];
    let digit_len = tail.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_len == 0 || digit_len > MAX_DIGITS {
        return Vec::new();
    }
    let digits = &tail[..digit_len];
    let pos_kanji = digits_to_positional_kanji(digits);
    let full = digits_to_fullwidth(digits);

    let mut out = Vec::with_capacity(4);
    out.push(DictToken {
        yomi: digits.to_string(),
        surface: digits.to_string(),
        lid: MOZC_POS_NUMBER_ARABIC,
        rid: MOZC_POS_NUMBER_ARABIC,
        cost: DIGIT_ARABIC_COST,
        role: PosRole::Content,
        comment: None,
    });
    out.push(DictToken {
        yomi: digits.to_string(),
        surface: pos_kanji.clone(),
        lid: MOZC_POS_NUMBER_KANJI,
        rid: MOZC_POS_NUMBER_KANJI,
        cost: DIGIT_POS_KANJI_COST,
        role: PosRole::Content,
        comment: None,
    });
    if let Ok(n) = digits.parse::<u64>() {
        let reading_kanji = number_to_kanji_reading(n);
        if reading_kanji != pos_kanji {
            out.push(DictToken {
                yomi: digits.to_string(),
                surface: reading_kanji,
                lid: MOZC_POS_NUMBER_KANJI,
                rid: MOZC_POS_NUMBER_KANJI,
                cost: DIGIT_READING_KANJI_COST,
                role: PosRole::Content,
                comment: None,
            });
        }
    }
    out.push(DictToken {
        yomi: digits.to_string(),
        surface: full,
        lid: MOZC_POS_NUMBER_ARABIC,
        rid: MOZC_POS_NUMBER_ARABIC,
        cost: DIGIT_FULLWIDTH_COST,
        role: PosRole::Content,
        comment: None,
    });
    out
}

fn match_unit(s: &str, strict_lattice: bool) -> Option<(u64, usize)> {
    const UNITS: &[(&str, u64)] = &[
        ("きゅう", 9),
        ("しち", 7),
        ("はち", 8),
        ("ひゃく", 100), // not a unit; handled separately
        ("よん", 4),
        ("ろく", 6),
        ("いち", 1),
        ("なな", 7),
        ("さん", 3),
        ("ご", 5),
        ("に", 2),
        ("し", 4),
        ("く", 9),
    ];
    for &(prefix, val) in UNITS {
        if strict_lattice && matches!(prefix, "し" | "く") {
            continue;
        }
        if val < 10 && s.starts_with(prefix) {
            return Some((val, prefix.len()));
        }
    }
    None
}

fn parse_small_section(s: &str, strict_lattice: bool) -> Option<u64> {
    if s.is_empty() {
        return None;
    }
    let mut rest = s;
    let mut total = 0u64;
    let mut max_rank = 4u8; // 3=thousand, 2=hundred, 1=ten, 0=unit

    while !rest.is_empty() {
        // Handle euphonic thousand/hundred/ten forms directly first.
        if let Some(after) = rest.strip_prefix("さんぜん") {
            if max_rank <= 3 {
                return None;
            }
            total += 3000;
            max_rank = 3;
            rest = after;
            continue;
        }
        if let Some(after) = rest.strip_prefix("はっせん") {
            if max_rank <= 3 {
                return None;
            }
            total += 8000;
            max_rank = 3;
            rest = after;
            continue;
        }
        if let Some(after) = rest.strip_prefix("いっせん") {
            if max_rank <= 3 {
                return None;
            }
            total += 1000;
            max_rank = 3;
            rest = after;
            continue;
        }
        if let Some(after) = rest.strip_prefix("さんびゃく") {
            if max_rank <= 2 {
                return None;
            }
            total += 300;
            max_rank = 2;
            rest = after;
            continue;
        }
        if let Some(after) = rest.strip_prefix("ろっぴゃく") {
            if max_rank <= 2 {
                return None;
            }
            total += 600;
            max_rank = 2;
            rest = after;
            continue;
        }
        if let Some(after) = rest.strip_prefix("はっぴゃく") {
            if max_rank <= 2 {
                return None;
            }
            total += 800;
            max_rank = 2;
            rest = after;
            continue;
        }
        if let Some(after) = rest.strip_prefix("せん") {
            if max_rank <= 3 {
                return None;
            }
            total += 1000;
            max_rank = 3;
            rest = after;
            continue;
        }
        if let Some(after) = rest.strip_prefix("ひゃく") {
            if max_rank <= 2 {
                return None;
            }
            total += 100;
            max_rank = 2;
            rest = after;
            continue;
        }
        if let Some(after) = rest.strip_prefix("じゅう") {
            if max_rank <= 1 {
                return None;
            }
            total += 10;
            max_rank = 1;
            rest = after;
            continue;
        }

        let (digit, used) = match_unit(rest, strict_lattice)?;
        let multiplier = &rest[..used];
        let after_digit = &rest[used..];
        if let Some(after_mul) = after_digit.strip_prefix("せん") {
            if max_rank <= 3
                || digit == 1
                || digit == 3
                || digit == 8
                || matches!(multiplier, "し" | "く")
            {
                return None;
            }
            total += digit * 1000;
            max_rank = 3;
            rest = after_mul;
        } else if let Some(after_mul) = after_digit.strip_prefix("ひゃく") {
            if max_rank <= 2
                || digit == 1
                || digit == 3
                || digit == 6
                || digit == 8
                || matches!(multiplier, "し" | "く")
            {
                return None;
            }
            total += digit * 100;
            max_rank = 2;
            rest = after_mul;
        } else if let Some(after_mul) = after_digit.strip_prefix("じゅう") {
            if max_rank <= 1 || digit == 1 {
                return None;
            }
            total += digit * 10;
            max_rank = 1;
            rest = after_mul;
        } else {
            if max_rank == 0 || !after_digit.is_empty() {
                return None;
            }
            total += digit;
            max_rank = 0;
            rest = after_digit;
        }
    }

    (total > 0).then_some(total)
}

/// Parses standard Japanese kana numeral readings (`0..=999_999_999_999`).
pub(crate) fn parse_kana_number(yomi: &str) -> Option<u64> {
    parse_kana_number_impl(yomi, false)
}

/// Parses a kana numeral for lattice injection with conservative digit forms.
/// Non-standard `し` (4) and `く` (9) in ones/tens are rejected at unit-match
/// time so words such as `戦士`, `重視`, and `始終` cannot become fake numerals,
/// while standard `しち` (7), `ひゃく`/`びゃく`/`ぴゃく` (100s), and `おく` (10^8) remain valid.
pub(crate) fn parse_kana_number_for_lattice(yomi: &str) -> Option<u64> {
    parse_kana_number_impl(yomi, true)
}

fn parse_kana_number_impl(yomi: &str, strict_lattice: bool) -> Option<u64> {
    if yomi.is_empty() {
        return None;
    }
    if yomi == "ぜろ" || yomi == "れい" {
        return Some(0);
    }

    let mut rest = yomi;
    let mut total = 0u64;

    if let Some(pos) = rest.find("おく") {
        let head = &rest[..pos];
        let val = if head.is_empty() {
            return None;
        } else {
            parse_small_section(head, strict_lattice)?
        };
        if val >= 10_000 {
            return None;
        }
        total = total.checked_add(val.checked_mul(100_000_000)?)?;
        rest = &rest[pos + "おく".len()..];
    }

    if let Some(pos) = rest.find("まん") {
        let head = &rest[..pos];
        let val = if head.is_empty() {
            return None;
        } else {
            parse_small_section(head, strict_lattice)?
        };
        if val >= 10_000 {
            return None;
        }
        total = total.checked_add(val.checked_mul(10_000)?)?;
        rest = &rest[pos + "まん".len()..];
    }

    if !rest.is_empty() {
        total = total.checked_add(parse_small_section(rest, strict_lattice)?)?;
    }

    (total > 0 && total <= MAX_NUMBER).then_some(total)
}

/// Emits a single compound kanji numeral token (`n >= 10`) starting at
/// `start_byte` so sentence-level Viterbi keeps readings like
/// `にせんにじゅうろく` together as one bunsetsu (`二千二十六`) instead of
/// splitting `六` into a separate clause.
pub(crate) fn kana_number_prefix_tokens(
    text: &str,
    start_byte: usize,
    multi_format: bool,
) -> Vec<DictToken> {
    if start_byte >= text.len() || !text.is_char_boundary(start_byte) {
        return Vec::new();
    }
    let tail = &text[start_byte..];
    // Fast bail: only start on a valid numeral prefix character.
    let Some(first) = tail.chars().next() else {
        return Vec::new();
    };
    if !matches!(
        first,
        'い' | 'に'
            | 'さ'
            | 'よ'
            | 'し'
            | 'ご'
            | 'ろ'
            | 'な'
            | 'は'
            | 'き'
            | 'く'
            | 'じ'
            | 'ひ'
            | 'せ'
    ) {
        return Vec::new();
    }
    let mut best: Option<(usize, u64)> = None;
    let mut char_count = 0usize;
    for (rel_idx, ch) in tail.char_indices() {
        char_count += 1;
        if char_count > 24 {
            break;
        }
        let end = rel_idx + ch.len_utf8();
        let sub = &tail[..end];
        if let Some(n) = parse_kana_number_for_lattice(sub) {
            if n >= 10 {
                best = Some((end, n));
            }
        }
    }
    let Some((end, n)) = best else {
        return Vec::new();
    };
    let yomi = &tail[..end];
    if matches!(yomi, "じゅう" | "ひゃく" | "せん") {
        return Vec::new();
    }
    // Do not stop just before a non-standard し/く digit and thereby turn
    // せんし/じゅうし/しじゅう into a shorter misleading numeric token.
    // Common post-number particles and fiction counters remain allowed.
    let remainder = &tail[end..];
    if n.is_multiple_of(10)
        && remainder.starts_with(['し', 'く'])
        && !remainder.starts_with("くらい")
        && !remainder.starts_with("しか")
        && !remainder.starts_with("しゃ")
        && !remainder.starts_with("しゅ")
        && !remainder.starts_with("しょ")
        && !remainder.starts_with("くみ")
    {
        return Vec::new();
    }
    let reading_kanji = number_to_kanji_reading(n);
    if !multi_format {
        return vec![DictToken {
            yomi: yomi.to_string(),
            surface: reading_kanji,
            lid: MOZC_POS_NUMBER_KANJI,
            rid: MOZC_POS_NUMBER_KANJI,
            cost: KANA_NUMBER_LATTICE_COST,
            role: PosRole::Content,
            comment: None,
        }];
    }
    let arabic = n.to_string();
    let pos_kanji = digits_to_positional_kanji(&arabic);
    let fullwidth = digits_to_fullwidth(&arabic);
    // Keep all 4 kana-numeral variants on MOZC_POS_NUMBER_KANJI (2046) so
    // `momoji_conn.bin`'s cheaper BOS/particle transitions for 2044 cannot let
    // Arabic digits outrank `reading_kanji` despite the +50 cost step.
    let candidates = [
        (reading_kanji, KANA_NUMBER_LATTICE_COST),
        (arabic, KANA_NUMBER_ARABIC_COST),
        (pos_kanji, KANA_NUMBER_POS_KANJI_COST),
        (fullwidth, KANA_NUMBER_FULLWIDTH_COST),
    ];
    let mut out = Vec::with_capacity(4);
    for (surface, cost) in candidates {
        if !out.iter().any(|tok: &DictToken| tok.surface == surface) {
            out.push(DictToken {
                yomi: yomi.to_string(),
                surface,
                lid: MOZC_POS_NUMBER_KANJI,
                rid: MOZC_POS_NUMBER_KANJI,
                cost,
                role: PosRole::Content,
                comment: None,
            });
        }
    }
    out
}

/// Generates vertical-friendly numeric candidates for a kana numeral clause.
pub(crate) fn kana_number_candidates(clause_yomi: &str) -> Vec<(String, i32, usize)> {
    let Some(n) = parse_kana_number(clause_yomi) else {
        return Vec::new();
    };
    let arabic = n.to_string();
    let pos_kanji = digits_to_positional_kanji(&arabic);
    let reading_kanji = number_to_kanji_reading(n);
    let fullwidth = digits_to_fullwidth(&arabic);

    let is_strict_compound = parse_kana_number_for_lattice(clause_yomi).is_some_and(|v| v >= 10)
        && !matches!(clause_yomi, "じゅう" | "ひゃく" | "せん");
    let scores = if is_strict_compound {
        [3600, 3650, 3700, 3800]
    } else {
        [14_000, 14_100, 14_200, 14_300]
    };

    let candidates = [
        (reading_kanji, scores[0], MOZC_POS_NUMBER_KANJI),
        (pos_kanji, scores[1], MOZC_POS_NUMBER_KANJI),
        (arabic, scores[2], MOZC_POS_NUMBER_ARABIC),
        (fullwidth, scores[3], MOZC_POS_NUMBER_ARABIC),
    ];

    let mut out = Vec::with_capacity(4);
    for (surf, score, pos_id) in candidates {
        if !out
            .iter()
            .any(|(s, _, _): &(String, i32, usize)| s == &surf)
        {
            out.push((surf, score, pos_id));
        }
    }
    out
}
