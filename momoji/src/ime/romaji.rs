use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedResult {
    pub replace_prev_chars: usize,
    pub committed_kana: String,
    pub new_pending: String,
}

impl FeedResult {
    fn simple(committed: impl Into<String>, pending: impl Into<String>) -> Self {
        Self {
            replace_prev_chars: 0,
            committed_kana: committed.into(),
            new_pending: pending.into(),
        }
    }
}

struct RomajiTables {
    syllables: HashMap<&'static str, &'static str>,
    valid_prefixes: HashSet<String>,
}

fn tables() -> &'static RomajiTables {
    static TABLES: OnceLock<RomajiTables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let pairs: &[(&str, &str)] = &[
            // Vowels
            ("a", "あ"),
            ("i", "い"),
            ("u", "う"),
            ("e", "え"),
            ("o", "お"),
            // K / G
            ("ka", "か"),
            ("ki", "き"),
            ("ku", "く"),
            ("ke", "け"),
            ("ko", "こ"),
            ("ca", "か"),
            ("cu", "く"),
            ("co", "こ"),
            ("qu", "く"),
            ("kya", "きゃ"),
            ("kyi", "きぃ"),
            ("kyu", "きゅ"),
            ("kye", "きぇ"),
            ("kyo", "きょ"),
            ("qa", "くぁ"),
            ("qi", "くぃ"),
            ("qe", "くぇ"),
            ("qo", "くぉ"),
            ("kwa", "くぁ"),
            ("ga", "が"),
            ("gi", "ぎ"),
            ("gu", "ぐ"),
            ("ge", "げ"),
            ("go", "ご"),
            ("gya", "ぎゃ"),
            ("gyi", "ぎぃ"),
            ("gyu", "ぎゅ"),
            ("gye", "ぎぇ"),
            ("gyo", "ぎょ"),
            ("gwa", "ぐぁ"),
            ("gwi", "ぐぃ"),
            ("gwu", "ぐぅ"),
            ("gwe", "ぐぇ"),
            ("gwo", "ぐぉ"),
            // S / Z
            ("sa", "さ"),
            ("si", "し"),
            ("shi", "し"),
            ("ci", "し"),
            ("su", "す"),
            ("se", "せ"),
            ("ce", "せ"),
            ("so", "そ"),
            ("sha", "しゃ"),
            ("shu", "しゅ"),
            ("she", "しぇ"),
            ("sho", "しょ"),
            ("sya", "しゃ"),
            ("syi", "しぃ"),
            ("syu", "しゅ"),
            ("sye", "しぇ"),
            ("syo", "しょ"),
            ("swa", "すぁ"),
            ("swi", "すぃ"),
            ("swu", "すぅ"),
            ("swe", "すぇ"),
            ("swo", "すぉ"),
            ("za", "ざ"),
            ("zi", "じ"),
            ("ji", "じ"),
            ("zu", "ず"),
            ("ze", "ぜ"),
            ("zo", "ぞ"),
            ("ja", "じゃ"),
            ("ju", "じゅ"),
            ("je", "じぇ"),
            ("jo", "じょ"),
            ("jya", "じゃ"),
            ("jyi", "じぃ"),
            ("jyu", "じゅ"),
            ("jye", "じぇ"),
            ("jyo", "じょ"),
            ("zya", "じゃ"),
            ("zyi", "じぃ"),
            ("zyu", "じゅ"),
            ("zye", "じぇ"),
            ("zyo", "じょ"),
            // T / D
            ("ta", "た"),
            ("ti", "ち"),
            ("chi", "ち"),
            ("tu", "つ"),
            ("tsu", "つ"),
            ("te", "て"),
            ("to", "と"),
            ("cha", "ちゃ"),
            ("chu", "ちゅ"),
            ("che", "ちぇ"),
            ("cho", "ちょ"),
            ("tya", "ちゃ"),
            ("tyi", "ちぃ"),
            ("tyu", "ちゅ"),
            ("tye", "ちぇ"),
            ("tyo", "ちょ"),
            ("cya", "ちゃ"),
            ("cyi", "ちぃ"),
            ("cyu", "ちゅ"),
            ("cye", "ちぇ"),
            ("cyo", "ちょ"),
            ("tsa", "つぁ"),
            ("tsi", "つぃ"),
            ("tse", "つぇ"),
            ("tso", "つぉ"),
            ("tha", "てゃ"),
            ("thi", "てぃ"),
            ("thu", "てゅ"),
            ("the", "てぇ"),
            ("tho", "てょ"),
            ("twa", "とぁ"),
            ("twi", "とぃ"),
            ("twu", "とぅ"),
            ("twe", "とぇ"),
            ("two", "とぉ"),
            ("da", "だ"),
            ("di", "ぢ"),
            ("du", "づ"),
            ("de", "で"),
            ("do", "ど"),
            ("dya", "ぢゃ"),
            ("dyi", "ぢぃ"),
            ("dyu", "ぢゅ"),
            ("dye", "ぢぇ"),
            ("dyo", "ぢょ"),
            ("dha", "でゃ"),
            ("dhi", "でぃ"),
            ("dhu", "でゅ"),
            ("dhe", "でぇ"),
            ("dho", "でょ"),
            ("dwa", "どぁ"),
            ("dwi", "どぃ"),
            ("dwu", "どぅ"),
            ("dwe", "どぇ"),
            ("dwo", "どぉ"),
            // N
            ("na", "な"),
            ("ni", "に"),
            ("nu", "ぬ"),
            ("ne", "ね"),
            ("no", "の"),
            ("nya", "にゃ"),
            ("nyi", "にぃ"),
            ("nyu", "にゅ"),
            ("nye", "にぇ"),
            ("nyo", "にょ"),
            ("nn", "ん"),
            ("n'", "ん"),
            ("xn", "ん"),
            // H / B / P / F
            ("ha", "は"),
            ("hi", "ひ"),
            ("hu", "ふ"),
            ("fu", "ふ"),
            ("he", "へ"),
            ("ho", "ほ"),
            ("hya", "ひゃ"),
            ("hyi", "ひぃ"),
            ("hyu", "ひゅ"),
            ("hye", "ひぇ"),
            ("hyo", "ひょ"),
            ("fa", "ふぁ"),
            ("fi", "ふぃ"),
            ("fe", "ふぇ"),
            ("fo", "ふぉ"),
            ("fya", "ふゃ"),
            ("fyu", "ふゅ"),
            ("fyo", "ふょ"),
            ("ba", "ば"),
            ("bi", "び"),
            ("bu", "ぶ"),
            ("be", "べ"),
            ("bo", "ぼ"),
            ("bya", "びゃ"),
            ("byi", "びぃ"),
            ("byu", "びゅ"),
            ("bye", "びぇ"),
            ("byo", "びょ"),
            ("pa", "ぱ"),
            ("pi", "ぴ"),
            ("pu", "ぷ"),
            ("pe", "ぺ"),
            ("po", "ぽ"),
            ("pya", "ぴゃ"),
            ("pyi", "ぴぃ"),
            ("pyu", "ぴゅ"),
            ("pye", "ぴぇ"),
            ("pyo", "ぴょ"),
            // M
            ("ma", "ま"),
            ("mi", "み"),
            ("mu", "む"),
            ("me", "め"),
            ("mo", "も"),
            ("mya", "みゃ"),
            ("myi", "みぃ"),
            ("myu", "みゅ"),
            ("mye", "みぇ"),
            ("myo", "みょ"),
            // Y
            ("ya", "や"),
            ("yu", "ゆ"),
            ("ye", "いぇ"),
            ("yo", "よ"),
            // R
            ("ra", "ら"),
            ("ri", "り"),
            ("ru", "る"),
            ("re", "れ"),
            ("ro", "ろ"),
            ("rya", "りゃ"),
            ("ryi", "りぃ"),
            ("ryu", "りゅ"),
            ("rye", "りぇ"),
            ("ryo", "りょ"),
            // W / V
            ("wa", "わ"),
            ("wi", "うぃ"),
            ("we", "うぇ"),
            ("wo", "を"),
            ("wha", "うぁ"),
            ("whi", "うぃ"),
            ("whe", "うぇ"),
            ("who", "うぉ"),
            ("va", "ゔぁ"),
            ("vi", "ゔぃ"),
            ("vu", "ゔ"),
            ("ve", "ゔぇ"),
            ("vo", "ゔぉ"),
            ("vya", "ゔゃ"),
            ("vyu", "ゔゅ"),
            ("vyo", "ゔょ"),
            // Small kana
            ("xa", "ぁ"),
            ("xi", "ぃ"),
            ("xu", "ぅ"),
            ("xe", "ぇ"),
            ("xo", "ぉ"),
            ("la", "ぁ"),
            ("li", "ぃ"),
            ("lu", "ぅ"),
            ("le", "ぇ"),
            ("lo", "ぉ"),
            ("xya", "ゃ"),
            ("xyu", "ゅ"),
            ("xyo", "ょ"),
            ("lya", "ゃ"),
            ("lyu", "ゅ"),
            ("lyo", "ょ"),
            ("xtu", "っ"),
            ("xtsu", "っ"),
            ("ltu", "っ"),
            ("ltsu", "っ"),
            ("xwa", "ゎ"),
            ("lwa", "ゎ"),
            ("xka", "ヵ"),
            ("lka", "ヵ"),
            ("xke", "ヶ"),
            ("lke", "ヶ"),
            ("wyi", "ゐ"),
            ("wye", "ゑ"),
            // z-shortcuts (Mozc / SKK novel symbols)
            ("z[", "『"),
            ("z]", "』"),
            ("z/", "・"),
            ("z.", "…"),
            ("z,", "‥"),
            ("z-", "〜"),
            ("zh", "←"),
            ("zj", "↓"),
            ("zk", "↑"),
            ("zl", "→"),
        ];

        let mut syllables = HashMap::with_capacity(pairs.len() * 2);
        let mut valid_prefixes = HashSet::with_capacity(128);
        for &(k, v) in pairs {
            syllables.insert(k, v);
            for len in 1..k.len() {
                if k.is_char_boundary(len) {
                    valid_prefixes.insert(k[..len].to_string());
                }
            }
        }
        RomajiTables {
            syllables,
            valid_prefixes,
        }
    })
}

