/// Unicode Variation Selector (SVS / IVS) cluster boundary helpers using UTF-8 byte indices.
pub fn is_variation_selector(ch: char) -> bool {
    let cp = ch as u32;
    (0xFE00..=0xFE0F).contains(&cp) || (0xE0100..=0xE01EF).contains(&cp)
}

pub fn snap_to_cluster_boundary(text: &str, byte_idx: usize) -> usize {
    if byte_idx == 0 {
        return 0;
    }
    if byte_idx >= text.len() {
        return text.len();
    }
    let mut i = byte_idx;
    while i > 0 && !text.is_char_boundary(i) {
        i -= 1;
    }
    if i > 0 {
        if let Some(ch) = text[i..].chars().next() {
            if is_variation_selector(ch) {
                return prev_cluster_start(text, i);
            }
        }
    }
    i
}

pub fn next_cluster_end(text: &str, byte_idx: usize) -> usize {
    if byte_idx >= text.len() {
        return text.len();
    }
    let mut i = snap_to_cluster_boundary(text, byte_idx);
    let Some(first) = text[i..].chars().next() else {
        return text.len();
    };
    i += first.len_utf8();
    while i < text.len() {
        let Some(ch) = text[i..].chars().next() else {
            break;
        };
        if is_variation_selector(ch) {
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    i
}

pub fn prev_cluster_start(text: &str, byte_idx: usize) -> usize {
    if byte_idx == 0 || text.is_empty() {
        return 0;
    }
    let mut i = byte_idx.min(text.len());
    while i > 0 && !text.is_char_boundary(i) {
        i -= 1;
    }
    if i == 0 {
        return 0;
    }
    let Some((prev_pos, _)) = text[..i].char_indices().next_back() else {
        return 0;
    };
    i = prev_pos;
    while i > 0 {
        if let Some(ch) = text[i..].chars().next() {
            if is_variation_selector(ch) {
                if let Some((p, _)) = text[..i].char_indices().next_back() {
                    i = p;
                    continue;
                }
            }
        }
        break;
    }
    i
}

pub fn is_breaking_space(text: &str, start: usize, end: usize) -> bool {
    end == start + 1 && matches!(text.as_bytes().get(start), Some(b' ' | b'\t'))
}

pub fn is_western_word_char(ch: char) -> bool {
    let cp = ch as u32;
    if cp < 0x80 {
        return ch.is_ascii_alphanumeric() || ch == '_';
    }
    if (0xFF00..=0xFFEF).contains(&cp) {
        return false;
    }
    if !ch.is_alphanumeric() {
        return false;
    }
    // Latin Extended, Greek, Cyrillic ranges
    (0x00C0..=0x024F).contains(&cp)
        || (0x0370..=0x03FF).contains(&cp)
        || (0x0400..=0x04FF).contains(&cp)
        || (0x1E00..=0x1EFF).contains(&cp)
}

fn is_leading_word_punct(ch: char) -> bool {
    matches!(
        ch,
        '(' | '[' | '{' | '"' | '\'' | '“' | '‘' | '<' | '#' | '@' | '$' | '£' | '€'
    )
}

fn is_trailing_word_punct(ch: char) -> bool {
    matches!(
        ch,
        '.' | ',' | '!' | '?' | ';' | ':' | ')' | ']' | '}' | '"' | '\'' | '”' | '’' | '%' | '>'
    )
}

fn is_break_after_char(ch: char) -> bool {
    ch == '-' || ch == '/'
}

fn is_word_internal_apostrophe(ch: char) -> bool {
    ch == '\'' || ch == '’'
}

fn is_word_internal_bridge(ch: char) -> bool {
    ch == '.' || ch == ':' || ch == ','
}

fn single_char_of(text: &str, start: usize, end: usize) -> Option<char> {
    let mut it = text[start..end].chars();
    let c = it.next()?;
    if it.next().is_none() {
        Some(c)
    } else {
        None
    }
}

fn is_cluster_western_word(text: &str, start: usize, end: usize) -> bool {
    text[start..end]
        .chars()
        .next()
        .map(is_western_word_char)
        .unwrap_or(false)
}

/// Returns the exclusive UTF-8 byte end of the indivisible layout unit starting at `start`.
/// Groups Western words with attached punctuation while keeping CJK characters atomic.
pub fn next_word_unit_end(text: &str, start: usize) -> usize {
    let len = text.len();
    if start >= len {
        return len;
    }
    let first_end = next_cluster_end(text, start);
    if let Some(ch) = single_char_of(text, start, first_end) {
        if matches!(ch, '\n' | ' ' | '\t') {
            return first_end;
        }
    }

    let mut pos = start;
    let mut cluster_end = first_end;
    if !is_cluster_western_word(text, pos, cluster_end) {
        let Some(ch) = single_char_of(text, pos, cluster_end) else {
            return first_end;
        };
        if !is_leading_word_punct(ch) {
            return first_end;
        }
        let mut peek = cluster_end;
        let mut found_core = false;
        while peek < len {
            let peek_end = next_cluster_end(text, peek);
            if is_cluster_western_word(text, peek, peek_end) {
                found_core = true;
                break;
            }
            if single_char_of(text, peek, peek_end)
                .map(is_leading_word_punct)
                .unwrap_or(false)
            {
                peek = peek_end;
            } else {
                break;
            }
        }
        if !found_core {
            return first_end;
        }
        pos = peek;
        cluster_end = next_cluster_end(text, pos);
    }

    let mut ended_at_break_after = false;
    while pos < len {
        if is_cluster_western_word(text, pos, cluster_end) {
            pos = cluster_end;
            if pos < len {
                cluster_end = next_cluster_end(text, pos);
            }
            continue;
        }
        if let Some(ch) = single_char_of(text, pos, cluster_end) {
            if is_break_after_char(ch) {
                let next_pos = cluster_end;
                if next_pos < len {
                    let next_end = next_cluster_end(text, next_pos);
                    if is_cluster_western_word(text, next_pos, next_end) {
                        pos = next_pos;
                        ended_at_break_after = true;
                        break;
                    }
                }
            }
            if is_word_internal_apostrophe(ch) || is_word_internal_bridge(ch) {
                let next_pos = cluster_end;
                if next_pos < len {
                    let next_end = next_cluster_end(text, next_pos);
                    if is_cluster_western_word(text, next_pos, next_end) {
                        pos = next_pos;
                        cluster_end = next_end;
                        continue;
                    }
                }
            }
        }
        break;
    }

    if !ended_at_break_after {
        while pos < len {
            let next_end = next_cluster_end(text, pos);
            if single_char_of(text, pos, next_end)
                .map(is_trailing_word_punct)
                .unwrap_or(false)
            {
                pos = next_end;
            } else {
                break;
            }
        }
    }

    pos.max(first_end)
}

#[derive(Debug, Clone)]
pub struct VerticalGlyph {
    pub text: String,
    pub rotate90: bool,
    pub shift_upper_right: bool,
    pub shift_small_kana: bool,
}

pub fn is_line_start_prohibited(cluster: &str) -> bool {
    let mut it = cluster.chars();
    let Some(ch) = it.next() else { return false };
    if it.next().is_some() {
        return false;
    }
    matches!(
        ch,
        '。' | '、' | '，' | '．' | '」' | '』' | '）' | ')' | '】' | '》' | '〉' | '〕' | '｝'
            | 'ー' | '―' | '—' | '…' | '⋯' | '‥' | '！' | '？' | '!' | '?'
            | 'っ' | 'ッ' | 'ぁ' | 'ぃ' | 'ぅ' | 'ぇ' | 'ぉ' | 'ゃ' | 'ゅ' | 'ょ' | 'ゎ'
            | 'ァ' | 'ィ' | 'ゥ' | 'ェ' | 'ォ' | 'ャ' | 'ュ' | 'ョ' | 'ヮ' | 'ヵ' | 'ヶ'
    )
}

pub fn map_for_vertical(cluster: &str) -> VerticalGlyph {
    let mut it = cluster.chars();
    let Some(ch) = it.next() else {
        return VerticalGlyph {
            text: String::new(),
            rotate90: false,
            shift_upper_right: false,
            shift_small_kana: false,
        };
    };
    if it.next().is_some() {
        return VerticalGlyph {
            text: cluster.to_string(),
            rotate90: false,
            shift_upper_right: false,
            shift_small_kana: false,
        };
    }

    let mapped_punct = match ch {
        '「' => Some("﹁"),
        '」' => Some("﹂"),
        '『' => Some("﹃"),
        '』' => Some("﹄"),
        '（' | '(' => Some("︵"),
        '）' | ')' => Some("︶"),
        '【' => Some("︻"),
        '】' => Some("︼"),
        '《' => Some("︽"),
        '》' => Some("︾"),
        '〈' | '＜' => Some("︿"),
        '〉' | '＞' => Some("﹀"),
        '〔' => Some("︹"),
        '〕' => Some("︺"),
        '｛' => Some("︷"),
        '｝' => Some("︸"),
        _ => None,
    };
    if let Some(p) = mapped_punct {
        return VerticalGlyph {
            text: p.to_string(),
            rotate90: false,
            shift_upper_right: false,
            shift_small_kana: false,
        };
    }

    let rotate = matches!(
        ch,
        'ー' | '―' | '—' | '─' | '…' | '⋯' | '‥' | '～' | '〜' | '~' | '-' | '＝' | '='
            | '：' | ':' | '；' | ';' | '←' | '→' | '↑' | '↓'
    ) || (0x21..=0x7E).contains(&(ch as u32));

    let shift_upper_right = matches!(ch, '、' | '。' | '，' | '．' | '｡' | '､');
    let shift_small_kana = matches!(
        ch,
        'ぁ' | 'ぃ' | 'ぅ' | 'ぇ' | 'ぉ' | 'っ' | 'ゃ' | 'ゅ' | 'ょ' | 'ゎ'
            | 'ァ' | 'ィ' | 'ゥ' | 'ェ' | 'ォ' | 'ッ' | 'ャ' | 'ュ' | 'ョ' | 'ヮ' | 'ヵ' | 'ヶ'
    );

    VerticalGlyph {
        text: ch.to_string(),
        rotate90: rotate,
        shift_upper_right,
        shift_small_kana,
    }
}

pub fn format_genko_sheets(char_count: usize) -> String {
    format!("{:.1}", char_count as f64 / 400.0)
}

pub fn page_step_prev(current_start: usize, units_per_page: usize) -> usize {
    let step = units_per_page.saturating_sub(1).max(1);
    current_start.saturating_sub(step)
}

pub fn page_step_next(current_start: usize, units_per_page: usize, total_units: usize) -> usize {
    let max_start = total_units.saturating_sub(units_per_page);
    let step = units_per_page.saturating_sub(1).max(1);
    (current_start + step).min(max_start)
}

pub fn compute_page_numbers(
    start_unit: usize,
    units_per_page: usize,
    total_units: usize,
) -> (usize, usize) {
    let safe_per_page = units_per_page.max(1);
    let safe_total = total_units.max(1);
    let total_pages = safe_total.div_ceil(safe_per_page).max(1);
    let current_page = ((start_unit / safe_per_page) + 1).clamp(1, total_pages);
    (current_page, total_pages)
}
