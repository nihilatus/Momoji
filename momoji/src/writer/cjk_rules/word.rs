use super::grapheme::is_newline_cluster;

/// Detects a Markdown ATX heading at the start of a paragraph body
/// (the paragraph text without its `\n`/`\r\n` terminator).
///
/// Returns the heading level (`1..=6`) when the body starts with 1–6
/// consecutive `'#'` characters immediately followed by an ASCII space,
/// a tab, a full-width space (`U+3000`), or the end of the body;
/// otherwise returns `0`. Seven or more `'#'`, or a `'#'` run glued to
/// other text (e.g. `#見出し`), is not a heading.
pub fn detect_heading_level(para_body: &str) -> u8 {
    let bytes = para_body.as_bytes();
    let mut level = 0usize;
    while level < bytes.len() && bytes[level] == b'#' {
        level += 1;
    }
    if level == 0 || level > 6 {
        return 0;
    }
    match para_body[level..].chars().next() {
        None => level as u8,
        Some(' ' | '\t' | '\u{3000}') => level as u8,
        Some(_) => 0,
    }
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

/// Returns the exclusive cluster index (into `boundaries`) of the indivisible layout unit
/// starting at cluster `start_idx`.
/// [`unicode_segmentation::GraphemeCursor`] scans.
pub fn next_word_unit_cluster_end(text: &str, boundaries: &[usize], start_idx: usize) -> usize {
    let cluster_count = boundaries.len().saturating_sub(1);
    if start_idx >= cluster_count {
        return cluster_count;
    }
    let first_idx = start_idx + 1;
    let start = boundaries[start_idx];
    let first_end = boundaries[first_idx];
    if is_newline_cluster(&text[start..first_end]) {
        return first_idx;
    }
    if let Some(ch) = single_char_of(text, start, first_end) {
        if matches!(ch, ' ' | '\t') {
            return first_idx;
        }
    }

    let mut idx = start_idx;
    if !is_cluster_western_word(text, boundaries[idx], boundaries[idx + 1]) {
        let Some(ch) = single_char_of(text, boundaries[idx], boundaries[idx + 1]) else {
            return first_idx;
        };
        if !is_leading_word_punct(ch) {
            return first_idx;
        }
        let mut peek = first_idx;
        let mut found_core = false;
        while peek < cluster_count {
            let ps = boundaries[peek];
            let pe = boundaries[peek + 1];
            if is_cluster_western_word(text, ps, pe) {
                found_core = true;
                break;
            }
            if single_char_of(text, ps, pe)
                .map(is_leading_word_punct)
                .unwrap_or(false)
            {
                peek += 1;
            } else {
                break;
            }
        }
        if !found_core {
            return first_idx;
        }
        idx = peek;
    }

    let mut ended_at_break_after = false;
    while idx < cluster_count {
        let cs = boundaries[idx];
        let ce = boundaries[idx + 1];
        if is_cluster_western_word(text, cs, ce) {
            idx += 1;
            continue;
        }
        if let Some(ch) = single_char_of(text, cs, ce) {
            if is_break_after_char(ch)
                && idx + 1 < cluster_count
                && is_cluster_western_word(text, boundaries[idx + 1], boundaries[idx + 2])
            {
                idx += 1;
                ended_at_break_after = true;
                break;
            }
            if (is_word_internal_apostrophe(ch) || is_word_internal_bridge(ch))
                && idx + 1 < cluster_count
                && is_cluster_western_word(text, boundaries[idx + 1], boundaries[idx + 2])
            {
                idx += 1;
                continue;
            }
        }
        break;
    }

    if !ended_at_break_after {
        while idx < cluster_count {
            if single_char_of(text, boundaries[idx], boundaries[idx + 1])
                .map(is_trailing_word_punct)
                .unwrap_or(false)
            {
                idx += 1;
            } else {
                break;
            }
        }
    }

    idx.max(first_idx)
}
