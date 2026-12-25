mod data_core;
mod data_literary;

use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq)]
enum StemConjugation {
    Godan,
    Ichidan,
}

struct StemRule {
    yomi_stem: String,
    okurigana_stem: String,
    okurigana_tail: char,
    conjugation: StemConjugation,
    note: &'static str,
}

struct HomophoneDb {
    // Keyed by `yomi`; each bucket lists `(surface, note)` pairs so a
    // lookup never formats a temporary `yomi\tsurface` key string.
    exact: HashMap<&'static str, Vec<(&'static str, &'static str)>>,
    stem_by_kanji: HashMap<String, Vec<StemRule>>,
}

fn is_hiragana(ch: char) -> bool {
    ('\u{3041}'..='\u{3096}').contains(&ch)
}

fn find_trailing_hiragana_start(s: &str) -> usize {
    let mut idx = s.len();
    for (byte_idx, ch) in s.char_indices().rev() {
        if is_hiragana(ch) {
            idx = byte_idx;
        } else {
            break;
        }
    }
    idx
}

fn is_i_or_e_dan(ch: char) -> bool {
    matches!(
        ch,
        'い' | 'き'
            | 'ぎ'
            | 'し'
            | 'じ'
            | 'ち'
            | 'ぢ'
            | 'に'
            | 'ひ'
            | 'び'
            | 'ぴ'
            | 'み'
            | 'り'
            | 'ゐ'
            | 'え'
            | 'け'
            | 'げ'
            | 'せ'
            | 'ぜ'
            | 'て'
            | 'で'
            | 'ね'
            | 'へ'
            | 'べ'
            | 'ぺ'
            | 'め'
            | 'れ'
            | 'ゑ'
    )
}

fn godan_inflection_matches(tail: char, inflection_head: char) -> bool {
    match tail {
        'う' => matches!(inflection_head, 'う' | 'い' | 'わ' | 'え' | 'お' | 'っ'),
        'く' | 'ぐ' => matches!(
            inflection_head,
            'く' | 'き' | 'か' | 'け' | 'こ' | 'い' | 'ぐ' | 'ぎ' | 'が' | 'げ' | 'ご'
        ),
        'す' => matches!(inflection_head, 'す' | 'し' | 'さ' | 'せ' | 'そ'),
        'つ' => matches!(inflection_head, 'つ' | 'ち' | 'た' | 'て' | 'と' | 'っ'),
        'ぬ' => matches!(inflection_head, 'ぬ' | 'に' | 'な' | 'ね' | 'の' | 'ん'),
        'ぶ' => matches!(inflection_head, 'ぶ' | 'び' | 'ば' | 'べ' | 'ぼ' | 'ん'),
        'む' => matches!(inflection_head, 'む' | 'み' | 'ま' | 'め' | 'も' | 'ん'),
        'る' => matches!(
            inflection_head,
            'る' | 'り' | 'ら' | 'れ' | 'ろ' | 'っ' | 'た' | 'て'
        ),
        _ => false,
    }
}