fn direct_punctuation(ch: char) -> Option<&'static str> {
    Some(match ch {
        ',' => "、",
        '.' => "。",
        '-' => "ー",
        '[' => "「",
        ']' => "」",
        '{' => "『",
        '}' => "』",
        '/' => "・",
        '!' => "！",
        '?' => "？",
        ':' => "：",
        ';' => "；",
        '~' => "〜",
        '|' => "｜",
        '(' => "（",
        ')' => "）",
        _ => return None,
    })
}

fn is_vowel_or_y(c: char) -> bool {
    matches!(c, 'a' | 'i' | 'u' | 'e' | 'o' | 'y')
}

fn is_sokuon_consonant(c: char) -> bool {
    c.is_ascii_lowercase() && !matches!(c, 'a' | 'i' | 'u' | 'e' | 'o' | 'n')
}

/// Feeds a single typed character into the Romaji + Japanese novel symbol state machine.
pub fn feed(pending: &str, ch: char, preceding_text: &str) -> FeedResult {
    let tbl = tables();
    let lower = ch.to_ascii_lowercase();

    let mut flushed_prefix = String::new();
    let mut active_pending = pending;
    if active_pending == "n" && !is_vowel_or_y(lower) && lower != 'n' && lower != '\'' {
        flushed_prefix.push('ん');
        active_pending = "";
    }

    let mut effective_preceding =
        String::with_capacity(preceding_text.len() + flushed_prefix.len());
    effective_preceding.push_str(preceding_text);
    effective_preceding.push_str(&flushed_prefix);

    if active_pending.is_empty() {
        match ch {
            '-' => {
                if flushed_prefix.is_empty() && effective_preceding.ends_with('ー') {
                    return FeedResult {
                        replace_prev_chars: 1,
                        committed_kana: "――".to_string(),
                        new_pending: String::new(),
                    };
                }
                return FeedResult::simple(format!("{}ー", flushed_prefix), "");
            }
            '.' => {
                if flushed_prefix.is_empty() && effective_preceding.ends_with("。。") {
                    return FeedResult {
                        replace_prev_chars: 2,
                        committed_kana: "……".to_string(),
                        new_pending: String::new(),
                    };
                }
                if flushed_prefix.is_empty() && effective_preceding.ends_with('…') {
                    return FeedResult {
                        replace_prev_chars: 1,
                        committed_kana: "……".to_string(),
                        new_pending: String::new(),
                    };
                }
                return FeedResult::simple(format!("{}。", flushed_prefix), "");
            }
            '<' => {
                if flushed_prefix.is_empty()
                    && (effective_preceding.ends_with('<') || effective_preceding.ends_with('＜'))
                {
                    return FeedResult {
                        replace_prev_chars: 1,
                        committed_kana: "《".to_string(),
                        new_pending: String::new(),
                    };
                }
                return FeedResult::simple(format!("{}＜", flushed_prefix), "");
            }
            '>' => {
                if flushed_prefix.is_empty()
                    && (effective_preceding.ends_with('>') || effective_preceding.ends_with('＞'))
                {
                    return FeedResult {
                        replace_prev_chars: 1,
                        committed_kana: "》".to_string(),
                        new_pending: String::new(),
                    };
                }
                return FeedResult::simple(format!("{}＞", flushed_prefix), "");
            }
            _ => {}
        }
    }

    // 1. Append to active pending Romaji buffer
    let mut candidate = String::with_capacity(active_pending.len() + 1);
    candidate.push_str(active_pending);
    candidate.push(lower);
    if let Some(&hit) = tbl.syllables.get(candidate.as_str()) {
        return FeedResult::simple(format!("{}{}", flushed_prefix, hit), "");
    }
    if tbl.valid_prefixes.contains(&candidate) {
        return FeedResult::simple(flushed_prefix, candidate);
    }

    // 2. Sokuon (促音 'っ'): doubled consonant or "tc" in "matcha"
    if active_pending.len() == 1 {
        let p0 = active_pending.chars().next().unwrap();
        if is_sokuon_consonant(p0) && (p0 == lower || (p0 == 't' && lower == 'c')) {
            let next_pend = lower.to_string();
            return if tbl.valid_prefixes.contains(&next_pend) {
                FeedResult::simple(format!("{}っ", flushed_prefix), next_pend)
            } else {
                FeedResult::simple(format!("{}っ{}", flushed_prefix, next_pend), "")
            };
        }
    }

    // 3. Direct Japanese punctuation
    if let Some(punct) = direct_punctuation(ch) {
        return FeedResult::simple(format!("{}{}{}", flushed_prefix, active_pending, punct), "");
    }

    // 4. Start of fresh Romaji syllable after flushing invalid leftover pending
    let single = lower.to_string();
    if let Some(&vowel_hit) = tbl.syllables.get(single.as_str()) {
        return FeedResult::simple(
            format!("{}{}{}", flushed_prefix, active_pending, vowel_hit),
            "",
        );
    }
    if tbl.valid_prefixes.contains(&single) {
        return FeedResult::simple(format!("{}{}", flushed_prefix, active_pending), single);
    }

    // 5. Pass-through digits / symbols
    FeedResult::simple(format!("{}{}{}", flushed_prefix, active_pending, ch), "")
}

/// Flushes trailing pending Romaji before conversion or commit (`"n"` -> `"ん"`).
pub fn flush_pending(pending: &str) -> String {
    match pending {
        "" => String::new(),
        "n" => "ん".to_string(),
        other => tables()
            .syllables
            .get(other)
            .map(|s| (*s).to_string())
            .unwrap_or_else(|| other.to_string()),
    }
}
