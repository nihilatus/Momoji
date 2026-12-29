//! Publication-aligned (JIS X 4051 / JLREQ) auto-furigana formatter.
//!
//! Converts a structured [`CommittedConversion`] produced by the IME into
//! explicit `｜base《reading》` spans attached strictly to Kanji segments,
//! leaving okurigana, katakana, alphanumerics, punctuation, and ambiguous
//! internal-kana single morphemes untouched.

use crate::app::ruby_utils::{MAX_RUBY_BASE_GRAPHEMES, MAX_RUBY_READING_GRAPHEMES};
use crate::ime::{CommittedClause, CommittedConversion};
use crate::writer::cjk_rules::grapheme_count;
use crate::writer::inline_text::{contains_ruby_forbidden_char, format_ruby_span};
use unicode_segmentation::UnicodeSegmentation;

/// Maximum total Kanji-group graphemes allowed when merging adjacent pure-Kanji
/// Ruby runs within a single bunsetsu clause (prevents oversized unbreakable
/// group ruby on long compound nouns).
const MAX_AUTO_RUBY_MERGE_KANJI_GRAPHEMES: usize = 4;
const _: () = assert!(MAX_AUTO_RUBY_MERGE_KANJI_GRAPHEMES <= MAX_RUBY_BASE_GRAPHEMES);

