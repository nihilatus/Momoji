use super::grapheme::is_newline_cluster;
use crate::writer::inline_text::VisibleCluster;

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

pub fn is_breaking_space_cluster(cluster: &str) -> bool {
    matches!(cluster, " " | "\t")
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

fn single_char_of_cluster(cluster: &str) -> Option<char> {
    let mut it = cluster.chars();
    let c = it.next()?;
    if it.next().is_none() {
        Some(c)
    } else {
        None
    }
}

fn is_cluster_western_word(cluster: &str) -> bool {
    cluster.chars().next().is_some_and(is_western_word_char)
}

/// Returns the exclusive cluster index (into `clusters`) of the indivisible
/// layout unit starting at cluster `start_idx`.
pub fn next_word_unit_cluster_end(clusters: &[VisibleCluster<'_>], start_idx: usize) -> usize {
    let cluster_count = clusters.len();
    if start_idx >= cluster_count {
        return cluster_count;
    }
    let first_idx = start_idx + 1;
    let first = clusters[start_idx].text;
    if is_newline_cluster(first) {
        return first_idx;
    }
    if let Some(ch) = single_char_of_cluster(first) {
        if matches!(ch, ' ' | '\t') {
            return first_idx;
        }
    }

    let mut idx = start_idx;
    if !is_cluster_western_word(clusters[idx].text) {
        let Some(ch) = single_char_of_cluster(clusters[idx].text) else {
            return first_idx;
        };
        if !is_leading_word_punct(ch) {
            return first_idx;
        }
        let mut peek = first_idx;
        let mut found_core = false;
        while peek < cluster_count {
            let text = clusters[peek].text;
            if is_cluster_western_word(text) {
                found_core = true;
                break;
            }
            if single_char_of_cluster(text).is_some_and(is_leading_word_punct) {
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
        let text = clusters[idx].text;
        if is_cluster_western_word(text) {
            idx += 1;
            continue;
        }
        if let Some(ch) = single_char_of_cluster(text) {
            if is_break_after_char(ch)
                && idx + 1 < cluster_count
                && is_cluster_western_word(clusters[idx + 1].text)
            {
                idx += 1;
                ended_at_break_after = true;
                break;
            }
            if (is_word_internal_apostrophe(ch) || is_word_internal_bridge(ch))
                && idx + 1 < cluster_count
                && is_cluster_western_word(clusters[idx + 1].text)
            {
                idx += 1;
                continue;
            }
        }
        break;
    }

    if !ended_at_break_after {
        while idx < cluster_count {
            if single_char_of_cluster(clusters[idx].text).is_some_and(is_trailing_word_punct) {
                idx += 1;
            } else {
                break;
            }
        }
    }

    idx.max(first_idx)
}
