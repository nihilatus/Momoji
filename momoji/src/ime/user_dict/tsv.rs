use super::{
    UserDictionaryStore, UserWordEntry, MOZC_POS_ADVERB, MOZC_POS_GENERAL_NOUN,
    MOZC_POS_INTERJECTION, MOZC_POS_NA_ADJECTIVE, MOZC_POS_ORGANIZATION, MOZC_POS_PERSON_NAME,
    MOZC_POS_PERSON_SUFFIX, MOZC_POS_PLACE_NAME, MOZC_POS_PROPER_NOUN, MOZC_POS_SAHEN_NOUN,
    USER_DICT_DEFAULT_COST,
};
use crate::ime::mozc_dict::{DictToken, PosRole};
use std::borrow::Cow;

pub const DEFAULT_USER_DICT_TEMPLATE: &str = "\
# Momoji ユーザー辞書 (Mozc / MS-IME 互換 UTF-8 TSV)
# 形式: 読み<TAB>単語<TAB>品詞(省略可)<TAB>コメント(省略可)
# 対応品詞: 名詞(既定), 人名, サ変名詞, 固有名詞, 地名, 組織, 形容動詞, 副詞, 感動詞, 接尾人名
# コメント欄は底欄の選字バー上に用法短註として表示されます。
# 例:
# あおい\t葵\t人名\t主人公・姉
# まどうしょ\t魔導書\t名詞\t禁書目録の原典
# でんか\t殿下\t接尾人名\t敬称
";

/// Zero-allocation normalization for the hot lookup paths: trims `raw` and
/// only allocates when it actually contains Katakana needing conversion.
/// Readings that are already Hiragana (the common case) borrow untouched.
pub(super) fn normalize_reading_cow(raw: &str) -> Cow<'_, str> {
    let trimmed = raw.trim();
    if !trimmed
        .chars()
        .any(|ch| ('\u{30A1}'..='\u{30F6}').contains(&ch))
    {
        return Cow::Borrowed(trimmed);
    }
    Cow::Owned(
        trimmed
            .chars()
            .map(|ch| {
                if ('\u{30A1}'..='\u{30F6}').contains(&ch) {
                    char::from_u32(ch as u32 - 0x60).unwrap_or(ch)
                } else {
                    ch
                }
            })
            .collect(),
    )
}

pub fn normalize_reading_to_hiragana(raw: &str) -> String {
    normalize_reading_cow(raw).into_owned()
}

impl UserDictionaryStore {
    pub fn lookup_user_exact(&self, yomi: &str) -> Vec<DictToken> {
        self.user_words_by_yomi
            .get(yomi)
            .map(|list| list.iter().map(to_dict_token).collect())
            .unwrap_or_default()
    }

    pub fn lookup_user_prefixes(
        &self,
        text: &str,
        start_byte: usize,
        max_chars: usize,
    ) -> Vec<DictToken> {
        let limit = max_chars.min(self.max_user_yomi_chars);
        if self.user_words_by_yomi.is_empty()
            || limit == 0
            || start_byte >= text.len()
            || !text.is_char_boundary(start_byte)
        {
            return Vec::new();
        }
        let tail = &text[start_byte..];
        let mut out = Vec::new();
        let mut count = 0usize;
        for (rel_idx, ch) in tail.char_indices() {
            count += 1;
            if count > limit {
                break;
            }
            let sub = &tail[..rel_idx + ch.len_utf8()];
            if let Some(entries) = self.user_words_by_yomi.get(sub) {
                for e in entries {
                    out.push(to_dict_token(e));
                }
            }
        }
        out
    }

    pub fn custom_comment_for(&self, yomi: &str, surface: &str) -> Option<String> {
        self.user_words_by_yomi.get(yomi).and_then(|entries| {
            entries.iter().find_map(|e| {
                if e.surface == surface {
                    e.comment.clone().filter(|c| !c.trim().is_empty())
                } else {
                    None
                }
            })
        })
    }

    pub fn import_user_tsv(&mut self, tsv_content: &str, replace_existing: bool) -> usize {
        if replace_existing {
            self.user_words_by_yomi.clear();
            self.total_user_words = 0;
            self.max_user_yomi_chars = 0;
        }
        let mut imported = 0usize;
        for raw_line in tsv_content.lines() {
            let line = raw_line.trim().trim_start_matches('\u{FEFF}');
            if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
                continue;
            }
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() < 2 {
                continue;
            }
            let yomi = normalize_reading_to_hiragana(cols[0]);
            let surface = cols[1].trim().to_string();
            if yomi.is_empty() || surface.is_empty() {
                continue;
            }
            self.max_user_yomi_chars = self.max_user_yomi_chars.max(yomi.chars().count());
            let pos_label = cols
                .get(2)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or("名詞")
                .to_string();
            let comment = cols
                .get(3)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());

            let list = self.user_words_by_yomi.entry(yomi.clone()).or_default();
            if let Some(existing) = list.iter_mut().find(|e| e.surface == surface) {
                existing.pos_label = pos_label;
                if comment.is_some() {
                    existing.comment = comment;
                }
            } else {
                list.push(UserWordEntry {
                    yomi,
                    surface,
                    pos_label,
                    comment,
                });
                self.total_user_words += 1;
                imported += 1;
            }
        }
        imported
    }
}

fn to_dict_token(entry: &UserWordEntry) -> DictToken {
    let (pos_id, role) = match entry.pos_label.as_str() {
        "人名" => (MOZC_POS_PERSON_NAME, PosRole::Content),
        "サ変名詞" => (MOZC_POS_SAHEN_NOUN, PosRole::Content),
        "固有名詞" => (MOZC_POS_PROPER_NOUN, PosRole::Content),
        "地名" => (MOZC_POS_PLACE_NAME, PosRole::Content),
        "組織" => (MOZC_POS_ORGANIZATION, PosRole::Content),
        "形容動詞" => (MOZC_POS_NA_ADJECTIVE, PosRole::Content),
        "副詞" => (MOZC_POS_ADVERB, PosRole::Content),
        "感動詞" => (MOZC_POS_INTERJECTION, PosRole::Content),
        "接尾人名" => (MOZC_POS_PERSON_SUFFIX, PosRole::Functional),
        _ => (MOZC_POS_GENERAL_NOUN, PosRole::Content),
    };
    DictToken {
        yomi: entry.yomi.clone(),
        surface: entry.surface.clone(),
        lid: pos_id,
        rid: pos_id,
        cost: USER_DICT_DEFAULT_COST,
        role,
        comment: entry.comment.clone(),
    }
}
