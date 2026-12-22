use std::borrow::Cow;
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete, UnicodeSegmentation};

/// Standard 400-character Japanese manuscript paper (400字詰原稿用紙: 20 chars × 20 lines).
pub const GENKO_COLS: usize = 20;
pub const GENKO_LINES_PER_SHEET: usize = 20;
pub const GENKO_CELLS_PER_SHEET: usize = GENKO_COLS * GENKO_LINES_PER_SHEET;

/// Unicode Variation Selector (SVS / IVS) predicate (single
/// definition lives in `sys_util` and is shared with `render`).
pub use crate::sys_util::is_variation_selector;

/// Zero-dependency per-character typesetting roles. One
/// classification ([`char_roles`]) drives line-start/line-end
/// kinsoku, hanging punctuation, inseparable pairs, small-kana and
/// upper-right shifts, and vertical rotation, so the legacy
/// duplicated character lists in this file cannot drift apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CharRoles(u8);

impl CharRoles {
    pub const NO_LINE_START: Self = Self(1 << 0);
    pub const NO_LINE_END: Self = Self(1 << 1);
    pub const HANGING_ALLOWED: Self = Self(1 << 2);
    pub const INSEPARABLE: Self = Self(1 << 3);
    pub const SMALL_KANA: Self = Self(1 << 4);
    pub const UPPER_RIGHT_PUNCT: Self = Self(1 << 5);
    pub const ROTATE_VERTICAL: Self = Self(1 << 6);

    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl std::ops::BitOr for CharRoles {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

pub const NO_LINE_START: CharRoles = CharRoles::NO_LINE_START;
pub const NO_LINE_END: CharRoles = CharRoles::NO_LINE_END;
pub const HANGING_ALLOWED: CharRoles = CharRoles::HANGING_ALLOWED;
pub const INSEPARABLE: CharRoles = CharRoles::INSEPARABLE;
pub const SMALL_KANA: CharRoles = CharRoles::SMALL_KANA;
pub const UPPER_RIGHT_PUNCT: CharRoles = CharRoles::UPPER_RIGHT_PUNCT;
pub const ROTATE_VERTICAL: CharRoles = CharRoles::ROTATE_VERTICAL;

/// Classifies one character's typesetting roles. `SMALL_KANA`
/// includes the obsolete small `ヵ`/`ヶ` kept from both legacy
/// lists (line-start prohibition and small-kana shift), so the
/// consolidation is behavior-preserving.
pub const fn char_roles(ch: char) -> CharRoles {
    let mut bits = 0u8;
    // Subsets of NO_LINE_START are classified once and unioned in,
    // so the small-kana / hanging / inseparable lists appear only
    // here instead of being repeated in the line-start match.
    let small_kana = matches!(
        ch,
        'ぁ' | 'ぃ'
            | 'ぅ'
            | 'ぇ'
            | 'ぉ'
            | 'っ'
            | 'ゃ'
            | 'ゅ'
            | 'ょ'
            | 'ゎ'
            | 'ァ'
            | 'ィ'
            | 'ゥ'
            | 'ェ'
            | 'ォ'
            | 'ッ'
            | 'ャ'
            | 'ュ'
            | 'ョ'
            | 'ヮ'
            | 'ヵ'
            | 'ヶ'
    );
    let hanging_allowed = matches!(ch, '。' | '、' | '，' | '．');
    let inseparable = matches!(ch, '…' | '⋯' | '‥' | '―' | '—');
    if matches!(
        ch,
        '」' | '』'
            | '）'
            | ')'
            | '】'
            | '》'
            | '〉'
            | '〕'
            | '｝'
            | 'ー'
            | '！'
            | '？'
            | '!'
            | '?'
    ) || small_kana
        || hanging_allowed
        || inseparable
    {
        bits |= NO_LINE_START.0;
    }
    if matches!(ch, '「' | '『' | '（' | '【' | '《' | '〈' | '〔' | '｛') {
        bits |= NO_LINE_END.0;
    }
    if hanging_allowed {
        bits |= HANGING_ALLOWED.0;
    }
    if inseparable {
        bits |= INSEPARABLE.0;
    }
    if small_kana {
        bits |= SMALL_KANA.0;
    }
    if matches!(ch, '、' | '。' | '，' | '．' | '｡' | '､') {
        bits |= UPPER_RIGHT_PUNCT.0;
    }
    let cp = ch as u32;
    if matches!(
        ch,
        'ー' | '―'
            | '—'
            | '─'
            | '…'
            | '⋯'
            | '‥'
            | '～'
            | '〜'
            | '~'
            | '-'
            | '＝'
            | '='
            | '：'
            | ':'
            | '；'
            | ';'
            | '←'
            | '→'
            | '↑'
            | '↓'
    ) || (cp >= 0x21 && cp <= 0x7E)
    {
        bits |= ROTATE_VERTICAL.0;
    }
    CharRoles(bits)
}

/// Roles for a whole grapheme cluster: the base character's roles
/// when the rest of the cluster is only variation selectors
/// (mirrors the legacy `is_line_start_prohibited` shape), else empty.
pub fn char_roles_for_cluster(cluster: &str) -> CharRoles {
    let mut it = cluster.chars();
    let Some(ch) = it.next() else {
        return CharRoles(0);
    };
    if !it.all(is_variation_selector) {
        return CharRoles(0);
    }
    char_roles(ch)
}

/// Centralized typesetting geometry ratios/offsets. Every former
/// scattered literal (layout, vertical/horizontal rendering, sleep
/// screen glyph offsets) reads from [`DEFAULT_TYPESET_METRICS`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TypesetMetrics {
    pub vertical_cell_step_ratio: f32,
    pub vertical_col_step_ratio: f32,
    pub horizontal_line_step_ratio: f32,
    pub vertical_upper_right_shift: (f32, f32),
    pub vertical_small_kana_shift: (f32, f32),
    pub horizontal_min_space_ratio: f32,
    pub horizontal_min_glyph_ratio: f32,
    pub horizontal_min_word_ratio: f32,
}

pub const DEFAULT_TYPESET_METRICS: TypesetMetrics = TypesetMetrics {
    vertical_cell_step_ratio: 1.12,
    vertical_col_step_ratio: 1.65,
    horizontal_line_step_ratio: 1.52,
    vertical_upper_right_shift: (0.28, -0.28),
    vertical_small_kana_shift: (0.10, -0.12),
    horizontal_min_space_ratio: 0.28,
    horizontal_min_glyph_ratio: 0.25,
    horizontal_min_word_ratio: 0.22,
};

/// Data-driven line-breaking policy for the layout core. The
/// default keeps one hanging punctuation mark (`ぶら下げ`) and
/// resolves further line-start-prohibited runs by pushing the
/// previous character out （追い出し）.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypesetPolicy {
    pub line_start_kinsoku: bool,
    pub line_end_kinsoku: bool,
    pub inseparable_pairs: bool,
    pub max_hanging_chars: usize,
    pub push_out_kinsoku: bool,
}

