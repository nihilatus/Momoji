use super::metrics::{TextMetricsConfig, GENKO_COLS, GENKO_LINES_PER_SHEET};
use super::roles::{
    TypesetMetrics, TypesetPolicy, VerticalGlyph, DEFAULT_TYPESET_METRICS, DEFAULT_TYPESET_POLICY,
};
use crate::writer::inline_text::InlineProjectionMode;

/// Language- and convention-level typesetting profile shared by layout,
/// buffer initialization, vertical rendering, and app-side Ruby gating.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TypesetProfile {
    pub metrics: TypesetMetrics,
    pub policy: TypesetPolicy,
    pub apply_upper_right_punct_shift: bool,
    pub apply_small_kana_shift: bool,
    pub genko_cols: usize,
    pub genko_lines_per_sheet: usize,
    pub default_projection_mode: InlineProjectionMode,
    pub ruby_features_enabled: bool,
    pub vertical_gsub_lang_tag: Option<[u8; 4]>,
}

impl TypesetProfile {
    pub const fn genko_cells_per_sheet(self) -> usize {
        self.genko_cols.saturating_mul(self.genko_lines_per_sheet)
    }

    pub const fn metrics_config(self) -> TextMetricsConfig {
        TextMetricsConfig::from_profile(&self)
    }
}

impl Default for TypesetProfile {
    fn default() -> Self {
        TYPESET_PROFILE_JA
    }
}

/// Default Japanese manuscript profile (JLREQ defaults and `JAN ` GSUB tag).
pub const TYPESET_PROFILE_JA: TypesetProfile = TypesetProfile {
    metrics: DEFAULT_TYPESET_METRICS,
    policy: DEFAULT_TYPESET_POLICY,
    apply_upper_right_punct_shift: true,
    apply_small_kana_shift: true,
    genko_cols: GENKO_COLS,
    genko_lines_per_sheet: GENKO_LINES_PER_SHEET,
    default_projection_mode: InlineProjectionMode::ExplicitRuby,
    ruby_features_enabled: true,
    vertical_gsub_lang_tag: Some(*b"JAN "),
};

/// Traditional Chinese (CLREQ) reference profile: centered vertical
/// punctuation, no hanging punctuation, plain text projection (avoiding
/// collision with 《書名號》), Ruby features disabled, and `ZHT ` GSUB tag.
pub const TYPESET_PROFILE_ZH_TW: TypesetProfile = TypesetProfile {
    metrics: DEFAULT_TYPESET_METRICS,
    policy: TypesetPolicy {
        max_hanging_chars: 0,
        ..DEFAULT_TYPESET_POLICY
    },
    apply_upper_right_punct_shift: false,
    apply_small_kana_shift: false,
    genko_cols: GENKO_COLS,
    genko_lines_per_sheet: GENKO_LINES_PER_SHEET,
    default_projection_mode: InlineProjectionMode::Plain,
    ruby_features_enabled: false,
    vertical_gsub_lang_tag: Some(*b"ZHT "),
};

/// Pixel offset for a vertical glyph center under `profile`:
/// respects `apply_upper_right_punct_shift` and `apply_small_kana_shift`
/// before reading the corresponding offset ratios from `profile.metrics`.
pub fn vertical_glyph_offset_for_profile(
    glyph: &VerticalGlyph<'_>,
    font_size_px: f32,
    profile: &TypesetProfile,
) -> (f32, f32) {
    if glyph.shift_upper_right && profile.apply_upper_right_punct_shift {
        (
            font_size_px * profile.metrics.vertical_upper_right_shift.0,
            font_size_px * profile.metrics.vertical_upper_right_shift.1,
        )
    } else if glyph.shift_small_kana && profile.apply_small_kana_shift {
        (
            font_size_px * profile.metrics.vertical_small_kana_shift.0,
            font_size_px * profile.metrics.vertical_small_kana_shift.1,
        )
    } else {
        (0.0, 0.0)
    }
}
