mod grapheme;
mod metrics;
mod profile;
mod roles;
mod word;

/// Unicode Variation Selector (SVS / IVS) predicate (single
/// definition lives in `sys_util` and is shared with `render`).
pub use crate::sys_util::is_variation_selector;
pub use grapheme::{
    grapheme_boundaries, grapheme_count, next_cluster_end, prev_cluster_start,
    snap_to_cluster_boundary, truncate_graphemes_with_ellipsis,
};
pub use metrics::{
    compute_genko_grid, compute_genko_grid_with_mode, compute_page_numbers,
    measure_projected_paragraph, measure_projected_paragraph_with_cols, measure_single_paragraph,
    measure_single_paragraph_with_config, measure_text, measure_text_with_config, page_step_next,
    page_step_prev, SingleParagraphMetrics, TextMetrics, TextMetricsConfig, GENKO_CELLS_PER_SHEET,
    GENKO_COLS, GENKO_LINES_PER_SHEET,
};
pub use profile::{
    vertical_glyph_offset_for_profile, TypesetProfile, TYPESET_PROFILE_JA, TYPESET_PROFILE_ZH_TW,
};
pub use roles::{
    char_roles, char_roles_for_cluster, is_inseparable_pair, is_line_start_prohibited,
    map_for_vertical, vertical_glyph_offset, CharRoles, TypesetMetrics, TypesetPolicy,
    VerticalGlyph, DEFAULT_TYPESET_METRICS, DEFAULT_TYPESET_POLICY, HANGING_ALLOWED,
    HORIZONTAL_FIRST_LINE_BASELINE_RATIO, HORIZONTAL_RUBY_DESCENDER_RATIO,
    HORIZONTAL_RUBY_GAP_RATIO, INSEPARABLE, NO_LINE_END, NO_LINE_START, ROTATE_VERTICAL,
    RUBY_VERTICAL_CELL_STEP_RATIO, SMALL_KANA, UPPER_RIGHT_PUNCT,
    VERTICAL_FIRST_COL_RIGHT_INSET_RATIO, VERTICAL_RUBY_GAP_RATIO,
};
pub use word::{
    detect_heading_level, is_breaking_space_cluster, is_western_word_char,
    next_word_unit_cluster_end,
};

#[cfg(test)]
mod tests;