pub const DEFAULT_TYPESET_POLICY: TypesetPolicy = TypesetPolicy {
    line_start_kinsoku: true,
    line_end_kinsoku: true,
    inseparable_pairs: true,
    max_hanging_chars: 1,
    push_out_kinsoku: true,
};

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

fn is_newline_cluster(cluster: &str) -> bool {
    matches!(cluster, "\n" | "\r\n" | "\r")
}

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

/// Returns the exclusive cluster index (into `boundaries`) of the indivisible layout unit
/// starting at cluster `start_idx`.
/// [`GraphemeCursor`] scans.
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

#[derive(Debug, Clone)]
pub struct VerticalGlyph<'a> {
    pub text: Cow<'a, str>,
    pub rotate90: bool,
    pub shift_upper_right: bool,
    pub shift_small_kana: bool,
}

/// Pixel offset for a vertical glyph center under `metrics`:
/// upper-right punctuation first, then small kana, else zero.
pub fn vertical_glyph_offset(
    glyph: &VerticalGlyph<'_>,
    font_size_px: f32,
    metrics: &TypesetMetrics,
) -> (f32, f32) {
    if glyph.shift_upper_right {
        (
            font_size_px * metrics.vertical_upper_right_shift.0,
            font_size_px * metrics.vertical_upper_right_shift.1,
        )
    } else if glyph.shift_small_kana {
        (
            font_size_px * metrics.vertical_small_kana_shift.0,
            font_size_px * metrics.vertical_small_kana_shift.1,
        )
    } else {
        (0.0, 0.0)
    }
}

