use super::grapheme::is_newline_cluster;
use super::profile::TypesetProfile;
use crate::writer::inline_text::{
    project_paragraph_with_mode, InlineProjectionMode, ProjectedParagraph,
};
use unicode_segmentation::UnicodeSegmentation;

/// Standard 400-character Japanese manuscript paper (400字詰原稿用紙: 20 chars × 20 lines).
pub const GENKO_COLS: usize = 20;
pub const GENKO_LINES_PER_SHEET: usize = 20;
pub const GENKO_CELLS_PER_SHEET: usize = GENKO_COLS * GENKO_LINES_PER_SHEET;

/// Projection and genkō-grid parameters controlling character and cell counts
/// in `ParagraphTree`, `DraftRepository`, and `cjk_rules::metrics`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextMetricsConfig {
    pub projection_mode: InlineProjectionMode,
    pub genko_cols: usize,
}

impl TextMetricsConfig {
    pub const DEFAULT: Self = Self {
        projection_mode: InlineProjectionMode::ExplicitRuby,
        genko_cols: GENKO_COLS,
    };

    pub const fn from_profile(profile: &TypesetProfile) -> Self {
        Self {
            projection_mode: profile.default_projection_mode,
            genko_cols: profile.genko_cols,
        }
    }

    pub const fn normalized_genko_cols(self) -> usize {
        if self.genko_cols == 0 {
            1
        } else {
            self.genko_cols
        }
    }
}

