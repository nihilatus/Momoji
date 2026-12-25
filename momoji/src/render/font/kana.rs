use super::ResolvedGlyph;
use crate::sys_util::is_variation_selector;

/// Composes a Japanese base kana character with combining dakuten (`U+3099`)
/// or handakuten (`U+309A`) into its canonical NFC single-codepoint form.
pub fn compose_japanese_nfd_kana(base: char, mark: char) -> Option<char> {
    match mark {
        '\u{3099}' => match base {
            'う' => Some('ゔ'),
            'か' => Some('が'),
            'き' => Some('ぎ'),
            'く' => Some('ぐ'),
            'け' => Some('げ'),
            'こ' => Some('ご'),
            'さ' => Some('ざ'),
            'し' => Some('じ'),
            'す' => Some('ず'),
            'せ' => Some('ぜ'),
            'そ' => Some('ぞ'),
            'た' => Some('だ'),
            'ち' => Some('ぢ'),
            'つ' => Some('づ'),
            'て' => Some('で'),
            'と' => Some('ど'),
            'は' => Some('ば'),
            'ひ' => Some('び'),
            'ふ' => Some('ぶ'),
            'へ' => Some('べ'),
            'ほ' => Some('ぼ'),
            'ゝ' => Some('ゞ'),
            'ウ' => Some('ヴ'),
            'カ' => Some('ガ'),
            'キ' => Some('ギ'),
            'ク' => Some('グ'),
            'ケ' => Some('ゲ'),
            'コ' => Some('ゴ'),
            'サ' => Some('ザ'),
            'シ' => Some('ジ'),
            'ス' => Some('ズ'),
            'セ' => Some('ゼ'),
            'ソ' => Some('ゾ'),
            'タ' => Some('ダ'),
            'チ' => Some('ヂ'),
            'ツ' => Some('ヅ'),
            'テ' => Some('デ'),
            'ト' => Some('ド'),
            'ハ' => Some('バ'),
            'ヒ' => Some('ビ'),
            'フ' => Some('ブ'),
            'ヘ' => Some('ベ'),
            'ホ' => Some('ボ'),
            'ワ' => Some('ヷ'),
            'ヰ' => Some('ヸ'),
            'ヱ' => Some('ヹ'),
            'ヲ' => Some('ヺ'),
            'ヽ' => Some('ヾ'),
            _ => None,
        },
        '\u{309A}' => match base {
            'は' => Some('ぱ'),
            'ひ' => Some('ぴ'),
            'ふ' => Some('ぷ'),
            'へ' => Some('ぺ'),
            'ほ' => Some('ぽ'),
            'ハ' => Some('パ'),
            'ヒ' => Some('ピ'),
            'フ' => Some('プ'),
            'ヘ' => Some('ペ'),
            'ホ' => Some('ポ'),
            _ => None,
        },
        _ => None,
    }
}

pub fn resolve_glyph_cluster(cluster: &str) -> Option<ResolvedGlyph> {
    let mut chars = cluster.chars();
    let first = chars.next()?;
    let Some(second) = chars.next() else {
        return Some(ResolvedGlyph {
            ch: first,
            variation_selector: None,
        });
    };

    if let Some(composed) = compose_japanese_nfd_kana(first, second) {
        let variation_selector = chars.next().filter(|&ch| is_variation_selector(ch));
        return Some(ResolvedGlyph {
            ch: composed,
            variation_selector,
        });
    }

    if is_variation_selector(second) {
        return Some(ResolvedGlyph {
            ch: first,
            variation_selector: Some(second),
        });
    }

    Some(ResolvedGlyph {
        ch: first,
        variation_selector: None,
    })
}