pub fn is_line_start_prohibited(cluster: &str) -> bool {
    char_roles_for_cluster(cluster).contains(NO_LINE_START)
}

pub fn map_for_vertical(cluster: &str) -> VerticalGlyph<'_> {
    let mut it = cluster.chars();
    let Some(ch) = it.next() else {
        return VerticalGlyph {
            text: Cow::Borrowed(""),
            rotate90: false,
            shift_upper_right: false,
            shift_small_kana: false,
        };
    };
    if it.next().is_some() {
        return VerticalGlyph {
            text: Cow::Borrowed(cluster),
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
            text: Cow::Borrowed(p),
            rotate90: false,
            shift_upper_right: false,
            shift_small_kana: false,
        };
    }

    let roles = char_roles(ch);
    let rotate = roles.contains(ROTATE_VERTICAL);
    let shift_upper_right = roles.contains(UPPER_RIGHT_PUNCT);
    let shift_small_kana = roles.contains(SMALL_KANA);

    VerticalGlyph {
        text: Cow::Borrowed(cluster),
        rotate90: rotate,
        shift_upper_right,
        shift_small_kana,
    }
}

/// Separated text measurements distinguishing internal UTF-8 bytes,
/// user-perceived grapheme clusters, and 400-char genkō-yōshi grid cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextMetrics {
    /// Internal storage length in UTF-8 bytes.
    pub utf8_bytes: usize,
    /// User-perceived character count (Extended Grapheme Clusters, including line breaks).
    pub grapheme_count: usize,
    /// User-perceived character count excluding line breaks (`\n`, `\r\n`, `\r`).
    pub visible_grapheme_count: usize,
    /// Equivalent cells on 20×20 genkō-yōshi (including newline padding and half-width pairing).
    pub genko_cells: usize,
    /// Occupied lines on 20-column genkō-yōshi.
    pub genko_lines: usize,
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

fn is_halfwidth_grapheme(cluster: &str) -> bool {
    let mut it = cluster.chars();
    let Some(ch) = it.next() else {
        return false;
    };
    if it.next().is_some() {
        return false;
    }
    let cp = ch as u32;
    (0x20..=0x7E).contains(&cp) || (0xFF61..=0xFF9F).contains(&cp)
}

fn line_genko_cells(line: &str, pair_halfwidth: bool) -> usize {
    if !pair_halfwidth {
        return line.graphemes(true).count();
    }
    let mut cells = 0usize;
    let mut half_run = 0usize;
    for g in line.graphemes(true) {
        if is_halfwidth_grapheme(g) {
            half_run += 1;
        } else {
            if half_run > 0 {
                cells += half_run.div_ceil(2);
                half_run = 0;
            }
            cells += 1;
        }
    }
    if half_run > 0 {
        cells += half_run.div_ceil(2);
    }
    cells
}

/// Computes `(genko_cells, genko_lines)` for a genkō-yōshi grid of `cols` columns per line.
///
/// - Each line terminated by a newline consumes full rows (`ceil(line_cells / cols)`, min 1 row).
/// - The final line without a trailing newline adds its occupied cells without padding empty trailing cells.
/// - When `pair_halfwidth` is true, consecutive single-codepoint half-width graphemes pack 2 per cell.
pub fn compute_genko_grid(text: &str, cols: usize, pair_halfwidth: bool) -> (usize, usize) {
    if text.is_empty() {
        return (0, 0);
    }
    let cols = cols.max(1);
    let mut total_cells = 0usize;
    let mut total_lines = 0usize;

    let mut iter = text.split('\n').peekable();
    while let Some(raw_line) = iter.next() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let line_cells = line_genko_cells(line, pair_halfwidth);
        let has_next_line = iter.peek().is_some();

        if has_next_line {
            let rows = line_cells.div_ceil(cols).max(1);
            total_lines += rows;
            total_cells += rows * cols;
        } else if line_cells > 0 {
            let rows = line_cells.div_ceil(cols);
            total_lines += rows;
            total_cells += line_cells;
        }
    }

    (total_cells, total_lines)
}

