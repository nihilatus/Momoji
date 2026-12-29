//! Pure leaf helpers and limits shared by auto-ruby formatting, IME ruby
//! overlay editing, and the furigana edit surface.

use unicode_segmentation::UnicodeSegmentation;

/// Maximum Extended Grapheme Clusters allowed in a Ruby base span.
pub(in crate::app) const MAX_RUBY_BASE_GRAPHEMES: usize = 32;

/// Maximum Extended Grapheme Clusters allowed inside `FuriganaEditState.reading_input`.
pub(in crate::app) const MAX_RUBY_READING_GRAPHEMES: usize = 64;

/// Strips line breaks and inline ruby delimiters so secondary furigana text
/// can never corrupt `｜base《reading》` syntax.
pub(in crate::app) fn sanitize_ruby_text(text: &str) -> String {
    text.chars()
        .filter(|&c| !matches!(c, '\n' | '\r' | '｜' | '《' | '》'))
        .collect()
}

/// Truncates `text` to at most `max_graphemes` Extended Grapheme Clusters.
pub(in crate::app) fn truncate_to_grapheme_limit(text: &str, max_graphemes: usize) -> String {
    match text.grapheme_indices(true).nth(max_graphemes) {
        Some((byte_idx, _)) => text[..byte_idx].to_string(),
        None => text.to_string(),
    }
}