#[derive(Debug, Clone, PartialEq, Eq)]
enum AutoRubyPiece {
    Plain(String),
    Ruby { base: String, reading: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ClusterKind {
    CoreKanji,
    ZeroMark,
    SmallKe,
    BigKe,
    Kana(String),
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum AlignToken {
    Kanji { text: String, cluster_count: usize },
    Kana { text: String, hira: String },
}

/// Formats an IME [`CommittedConversion`] with explicit Ruby spans according
/// to Japanese publishing rules.
pub(in crate::app) fn format_auto_ruby_conversion(conv: &CommittedConversion) -> String {
    let mut out = String::with_capacity(conv.surface.len() * 2);
    for clause in &conv.clauses {
        out.push_str(&format_clause(clause));
    }
    out
}

fn format_clause(clause: &CommittedClause) -> String {
    let mut pieces = Vec::new();
    for morpheme in &clause.morphemes {
        pieces.extend(split_morpheme_to_pieces(
            &morpheme.surface,
            &morpheme.reading,
        ));
    }
    let merged = merge_short_adjacent_ruby_runs(pieces);
    let mut out = String::with_capacity(clause.surface.len() * 2);
    for piece in merged {
        match piece {
            AutoRubyPiece::Plain(text) => out.push_str(&text),
            AutoRubyPiece::Ruby { base, reading } => {
                if let Some(span) = format_ruby_span(&base, &reading) {
                    out.push_str(&span);
                } else {
                    out.push_str(&base);
                }
            }
        }
    }
    out
}

fn merge_short_adjacent_ruby_runs(pieces: Vec<AutoRubyPiece>) -> Vec<AutoRubyPiece> {
    let mut out = Vec::with_capacity(pieces.len());
    let mut iter = pieces.into_iter().peekable();
    while let Some(piece) = iter.next() {
        match piece {
            AutoRubyPiece::Plain(s) => out.push(AutoRubyPiece::Plain(s)),
            first @ AutoRubyPiece::Ruby { .. } => {
                let mut run = vec![first];
                while matches!(iter.peek(), Some(AutoRubyPiece::Ruby { .. })) {
                    run.push(iter.next().expect("peeked Ruby piece"));
                }
                if run.len() >= 2 {
                    let total_base: usize = run
                        .iter()
                        .map(|p| match p {
                            AutoRubyPiece::Ruby { base, .. } => grapheme_count(base),
                            AutoRubyPiece::Plain(_) => 0,
                        })
                        .sum();
                    let total_reading: usize = run
                        .iter()
                        .map(|p| match p {
                            AutoRubyPiece::Ruby { reading, .. } => grapheme_count(reading),
                            AutoRubyPiece::Plain(_) => 0,
                        })
                        .sum();
                    if total_base <= MAX_AUTO_RUBY_MERGE_KANJI_GRAPHEMES
                        && total_reading <= MAX_RUBY_READING_GRAPHEMES
                    {
                        let mut base = String::new();
                        let mut reading = String::new();
                        for p in run {
                            if let AutoRubyPiece::Ruby {
                                base: b,
                                reading: r,
                            } = p
                            {
                                base.push_str(&b);
                                reading.push_str(&r);
                            }
                        }
                        out.push(AutoRubyPiece::Ruby { base, reading });
                        continue;
                    }
                }
                out.extend(run);
            }
        }
    }
    out
}

fn is_core_kanji_char(ch: char) -> bool {
    let cp = ch as u32;
    (0x4E00..=0x9FFF).contains(&cp)
        || (0x3400..=0x4DBF).contains(&cp)
        || (0x20000..=0x2EBEF).contains(&cp)
        || (0xF900..=0xFAFF).contains(&cp)
        || matches!(ch, '々' | '〆')
}

fn kana_char_to_hiragana(ch: char) -> Option<char> {
    match ch {
        '\u{3041}'..='\u{3096}' | 'ー' => Some(ch),
        '\u{30A1}'..='\u{30F4}' => char::from_u32(ch as u32 - 0x60),
        _ => None,
    }
}

fn classify_surface_cluster(cluster: &str) -> ClusterKind {
    if cluster == "〇" {
        return ClusterKind::ZeroMark;
    }
    if cluster == "ヶ" || cluster == "ヵ" {
        return ClusterKind::SmallKe;
    }
    if cluster == "ケ" {
        return ClusterKind::BigKe;
    }
    if cluster.chars().next().is_some_and(is_core_kanji_char) {
        return ClusterKind::CoreKanji;
    }
    if !cluster.is_empty() {
        let mut hira = String::with_capacity(cluster.len());
        let mut all_kana = true;
        for ch in cluster.chars() {
            if let Some(h) = kana_char_to_hiragana(ch) {
                hira.push(h);
            } else {
                all_kana = false;
                break;
            }
        }
        if all_kana {
            return ClusterKind::Kana(hira);
        }
    }
    ClusterKind::Other
}

fn plain_fallback(surface: &str) -> Vec<AutoRubyPiece> {
    vec![AutoRubyPiece::Plain(surface.to_string())]
}

fn valid_ruby_pair(base: &str, base_clusters: usize, reading: &str) -> bool {
    !base.is_empty()
        && !reading.is_empty()
        && base != reading
        && base_clusters <= MAX_RUBY_BASE_GRAPHEMES
        && grapheme_count(reading) <= MAX_RUBY_READING_GRAPHEMES
        && !contains_ruby_forbidden_char(base)
        && !contains_ruby_forbidden_char(reading)
}

fn split_morpheme_to_pieces(surface: &str, yomi: &str) -> Vec<AutoRubyPiece> {
    if surface.is_empty()
        || yomi.is_empty()
        || surface == yomi
        || contains_ruby_forbidden_char(surface)
        || contains_ruby_forbidden_char(yomi)
        || yomi.chars().any(|c| c.is_ascii_alphabetic())
    {
        return plain_fallback(surface);
    }

    let clusters: Vec<&str> = surface.graphemes(true).collect();
    let kinds: Vec<ClusterKind> = clusters
        .iter()
        .map(|c| classify_surface_cluster(c))
        .collect();
    if kinds.iter().any(|k| matches!(k, ClusterKind::Other)) {
        return plain_fallback(surface);
    }

    // Group contiguous Kanji-group and Kana clusters while resolving `ケ`:
    // `ケ` joins a Kanji group only when flanked directly by `CoreKanji`.
    let mut tokens: Vec<AlignToken> = Vec::new();
    let mut current_kanji_has_core = false;
    let mut i = 0usize;
    while i < clusters.len() {
        let is_kanji_slot = match &kinds[i] {
            ClusterKind::CoreKanji | ClusterKind::ZeroMark | ClusterKind::SmallKe => true,
            ClusterKind::BigKe => {
                i > 0
                    && matches!(kinds[i - 1], ClusterKind::CoreKanji)
                    && i + 1 < kinds.len()
                    && matches!(kinds[i + 1], ClusterKind::CoreKanji)
            }
            ClusterKind::Kana(_) | ClusterKind::Other => false,
        };
        if is_kanji_slot {
            let is_core = matches!(kinds[i], ClusterKind::CoreKanji);
            match tokens.last_mut() {
                Some(AlignToken::Kanji {
                    text,
                    cluster_count,
                }) => {
                    text.push_str(clusters[i]);
                    *cluster_count += 1;
                    current_kanji_has_core |= is_core;
                }
                _ => {
                    current_kanji_has_core = is_core;
                    tokens.push(AlignToken::Kanji {
                        text: clusters[i].to_string(),
                        cluster_count: 1,
                    });
                }
            }
        } else {
            if matches!(tokens.last(), Some(AlignToken::Kanji { .. })) && !current_kanji_has_core {
                return plain_fallback(surface);
            }
            let hira_piece = match &kinds[i] {
                ClusterKind::Kana(h) => h.as_str(),
                ClusterKind::BigKe => "け",
                _ => return plain_fallback(surface),
            };
            match tokens.last_mut() {
                Some(AlignToken::Kana { text, hira }) => {
                    text.push_str(clusters[i]);
                    hira.push_str(hira_piece);
                }
                _ => tokens.push(AlignToken::Kana {
                    text: clusters[i].to_string(),
                    hira: hira_piece.to_string(),
                }),
            }
        }
        i += 1;
    }
    if matches!(tokens.last(), Some(AlignToken::Kanji { .. })) && !current_kanji_has_core {
        return plain_fallback(surface);
    }
    if !tokens.iter().any(|t| matches!(t, AlignToken::Kanji { .. })) {
        return plain_fallback(surface);
    }

    let mut rem_yomi = yomi;
    let mut start_idx = 0usize;
    let mut end_idx = tokens.len();

    let leading_plain = if let Some(AlignToken::Kana { text, hira }) = tokens.first() {
        let Some(rest) = rem_yomi.strip_prefix(hira.as_str()) else {
            return plain_fallback(surface);
        };
        rem_yomi = rest;
        start_idx = 1;
        Some(text.clone())
    } else {
        None
    };

    let trailing_plain = if start_idx < end_idx {
        if let Some(AlignToken::Kana { text, hira }) = tokens.get(end_idx - 1) {
            let Some(rest) = rem_yomi.strip_suffix(hira.as_str()) else {
                return plain_fallback(surface);
            };
            rem_yomi = rest;
            end_idx -= 1;
            Some(text.clone())
        } else {
            None
        }
    } else {
        None
    };

    let middle = &tokens[start_idx..end_idx];
    if middle.is_empty() {
        return plain_fallback(surface);
    }

    let mut pieces = Vec::with_capacity(middle.len() + 2);
    if let Some(lead) = leading_plain {
        pieces.push(AutoRubyPiece::Plain(lead));
    }

    if middle.len() == 1 {
        let AlignToken::Kanji {
            text,
            cluster_count,
        } = &middle[0]
        else {
            return plain_fallback(surface);
        };
        if !valid_ruby_pair(text, *cluster_count, rem_yomi) {
            return plain_fallback(surface);
        }
        pieces.push(AutoRubyPiece::Ruby {
            base: text.clone(),
            reading: rem_yomi.to_string(),
        });
    } else {
        let Some(readings) = find_unique_kana_alignment(middle, rem_yomi) else {
            return plain_fallback(surface);
        };
        let mut r_iter = readings.into_iter();
        for tok in middle {
            match tok {
                AlignToken::Kanji {
                    text,
                    cluster_count,
                } => {
                    let Some(reading) = r_iter.next() else {
                        return plain_fallback(surface);
                    };
                    if !valid_ruby_pair(text, *cluster_count, reading) {
                        return plain_fallback(surface);
                    }
                    pieces.push(AutoRubyPiece::Ruby {
                        base: text.clone(),
                        reading: reading.to_string(),
                    });
                }
                AlignToken::Kana { text, .. } => {
                    pieces.push(AutoRubyPiece::Plain(text.clone()));
                }
            }
        }
    }

    if let Some(trail) = trailing_plain {
        pieces.push(AutoRubyPiece::Plain(trail));
    }
    pieces
}

fn find_unique_kana_alignment<'a>(middle: &[AlignToken], yomi: &'a str) -> Option<Vec<&'a str>> {
    let mut bounds: Vec<usize> = yomi.grapheme_indices(true).map(|(idx, _)| idx).collect();
    bounds.push(yomi.len());

    let mut current: Vec<&'a str> = Vec::with_capacity(middle.len().div_ceil(2));
    let mut solutions: Vec<Vec<&'a str>> = Vec::with_capacity(2);
    search_alignment(middle, 0, yomi, &bounds, 0, &mut current, &mut solutions);
    if solutions.len() == 1 {
        solutions.pop()
    } else {
        None
    }
}

fn search_alignment<'a>(
    middle: &[AlignToken],
    tok_idx: usize,
    yomi: &'a str,
    bounds: &[usize],
    g_start: usize,
    current: &mut Vec<&'a str>,
    solutions: &mut Vec<Vec<&'a str>>,
) {
    if solutions.len() >= 2 {
        return;
    }
    let total_g = bounds.len() - 1;
    let AlignToken::Kanji { cluster_count, .. } = &middle[tok_idx] else {
        return;
    };
    if tok_idx + 1 == middle.len() {
        if total_g.saturating_sub(g_start) >= *cluster_count {
            current.push(&yomi[bounds[g_start]..]);
            solutions.push(current.clone());
            current.pop();
        }
        return;
    }
    let AlignToken::Kana { hira, .. } = &middle[tok_idx + 1] else {
        return;
    };
    let hira_g = grapheme_count(hira);
    // Reserve at least `cluster_count` graphemes for the current Kanji token
    // and at least 1 grapheme for each remaining Kanji token.
    let min_remaining: usize = middle[tok_idx + 2..]
        .iter()
        .map(|t| match t {
            AlignToken::Kanji { cluster_count, .. } => *cluster_count,
            AlignToken::Kana { hira, .. } => grapheme_count(hira),
        })
        .sum();
    let min_match_g = g_start + *cluster_count;
    let max_match_g = total_g.saturating_sub(hira_g + min_remaining);
    if min_match_g > max_match_g {
        return;
    }
    for match_g in min_match_g..=max_match_g {
        let byte_pos = bounds[match_g];
        let next_g = match_g + hira_g;
        if yomi.get(byte_pos..bounds[next_g]) == Some(hira.as_str()) {
            current.push(&yomi[bounds[g_start]..byte_pos]);
            search_alignment(
                middle,
                tok_idx + 2,
                yomi,
                bounds,
                next_g,
                current,
                solutions,
            );
            current.pop();
            if solutions.len() >= 2 {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ime::CommittedMorpheme;

    fn conv_single(surface: &str, reading: &str) -> CommittedConversion {
        CommittedConversion {
            surface: surface.to_string(),
            clauses: vec![CommittedClause {
                surface: surface.to_string(),
                reading: reading.to_string(),
                morphemes: vec![CommittedMorpheme {
                    surface: surface.to_string(),
                    reading: reading.to_string(),
                }],
            }],
        }
    }

    fn conv_clause(pairs: &[(&str, &str)]) -> CommittedConversion {
        let surface: String = pairs.iter().map(|(s, _)| *s).collect();
        let reading: String = pairs.iter().map(|(_, y)| *y).collect();
        CommittedConversion {
            surface: surface.clone(),
            clauses: vec![CommittedClause {
                surface,
                reading,
                morphemes: pairs
                    .iter()
                    .map(|(s, y)| CommittedMorpheme {
                        surface: (*s).to_string(),
                        reading: (*y).to_string(),
                    })
                    .collect(),
            }],
        }
    }

    #[test]
    fn okurigana_and_prefixes_leave_kana_outside_ruby() {
        for (surf, yomi, expected) in [
            ("漢字", "かんじ", "｜漢字《かんじ》"),
            ("美しい", "うつくしい", "｜美《うつく》しい"),
            ("測る", "はかる", "｜測《はか》る"),
            ("食べる", "たべる", "｜食《た》べる"),
            ("お見舞い", "おみまい", "お｜見舞《みま》い"),
            ("お姉さん", "おねえさん", "お｜姉《ねえ》さん"),
            ("黎明", "れいめい", "｜黎明《れいめい》"),
            ("人々", "ひとびと", "｜人々《ひとびと》"),
            ("〆切", "しめきり", "｜〆切《しめきり》"),
            ("テスト", "てすと", "テスト"),
            ("する", "する", "する"),
        ] {
            assert_eq!(
                format_auto_ruby_conversion(&conv_single(surf, yomi)),
                expected,
                "{surf} ({yomi})"
            );
        }
    }

    #[test]
    fn internal_kana_splits_uniquely_and_skips_ambiguous_single_morphemes() {
        for (surf, yomi, expected) in [
            ("言い合う", "いいあう", "｜言《い》い｜合《あ》う"),
            ("言い訳", "いいわけ", "｜言《い》い｜訳《わけ》"),
            ("言い出す", "いいだす", "｜言《い》い｜出《だ》す"),
            ("聞き取り", "ききとり", "｜聞《き》き｜取《と》り"),
            ("書き切る", "かききる", "｜書《か》き｜切《き》る"),
            ("食い入る", "くいいる", "｜食《く》い｜入《い》る"),
            ("食い意地", "くいいじ", "｜食《く》い｜意地《いじ》"),
            ("思い出す", "おもいだす", "｜思《おも》い｜出《だ》す"),
            ("真っ赤", "まっか", "｜真《ま》っ｜赤《か》"),
            ("引き受ける", "ひきうける", "｜引《ひ》き｜受《う》ける"),
            // True multi-solution single morphemes stay plain (zero ruby over kana).
            ("飼い犬", "かいいぬ", "飼い犬"),
            ("思い至る", "おもいいたる", "思い至る"),
        ] {
            assert_eq!(
                format_auto_ruby_conversion(&conv_single(surf, yomi)),
                expected,
                "{surf} ({yomi})"
            );
        }
    }

    #[test]
    fn katakana_kanji_compounds_strip_katakana_cleanly() {
        for (surf, yomi, expected) in [
            ("ゴミ箱", "ごみばこ", "ゴミ｜箱《ばこ》"),
            ("消しゴム", "けしごむ", "｜消《け》しゴム"),
            ("食パン", "しょくぱん", "｜食《しょく》パン"),
            ("五メートル", "ごめーとる", "｜五《ご》メートル"),
            ("生ビール", "なまびーる", "｜生《なま》ビール"),
            ("白シャツ", "しろしゃつ", "｜白《しろ》シャツ"),
            ("ガラス戸", "がらすど", "ガラス｜戸《ど》"),
            ("一ページ", "いちぺーじ", "｜一《いち》ページ"),
            ("コーヒー豆", "こーひーまめ", "コーヒー｜豆《まめ》"),
            ("ロケ地", "ろけち", "ロケ｜地《ち》"),
            ("白ケープ", "しろけーぷ", "｜白《しろ》ケープ"),
        ] {
            assert_eq!(
                format_auto_ruby_conversion(&conv_single(surf, yomi)),
                expected,
                "{surf} ({yomi})"
            );
        }
    }

    #[test]
    fn short_compound_merge_respects_four_char_cap_and_clause_boundaries() {
        assert_eq!(
            format_auto_ruby_conversion(&conv_clause(&[("新", "しん"), ("世界", "せかい")])),
            "｜新世界《しんせかい》"
        );
        assert_eq!(
            format_auto_ruby_conversion(&conv_clause(&[("東京", "とうきょう"), ("駅", "えき")])),
            "｜東京駅《とうきょうえき》"
        );
        assert_eq!(
            format_auto_ruby_conversion(&conv_clause(&[("不", "ふ"), ("可能", "かのう")])),
            "｜不可能《ふかのう》"
        );
        assert_eq!(
            format_auto_ruby_conversion(&conv_clause(&[
                ("東京", "とうきょう"),
                ("大学", "だいがく")
            ])),
            "｜東京大学《とうきょうだいがく》"
        );

        // Total > 4 graphemes: keep ENTIRE run unmerged along Mozc morpheme boundaries.
        assert_eq!(
            format_auto_ruby_conversion(&conv_clause(&[
                ("国立", "こくりつ"),
                ("国会", "こっかい"),
                ("図書館", "としょかん"),
            ])),
            "｜国立《こくりつ》｜国会《こっかい》｜図書館《としょかん》"
        );
        assert_eq!(
            format_auto_ruby_conversion(&conv_clause(&[
                ("生徒会", "せいとかい"),
                ("執行部", "しっこうぶ"),
            ])),
            "｜生徒会《せいとかい》｜執行部《しっこうぶ》"
        );
        assert_eq!(
            format_auto_ruby_conversion(&conv_clause(&[
                ("東京都", "とうきょうと"),
                ("渋谷区", "しぶやく"),
            ])),
            "｜東京都《とうきょうと》｜渋谷区《しぶやく》"
        );

        // Cross-clause never merges even when total <= 4.
        let cross = CommittedConversion {
            surface: "新世界".into(),
            clauses: vec![
                CommittedClause {
                    surface: "新".into(),
                    reading: "しん".into(),
                    morphemes: vec![CommittedMorpheme {
                        surface: "新".into(),
                        reading: "しん".into(),
                    }],
                },
                CommittedClause {
                    surface: "世界".into(),
                    reading: "せかい".into(),
                    morphemes: vec![CommittedMorpheme {
                        surface: "世界".into(),
                        reading: "せかい".into(),
                    }],
                },
            ],
        };
        assert_eq!(
            format_auto_ruby_conversion(&cross),
            "｜新《しん》｜世界《せかい》"
        );
    }

    #[test]
    fn alphanumeric_zero_mask_ke_variants_and_forbidden_guards() {
        for (surf, yomi, expected) in [
            ("A型", "えーがた", "A型"),
            ("X線", "えっくすせん", "X線"),
            ("3人", "さんにん", "3人"),
            ("10月", "じゅうがつ", "10月"),
            ("SF小説", "えすえふしょうせつ", "SF小説"),
            ("Ａ型", "えーがた", "Ａ型"),
            ("３人", "さんにん", "３人"),
            ("〇〇", "まるまる", "〇〇"),
            ("〇〇さん", "まるまるさん", "〇〇さん"),
            (
                "二〇二六年",
                "にせんにじゅうろくねん",
                "｜二〇二六年《にせんにじゅうろくねん》",
            ),
            ("一〇八", "ひゃくはち", "｜一〇八《ひゃくはち》"),
            ("一ヶ月", "いっかげつ", "｜一ヶ月《いっかげつ》"),
            ("三ヵ所", "さんかしょ", "｜三ヵ所《さんかしょ》"),
            ("霞ケ関", "かすみがせき", "｜霞ケ関《かすみがせき》"),
            ("一ケ月", "いっかげつ", "｜一ケ月《いっかげつ》"),
            ("｜漢字《x》", "かんじ", "｜漢字《x》"),
            ("漢\n字", "かんじ", "漢\n字"),
            ("世界", "をrld", "世界"),
        ] {
            assert_eq!(
                format_auto_ruby_conversion(&conv_single(surf, yomi)),
                expected,
                "{surf} ({yomi})"
            );
        }

        // Split morphemes: alphanumeric stays plain, adjacent Kanji gets ruby.
        assert_eq!(
            format_auto_ruby_conversion(&conv_clause(&[
                ("SF", "えすえふ"),
                ("小説", "しょうせつ"),
            ])),
            "SF｜小説《しょうせつ》"
        );
    }
}