impl Default for TextMetricsConfig {
    fn default() -> Self {
        Self::DEFAULT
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

/// Computes `(genko_cells, genko_lines)` for a genkō-yōshi grid of `cols` columns per line
/// using the specified inline projection `mode`.
///
/// - Each line terminated by a newline consumes full rows (`ceil(line_cells / cols)`, min 1 row).
/// - The final line without a trailing newline adds its occupied cells without padding empty trailing cells.
/// - When `pair_halfwidth` is true, consecutive single-codepoint half-width graphemes pack 2 per cell.
/// - Line bodies pass through [`project_paragraph_with_mode`] (zero-copy `Cow::Borrowed` in Plain mode).
pub fn compute_genko_grid_with_mode(
    text: &str,
    cols: usize,
    pair_halfwidth: bool,
    mode: InlineProjectionMode,
) -> (usize, usize) {
    if text.is_empty() {
        return (0, 0);
    }
    let cols = cols.max(1);
    let mut total_cells = 0usize;
    let mut total_lines = 0usize;

    let mut iter = text.split('\n').peekable();
    while let Some(raw_line) = iter.next() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let projected = project_paragraph_with_mode(line, mode);
        let line_cells = line_genko_cells(&projected.visible_base_text(), pair_halfwidth);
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

/// Computes `(genko_cells, genko_lines)` for a genkō-yōshi grid of `cols` columns per line.
/// Delegates to [`compute_genko_grid_with_mode`] with [`InlineProjectionMode::ExplicitRuby`].
pub fn compute_genko_grid(text: &str, cols: usize, pair_halfwidth: bool) -> (usize, usize) {
    compute_genko_grid_with_mode(
        text,
        cols,
        pair_halfwidth,
        InlineProjectionMode::ExplicitRuby,
    )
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

/// Measures a projected paragraph body plus its raw line terminator in one pass
/// using the specified `genko_cols`.
///
/// In `Plain` mode [`ProjectedParagraph::visible_base_text`] borrows the raw
/// body with zero allocation. In `ExplicitRuby` mode, markup and readings are
/// excluded from visible grapheme and genkō-yōshi counts.
pub fn measure_projected_paragraph_with_cols(
    projected: &ProjectedParagraph<'_>,
    terminator: &str,
    nl_len: u8,
    genko_cols: usize,
) -> SingleParagraphMetrics {
    let cols = genko_cols.max(1);
    let visible_body = projected.visible_base_text();
    let mut grapheme_count = 0usize;
    let mut visible_grapheme_count = 0usize;
    let mut line_cells = 0usize;
    let mut half_run = 0usize;

    for cluster in visible_body.graphemes(true) {
        grapheme_count += 1;
        if !is_newline_cluster(cluster) {
            visible_grapheme_count += 1;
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
    if nl_len == 0 && visible_body.ends_with('\r') && line_cells > 0 {
        line_cells -= 1;
    }

    // Account for the terminator cluster(s) without genkō cell contribution.
    let term_tail = if visible_body.ends_with('\r') && terminator.starts_with('\n') {
        &terminator[1..]
    } else {
        terminator
    };
    for cluster in term_tail.graphemes(true) {
        grapheme_count += 1;
        if !is_newline_cluster(cluster) {
            visible_grapheme_count += 1;
        }
    }

    let (genko_cells, genko_lines) = if nl_len >= 1 {
        let lines = line_cells.div_ceil(cols).max(1);
        (lines * cols, lines)
    } else if line_cells > 0 {
        (line_cells, line_cells.div_ceil(cols))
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

/// Measures a projected paragraph body plus its raw line terminator in one pass
/// using [`GENKO_COLS`].
pub fn measure_projected_paragraph(
    projected: &ProjectedParagraph<'_>,
    terminator: &str,
    nl_len: u8,
) -> SingleParagraphMetrics {
    measure_projected_paragraph_with_cols(projected, terminator, nl_len, GENKO_COLS)
}

/// Measures one paragraph in a single grapheme pass using `config`.
///
/// `raw_para_with_nl` is the paragraph including its terminator;
/// `nl_len` is 0 (final paragraph without `\n`), 1 (`\n`) or 2 (`\r\n`).
pub fn measure_single_paragraph_with_config(
    raw_para_with_nl: &str,
    nl_len: u8,
    config: TextMetricsConfig,
) -> SingleParagraphMetrics {
    let safe_nl = (nl_len as usize).min(raw_para_with_nl.len());
    let body_len = raw_para_with_nl.len() - safe_nl;
    let projected =
        project_paragraph_with_mode(&raw_para_with_nl[..body_len], config.projection_mode);
    measure_projected_paragraph_with_cols(
        &projected,
        &raw_para_with_nl[body_len..],
        nl_len,
        config.genko_cols,
    )
}

/// Measures one paragraph in a single grapheme pass using [`TextMetricsConfig::DEFAULT`].
pub fn measure_single_paragraph(raw_para_with_nl: &str, nl_len: u8) -> SingleParagraphMetrics {
    measure_single_paragraph_with_config(raw_para_with_nl, nl_len, TextMetricsConfig::DEFAULT)
}

/// Computes UTF-8 byte length (raw bytes), grapheme counts, and genkō-yōshi
/// metrics in one call using `config`. Paragraph bodies pass through
/// [`project_paragraph_with_mode`]; `utf8_bytes` always reflects raw `text.len()`.
pub fn measure_text_with_config(text: &str, config: TextMetricsConfig) -> TextMetrics {
    let bytes = text.as_bytes();
    let mut start = 0usize;
    let mut idx = 0usize;
    let mut grapheme_count = 0usize;
    let mut visible_grapheme_count = 0usize;
    let mut genko_cells = 0usize;
    let mut genko_lines = 0usize;

    while idx < bytes.len() {
        if bytes[idx] == b'\n' {
            let nl_len: u8 = if idx > start && bytes[idx - 1] == b'\r' {
                2
            } else {
                1
            };
            let end = idx + 1;
            let m = measure_single_paragraph_with_config(&text[start..end], nl_len, config);
            grapheme_count += m.grapheme_count;
            visible_grapheme_count += m.visible_grapheme_count;
            genko_cells += m.genko_cells;
            genko_lines += m.genko_lines;
            idx = end;
            start = end;
        } else {
            idx += 1;
        }
    }
    if start < bytes.len() {
        let m = measure_single_paragraph_with_config(&text[start..], 0, config);
        grapheme_count += m.grapheme_count;
        visible_grapheme_count += m.visible_grapheme_count;
        genko_cells += m.genko_cells;
        genko_lines += m.genko_lines;
    }

    TextMetrics {
        utf8_bytes: text.len(),
        grapheme_count,
        visible_grapheme_count,
        genko_cells,
        genko_lines,
    }
}

/// Computes UTF-8 byte length (raw bytes), grapheme counts, and genkō-yōshi
/// metrics using [`TextMetricsConfig::DEFAULT`].
pub fn measure_text(text: &str) -> TextMetrics {
    measure_text_with_config(text, TextMetricsConfig::DEFAULT)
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
