//! - **Layer**: Layer 3（文件模型、排版與持久化核心）
//! - **唯一職責**: 維護段落樹與編輯緩衝、內聯投影（`inline_text`）、字簇禁則、直橫排版快取、視窗收斂、兩層差分、草稿與 WAL 持久化。
//! - **禁止事項**: 禁止依賴 `render`／`config`／`ime`、禁止繪製像素或排程存檔、`DocHash`／`byte_len` 永不經過 `inline_text`、禁止可變全域狀態。
//! - **擴充接縫**: 振假名（Ruby）擴充集中於 `inline_text/`、`layout/`（`AnnotationTrack`）、`cjk_rules/metrics.rs` 與 `diff/inline.rs`。

pub mod buffer;
pub mod cjk_rules;
pub mod diff;
pub mod drafts;
pub mod inline_text;
pub mod layout;
pub mod paragraph_tree;
pub(crate) mod save_worker;
pub mod viewport;
pub mod wal;

pub use buffer::{
    translate_position_through_edit, AbsoluteClauseSpan, BufferEdit, WriterDocumentBuffer,
};
pub use cjk_rules::detect_heading_level;
#[allow(unused_imports)] // public re-export surface for drafting callers and tests
pub use cjk_rules::{
    char_roles, char_roles_for_cluster, compute_genko_grid, compute_genko_grid_with_mode,
    compute_page_numbers, map_for_vertical, measure_projected_paragraph,
    measure_projected_paragraph_with_cols, measure_single_paragraph_with_config, measure_text,
    measure_text_with_config, page_step_next, page_step_prev, vertical_glyph_offset,
    vertical_glyph_offset_for_profile, CharRoles, TextMetrics, TextMetricsConfig, TypesetMetrics,
    TypesetPolicy, TypesetProfile, VerticalGlyph, DEFAULT_TYPESET_METRICS, DEFAULT_TYPESET_POLICY,
    GENKO_CELLS_PER_SHEET, GENKO_COLS, GENKO_LINES_PER_SHEET, HANGING_ALLOWED,
    HORIZONTAL_FIRST_LINE_BASELINE_RATIO, HORIZONTAL_RUBY_DESCENDER_RATIO,
    HORIZONTAL_RUBY_GAP_RATIO, INSEPARABLE, NO_LINE_END, NO_LINE_START, ROTATE_VERTICAL,
    RUBY_VERTICAL_CELL_STEP_RATIO, SMALL_KANA, TYPESET_PROFILE_JA, TYPESET_PROFILE_ZH_TW,
    UPPER_RIGHT_PUNCT, VERTICAL_FIRST_COL_RIGHT_INSET_RATIO, VERTICAL_RUBY_GAP_RATIO,
};
pub use paragraph_tree::{
    DocHash, DocumentSnapshot, OutlineEntry, ParaMeta, ParagraphTree, TreeParaIdx, TreeSummary,
};

pub use diff::{
    diff_hunk_index_at, diff_kind_at, diff_paragraph_inline, diff_paragraph_inline_with_stats,
    diff_paragraph_trees, diff_paragraph_trees_timed, diff_projected_paragraph_inline,
    diff_projected_paragraph_inline_with_stats, map_para_across_diff, next_diff_hunk,
    prev_diff_hunk, DiffHunk, DiffKind, DiffTreePerfStats, InlineDiffCache, InlineDiffKey,
    InlineDiffPerfStats, MAX_INLINE_DIFF_CLUSTERS,
};
pub(crate) use drafts::AppendSnapshotToWalArgs;
pub use drafts::{
    DraftRepository, DraftSummary, DraftTreeRecord, RecoveryCandidate, RecoveryKind,
    WalReconcileEvent,
};

pub use inline_text::{
    extract_lookup_target, format_ruby_span, plan_backspace, plan_deletion, plan_forward_delete,
    plan_insert, plan_replacement, project_paragraph, project_paragraph_with_mode,
    sanitize_clipboard_slice, strip_ruby_markup, InlineProjectionMode, InlineRun, LookupTarget,
    PlannedParagraphEdit, ProjectedParagraph, VisibleCluster, VisibleSegment,
};
pub use layout::{
    measure_horizontal_paragraph_units, measure_horizontal_paragraph_units_with_policy,
    measure_horizontal_projected_units_with_measurer, measure_vertical_paragraph_units,
    measure_vertical_paragraph_units_with_policy, measure_vertical_projected_units_with_policy,
    move_cursor_in_projected_horizontal, move_cursor_in_projected_vertical, place_horizontal,
    place_horizontal_paragraph, place_horizontal_paragraph_with_policy,
    place_horizontal_projected_with_measurer, place_horizontal_projected_with_ruby,
    place_horizontal_with_policy, place_vertical, place_vertical_paragraph,
    place_vertical_paragraph_with_policy, place_vertical_projected_with_policy,
    place_vertical_projected_with_ruby, place_vertical_with_policy, AnnotationTrack,
    CursorMoveDirection, HorizontalClusterStop, HorizontalCursorMoveArgs, HorizontalLayoutSpec,
    LayoutKey, LayoutParaIdx, PaneLayoutCache, ParagraphInfo, ParagraphLayout, ParagraphPlaced,
    PhantomDeletionGap, PhantomLayoutView, PlacedHorizontalItem, PlacedRubyAnnotation,
    PlacedVerticalItem, UnitParaLocation, VerticalClusterStop, ViewportAnchor,
    DEFAULT_RUBY_FONT_SCALE, DEFAULT_RUBY_SCALE_PERMILLE,
};
/// Whole-text cursor movement is a test-only reference; production movement
/// uses `PaneLayoutCache::move_cursor_*`.
#[cfg(test)]
pub use layout::{move_cursor_horizontal, move_cursor_vertical_rl};
pub use viewport::{
    horizontal_line_baseline_y, horizontal_line_baseline_y_with_metrics, prepare_visible_window,
    vertical_col_center_x, vertical_col_center_x_with_metrics, virtual_para_start_unit,
    virtual_total_units, virtual_unit_to_para, BodyGeometry, BodyInsets, InlineOverlayInput,
    LayoutConstraint, ParagraphPatch, PreparedCursor, PreparedWindow, SubParagraph,
    TransientOverlay, TransientOverlayRequest, WindowPrepInput, WriterTypography, WriterViewport,
};

#[cfg(test)]
mod tests;
