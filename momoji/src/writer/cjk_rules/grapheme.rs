use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete, UnicodeSegmentation};

fn floor_char_boundary(text: &str, byte_idx: usize) -> usize {
    let mut i = byte_idx.min(text.len());
    while i > 0 && !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn is_extended_grapheme_boundary(text: &str, byte_idx: usize) -> bool {
    if byte_idx == 0 || byte_idx == text.len() {
        return true;
    }
    if byte_idx > text.len() || !text.is_char_boundary(byte_idx) {
        return false;
    }
    let mut cursor = GraphemeCursor::new(byte_idx, text.len(), true);
    loop {
        match cursor.is_boundary(text, 0) {
            Ok(is_bound) => return is_bound,
            Err(GraphemeIncomplete::PreContext(n)) if n > 0 => {
                cursor.provide_context(&text[..n], 0);
            }
            Err(_) => return false,
        }
    }
}

/// Snaps an arbitrary UTF-8 byte index backward to the start of its containing
/// Unicode Extended Grapheme Cluster (or `text.len()` if past the end).
pub fn snap_to_cluster_boundary(text: &str, byte_idx: usize) -> usize {
    if byte_idx == 0 || text.is_empty() {
        return 0;
    }
    if byte_idx >= text.len() {
        return text.len();
    }
    let i = floor_char_boundary(text, byte_idx);
    if i == 0 || is_extended_grapheme_boundary(text, i) {
        return i;
    }
    let mut cursor = GraphemeCursor::new(i, text.len(), true);
    loop {
        match cursor.prev_boundary(text, 0) {
            Ok(Some(prev)) => return prev,
            Ok(None) => return 0,
            Err(GraphemeIncomplete::PreContext(n)) if n > 0 => {
                cursor.provide_context(&text[..n], 0);
            }
            Err(_) => return i,
        }
    }
}

/// Returns the exclusive UTF-8 byte end of the Extended Grapheme Cluster containing `byte_idx`.
pub fn next_cluster_end(text: &str, byte_idx: usize) -> usize {
    if byte_idx >= text.len() {
        return text.len();
    }
    let start = snap_to_cluster_boundary(text, byte_idx);
    let mut cursor = GraphemeCursor::new(start, text.len(), true);
    loop {
        match cursor.next_boundary(text, 0) {
            Ok(Some(next)) => return next,
            Ok(None) => return text.len(),
            Err(GraphemeIncomplete::PreContext(n)) if n > 0 => {
                cursor.provide_context(&text[..n], 0);
            }
            Err(_) => return text.len(),
        }
    }
}

/// Returns the UTF-8 byte start of the Extended Grapheme Cluster preceding `byte_idx`
/// (or the start of the current cluster if `byte_idx` is inside a multi-codepoint cluster).
pub fn prev_cluster_start(text: &str, byte_idx: usize) -> usize {
    if byte_idx == 0 || text.is_empty() {
        return 0;
    }
    let i = floor_char_boundary(text, byte_idx);
    if i == 0 {
        return 0;
    }
    let mut cursor = GraphemeCursor::new(i, text.len(), true);
    loop {
        match cursor.prev_boundary(text, 0) {
            Ok(Some(prev)) => return prev,
            Ok(None) => return 0,
            Err(GraphemeIncomplete::PreContext(n)) if n > 0 => {
                cursor.provide_context(&text[..n], 0);
            }
            Err(_) => return 0,
        }
    }
}

pub(super) fn is_newline_cluster(cluster: &str) -> bool {
    matches!(cluster, "\n" | "\r\n" | "\r")
}

/// Collects all UTF-8 byte boundaries of Unicode Extended Grapheme Clusters in a single pass,
/// always starting with `0` and ending with `text.len()`.
pub fn grapheme_boundaries(text: &str) -> Vec<usize> {
    let mut boundaries = Vec::with_capacity(text.len() / 3 + 1);
    for (start, _) in UnicodeSegmentation::grapheme_indices(text, true) {
        boundaries.push(start);
    }
    boundaries.push(text.len());
    boundaries
}

/// Counts user-perceived characters (Unicode Extended Grapheme Clusters).
pub fn grapheme_count(text: &str) -> usize {
    text.graphemes(true).count()
}

/// Truncates `s` to at most `max_graphemes` extended grapheme
/// clusters, replacing the overflow with a trailing `…` (so a
/// truncated result keeps the first `max_graphemes - 1` clusters
/// intact — never splitting NFD kana, IVS sequences, or ZWJ emoji).
/// Scans at most `max_graphemes + 1` clusters.
pub fn truncate_graphemes_with_ellipsis(s: &str, max_graphemes: usize) -> String {
    let mut out = String::new();
    // Byte length of the first `max_graphemes - 1` clusters, recorded
    // during the single scan so overflow truncates without rescanning.
    let mut keep_len = 0usize;
    for (count, cluster) in s.graphemes(true).enumerate() {
        if count == max_graphemes {
            out.truncate(keep_len);
            out.push('…');
            return out;
        }
        out.push_str(cluster);
        if count + 1 == max_graphemes.saturating_sub(1) {
            keep_len = out.len();
        }
    }
    out
}
