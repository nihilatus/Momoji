pub fn hiragana_to_katakana(input: &str) -> String {
    input
        .chars()
        .map(|ch| {
            if ('\u{3041}'..='\u{3096}').contains(&ch) {
                char::from_u32(ch as u32 + 0x60).unwrap_or(ch)
            } else {
                ch
            }
        })
        .collect()
}

pub fn hiragana_to_half_katakana(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for ch in input.chars() {
        let hira = if ('\u{30A1}'..='\u{30F6}').contains(&ch) {
            char::from_u32(ch as u32 - 0x60).unwrap_or(ch)
        } else {
            ch
        };
        if let Some(mapped) = half_katakana_for(hira) {
            out.push_str(mapped);
        } else {
            out.push(ch);
        }
    }
    out
}

pub fn to_full_width_ascii(input: &str) -> String {
    input
        .chars()
        .map(|ch| match ch {
            ' ' => '\u{3000}',
            '!'..='~' => char::from_u32(ch as u32 + 0xFEE0).unwrap_or(ch),
            _ => ch,
        })
        .collect()
}

fn half_katakana_for(ch: char) -> Option<&'static str> {
    Some(match ch {
        'あ' => "ｱ",
        'い' => "ｲ",
        'う' => "ｳ",
        'え' => "ｴ",
        'お' => "ｵ",
        'か' => "ｶ",
        'き' => "ｷ",
        'く' => "ｸ",
        'け' => "ｹ",
        'こ' => "ｺ",
        'さ' => "ｻ",
        'し' => "ｼ",
        'す' => "ｽ",
        'せ' => "ｾ",
        'そ' => "ｿ",
        'た' => "ﾀ",
        'ち' => "ﾁ",
        'つ' => "ﾂ",
        'て' => "ﾃ",
        'と' => "ﾄ",
        'な' => "ﾅ",
        'に' => "ﾆ",
        'ぬ' => "ﾇ",
        'ね' => "ﾈ",
        'の' => "ﾉ",
        'は' => "ﾊ",
        'ひ' => "ﾋ",
        'ふ' => "ﾌ",
        'へ' => "ﾍ",
        'ほ' => "ﾎ",
        'ま' => "ﾏ",
        'み' => "ﾐ",
        'む' => "ﾑ",
        'め' => "ﾒ",
        'も' => "ﾓ",
        'や' => "ﾔ",
        'ゆ' => "ﾕ",
        'よ' => "ﾖ",
        'ら' => "ﾗ",
        'り' => "ﾘ",
        'る' => "ﾙ",
        'れ' => "ﾚ",
        'ろ' => "ﾛ",
        'わ' => "ﾜ",
        'を' => "ｦ",
        'ん' => "ﾝ",
        'ぁ' => "ｧ",
        'ぃ' => "ｨ",
        'ぅ' => "ｩ",
        'ぇ' => "ｪ",
        'ぉ' => "ｫ",
        'っ' => "ｯ",
        'ゃ' => "ｬ",
        'ゅ' => "ｭ",
        'ょ' => "ｮ",
        'が' => "ｶﾞ",
        'ぎ' => "ｷﾞ",
        'ぐ' => "ｸﾞ",
        'げ' => "ｹﾞ",
        'ご' => "ｺﾞ",
        'ざ' => "ｻﾞ",
        'じ' => "ｼﾞ",
        'ず' => "ｽﾞ",
        'ぜ' => "ｾﾞ",
        'ぞ' => "ｿﾞ",
        'だ' => "ﾀﾞ",
        'ぢ' => "ﾁﾞ",
        'づ' => "ﾂﾞ",
        'で' => "ﾃﾞ",
        'ど' => "ﾄﾞ",
        'ば' => "ﾊﾞ",
        'び' => "ﾋﾞ",
        'ぶ' => "ﾌﾞ",
        'べ' => "ﾍﾞ",
        'ぼ' => "ﾎﾞ",
        'ぱ' => "ﾊﾟ",
        'ぴ' => "ﾋﾟ",
        'ぷ' => "ﾌﾟ",
        'ぺ' => "ﾍﾟ",
        'ぽ' => "ﾎﾟ",
        'ゔ' => "ｳﾞ",
        'ー' => "ｰ",
        '。' => "｡",
        '、' => "､",
        '「' => "｢",
        '」' => "｣",
        '・' => "･",
        _ => return None,
    })
}