/// Per-paragraph measurements produced by a single grapheme traversal.
/// Mirrors exactly what [`measure_text`] / [`compute_genko_grid`] would
/// attribute to one `\n`-terminated (or final) paragraph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SingleParagraphMetrics {
    pub grapheme_count: usize,
    pub visible_grapheme_count: usize,
    /// Genkō cells occupied by the paragraph body (half-width pairing applied,
    /// trailing lone `\r` of a final paragraph excluded like [`compute_genko_grid`]).
    pub line_cells: usize,
    pub genko_cells: usize,
    pub genko_lines: usize,
}

/// Measures one paragraph in a single grapheme pass.
///
/// `raw_para_with_nl` is the paragraph including its terminator;
/// `nl_len` is 0 (final paragraph without `\n`), 1 (`\n`) or 2 (`\r\n`).
/// For `nl_len >= 1` this is equivalent to `has_next_line == true` in
/// [`compute_genko_grid`]; for `nl_len == 0` it matches the final-line rules.
pub fn measure_single_paragraph(raw_para_with_nl: &str, nl_len: u8) -> SingleParagraphMetrics {
    let body_len = raw_para_with_nl.len() - (nl_len as usize).min(raw_para_with_nl.len());
    let mut grapheme_count = 0usize;
    let mut visible_grapheme_count = 0usize;
    let mut line_cells = 0usize;
    let mut half_run = 0usize;
    for (idx, cluster) in raw_para_with_nl.grapheme_indices(true) {
        grapheme_count += 1;
        if !is_newline_cluster(cluster) {
            visible_grapheme_count += 1;
        }
        // The terminator cluster(s) at/after `body_len` never occupy genkō cells.
        if idx >= body_len {
            continue;
        }
        if is_halfwidth_grapheme(cluster) {
            half_run += 1;
        } else {
            if half_run > 0 {
                line_cells += half_run.div_ceil(2);
                half_run = 0;
            }
            line_cells += 1;
        }
    }
    if half_run > 0 {
        line_cells += half_run.div_ceil(2);
    }
    // Final paragraph: `compute_genko_grid` strips one trailing `\r`, whose
    // cell contribution is exactly 1 (it flushed any half-width run first).
    if nl_len == 0 && raw_para_with_nl.ends_with('\r') && line_cells > 0 {
        line_cells -= 1;
    }
    let (genko_cells, genko_lines) = if nl_len >= 1 {
        let lines = line_cells.div_ceil(GENKO_COLS).max(1);
        (lines * GENKO_COLS, lines)
    } else if line_cells > 0 {
        (line_cells, line_cells.div_ceil(GENKO_COLS))
    } else {
        (0, 0)
    };
    SingleParagraphMetrics {
        grapheme_count,
        visible_grapheme_count,
        line_cells,
        genko_cells,
        genko_lines,
    }
}

/// Computes UTF-8 byte length, grapheme counts, and genkō-yōshi metrics in one call.
pub fn measure_text(text: &str) -> TextMetrics {
    let mut total_graphemes = 0usize;
    let mut visible_graphemes = 0usize;
    for g in text.graphemes(true) {
        total_graphemes += 1;
        if !is_newline_cluster(g) {
            visible_graphemes += 1;
        }
    }
    let (cells, lines) = compute_genko_grid(text, GENKO_COLS, true);
    TextMetrics {
        utf8_bytes: text.len(),
        grapheme_count: total_graphemes,
        visible_grapheme_count: visible_graphemes,
        genko_cells: cells,
        genko_lines: lines,
    }
}

/// Formats 400-character genkō-yōshi sheets from a **genkō-yōshi cell count** (not raw `chars().count()`).
pub fn format_genko_sheets(genko_cells: usize) -> String {
    format!("{:.1}", genko_cells as f64 / GENKO_CELLS_PER_SHEET as f64)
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
    let current_page = if start_unit.saturating_add(safe_per_page) >= safe_total {
        total_pages
    } else {
        ((start_unit / safe_per_page) + 1).clamp(1, total_pages)
    };
    (current_page, total_pages)
}

#[cfg(test)]
mod tests;