/// Iterates every static `(yomi, surface, note)` entry in deterministic order.
pub fn static_homophone_entries() -> impl Iterator<Item = (&'static str, &'static str, &'static str)>
{
    data_core::CORE_ENTRIES
        .iter()
        .chain(data_literary::LITERARY_ENTRIES.iter())
        .copied()
}

fn db() -> &'static HomophoneDb {
    static DB: OnceLock<HomophoneDb> = OnceLock::new();
    DB.get_or_init(|| {
        let mut exact: HashMap<&'static str, Vec<(&'static str, &'static str)>> =
            HashMap::with_capacity(512);
        let mut stem_by_kanji: HashMap<String, Vec<StemRule>> = HashMap::with_capacity(256);

        let mut add = |yomi: &'static str, surface: &'static str, note: &'static str| {
            exact.entry(yomi).or_default().push((surface, note));

            let y_chars: Vec<char> = yomi.chars().collect();
            let s_chars: Vec<char> = surface.chars().collect();
            let mut yi = y_chars.len();
            let mut si = s_chars.len();
            while yi > 0
                && si > 0
                && y_chars[yi - 1] == s_chars[si - 1]
                && is_hiragana(s_chars[si - 1])
            {
                yi -= 1;
                si -= 1;
            }
            if yi > 0 && si > 0 && si < s_chars.len() {
                let kanji_stem: String = s_chars[..si].iter().collect();
                if !kanji_stem.chars().any(is_hiragana) {
                    let yomi_stem: String = y_chars[..yi].iter().collect();
                    let okurigana = &s_chars[si..];
                    let okurigana_tail = *okurigana.last().expect("non-empty trailing okurigana");
                    let okurigana_stem: String = okurigana[..okurigana.len() - 1].iter().collect();
                    let conjugation = if okurigana.len() >= 2
                        && okurigana_tail == 'る'
                        && is_i_or_e_dan(okurigana[okurigana.len() - 2])
                    {
                        StemConjugation::Ichidan
                    } else {
                        StemConjugation::Godan
                    };
                    stem_by_kanji.entry(kanji_stem).or_default().push(StemRule {
                        yomi_stem,
                        okurigana_stem,
                        okurigana_tail,
                        conjugation,
                        note,
                    });
                }
            }
        };

        for (yomi, surface, note) in static_homophone_entries() {
            add(yomi, surface, note);
        }

        HomophoneDb {
            exact,
            stem_by_kanji,
        }
    })
}

pub fn lookup_homophone_note(yomi: &str, surface: &str) -> Option<String> {
    if yomi.is_empty() || surface.is_empty() {
        return None;
    }

    let d = db();
    if let Some(entries) = d.exact.get(yomi) {
        if let Some(&(_, note)) = entries.iter().find(|&&(s, _)| s == surface) {
            return Some(note.to_string());
        }
    }

    let okurigana_start = find_trailing_hiragana_start(surface);
    if okurigana_start == 0 || okurigana_start >= surface.len() {
        return None;
    }
    let kanji_stem = &surface[..okurigana_start];
    let inflected_okurigana = &surface[okurigana_start..];
    if let Some(rules) = d.stem_by_kanji.get(kanji_stem) {
        let mut best_match: Option<(usize, &StemRule)> = None;
        let mut sole_prefix_rule = None;
        let mut prefix_rule_count = 0usize;
        for rule in rules {
            if !yomi.starts_with(&rule.yomi_stem) || yomi.len() == rule.yomi_stem.len() {
                continue;
            }
            prefix_rule_count += 1;
            sole_prefix_rule = Some(rule);
            let Some(rest) = inflected_okurigana.strip_prefix(&rule.okurigana_stem) else {
                continue;
            };
            let conjugation_matches = match rule.conjugation {
                StemConjugation::Ichidan => {
                    !rule.okurigana_stem.is_empty() || rest.chars().next().is_some()
                }
                StemConjugation::Godan => rest
                    .chars()
                    .next()
                    .is_some_and(|ch| godan_inflection_matches(rule.okurigana_tail, ch)),
            };
            if conjugation_matches {
                let stem_len = rule.okurigana_stem.len();
                if best_match.is_none_or(|(best_len, _)| stem_len > best_len) {
                    best_match = Some((stem_len, rule));
                }
            }
        }
        if let Some((_, rule)) = best_match {
            return Some(rule.note.to_string());
        }
        // Preserve inflected notes for an unambiguous single stem even when its
        // euphonic form no longer shares the dictionary okurigana head.
        if prefix_rule_count == 1 {
            return sole_prefix_rule.map(|rule| rule.note.to_string());
        }
    }
    None
}

pub fn lookup_homophone_note_with_comment(
    yomi: &str,
    surface: &str,
    custom_comment: Option<&str>,
) -> Option<String> {
    if let Some(c) = custom_comment {
        let trimmed = c.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    lookup_homophone_note(yomi, surface)
}

#[cfg(test)]
mod tests;
