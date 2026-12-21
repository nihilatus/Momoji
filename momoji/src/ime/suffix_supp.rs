use crate::ime::mozc_dict::{DictToken, PosRole};
use crate::ime::user_dict::MOZC_POS_PERSON_SUFFIX;

const SUFFIX_TOKEN_COST: i32 = 3600;

const LITERARY_PERSON_SUFFIXES: &[(&str, &str)] = &[
    ("でんか", "殿下"),
    ("へいか", "陛下"),
    ("かっか", "閣下"),
    ("ししょう", "師匠"),
    ("きょう", "卿"),
    ("ひめ", "姫"),
    ("じょう", "嬢"),
    ("おうじ", "王子"),
    ("おうじょ", "王女"),
    ("だんな", "旦那"),
    ("おやぶん", "親分"),
    ("あねご", "姐御"),
    ("せんぱい", "先輩"),
    ("こうはい", "後輩"),
    ("せんせい", "先生"),
    ("はかせ", "博士"),
    ("たいちょう", "隊長"),
    ("だんちょう", "団長"),
    ("ししょ", "司書"),
];

/// Emits supplementary honorific suffixes (`1999`, `PosRole::Functional`)
/// only at non-initial positions (`start_byte > 0`) so sentence-initial
/// nouns such as `きょう` or `せんせい` are never reclassified as suffixes.
pub(crate) fn lookup_suffix_prefixes(text: &str, start_byte: usize) -> Vec<DictToken> {
    if start_byte == 0 || start_byte >= text.len() || !text.is_char_boundary(start_byte) {
        return Vec::new();
    }
    let tail = &text[start_byte..];
    let mut out = Vec::new();
    for &(yomi, surface) in LITERARY_PERSON_SUFFIXES {
        if tail.starts_with(yomi) {
            out.push(DictToken {
                yomi: yomi.to_string(),
                surface: surface.to_string(),
                lid: MOZC_POS_PERSON_SUFFIX,
                rid: MOZC_POS_PERSON_SUFFIX,
                cost: SUFFIX_TOKEN_COST,
                role: PosRole::Functional,
                comment: None,
            });
        }
    }
    out
}
