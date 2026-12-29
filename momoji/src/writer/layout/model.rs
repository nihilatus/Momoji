use crate::kernel::{WriterFontFamily, WritingDirection};
use crate::writer::cjk_rules::{
    char_roles_for_cluster, is_inseparable_pair, next_word_unit_cluster_end,
    snap_to_cluster_boundary, TypesetPolicy, DEFAULT_TYPESET_POLICY, NO_LINE_END,
};
use crate::writer::inline_text::{InlineProjectionMode, VisibleCluster};
use std::borrow::Cow;

/// Default Ruby reading font scale relative to the base glyph size (exact 二分ルビ).
pub const DEFAULT_RUBY_FONT_SCALE: f32 = 0.50;
/// Default Ruby reading font scale in permille (matches [`DEFAULT_RUBY_FONT_SCALE`]).
pub const DEFAULT_RUBY_SCALE_PERMILLE: u16 = 500;

/// Direction of a cursor movement request, decoupled from hardware key
/// codes so the writer layout core never depends on the IME/input layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorMoveDirection {
    Up,
    Down,
    Left,
    Right,
}

/// Bundled horizontal layout parameters for projected paragraph layout APIs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HorizontalLayoutSpec {
    pub max_width: f32,
    pub font_family: WriterFontFamily,
    pub font_size_px: f32,
    pub font_weight: i8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LayoutKey {
    pub direction: WritingDirection,
    pub font_family: WriterFontFamily,
    pub font_size_px: u16,
    pub font_weight: i8,
    /// Vertical: rows per column. Horizontal: exact `f32::to_bits()` max width.
    pub constraint_bits: u32,
    /// Ruby font-size scale in permille (`0` disables Ruby / `Plain` mode;
    /// `DEFAULT_RUBY_SCALE_PERMILLE` = `500` enables `ExplicitRuby` overlay).
    pub ruby_scale_permille: u16,
    pub policy: TypesetPolicy,
}

impl LayoutKey {
    pub fn vertical(rows_per_col: usize) -> Self {
        Self {
            direction: WritingDirection::VerticalRl,
            // Vertical layout does not measure glyphs, so normalize irrelevant key fields.
            font_family: WriterFontFamily::Mincho,
            font_size_px: 0,
            font_weight: 0,
            constraint_bits: u32::try_from(rows_per_col.max(1)).unwrap_or(u32::MAX),
            ruby_scale_permille: DEFAULT_RUBY_SCALE_PERMILLE,
            policy: DEFAULT_TYPESET_POLICY,
        }
    }

    pub fn horizontal(
        max_width: f32,
        font_family: WriterFontFamily,
        font_size_px: f32,
        font_weight: i8,
    ) -> Self {
        Self {
            direction: WritingDirection::Horizontal,
            font_family,
            font_size_px: font_size_px.max(0.0).round().min(u16::MAX as f32) as u16,
            font_weight,
            constraint_bits: max_width.to_bits(),
            ruby_scale_permille: DEFAULT_RUBY_SCALE_PERMILLE,
            policy: DEFAULT_TYPESET_POLICY,
        }
    }

    /// Returns the inline projection mode implied by `ruby_scale_permille`.
    pub fn projection_mode(self) -> InlineProjectionMode {
        if self.ruby_scale_permille > 0 {
            InlineProjectionMode::ExplicitRuby
        } else {
            InlineProjectionMode::Plain
        }
    }

    /// Returns the optional Ruby font-size multiplier, or `None` when disabled.
    pub fn ruby_font_scale(self) -> Option<f32> {
        if self.ruby_scale_permille == 0 {
            None
        } else {
            Some(self.ruby_scale_permille as f32 / 1000.0)
        }
    }

    /// Returns a copy of this key with an explicit Ruby scale in permille.
    pub fn with_ruby_scale_permille(mut self, permille: u16) -> Self {
        self.ruby_scale_permille = permille;
        self
    }

    /// Returns a copy of this key with an explicit optional Ruby font-size scale.
    pub fn with_ruby_scale(mut self, scale: Option<f32>) -> Self {
        self.ruby_scale_permille = match scale {
            Some(value) if value.is_finite() && value > 0.0 => {
                (value * 1000.0).round().clamp(1.0, u16::MAX as f32) as u16
            }
            _ => 0,
        };
        self
    }

    /// Returns a copy of this key with an explicit line-breaking policy.
    pub fn with_policy(mut self, policy: TypesetPolicy) -> Self {
        self.policy = policy;
        self
    }

    pub fn horizontal_spec(self) -> HorizontalLayoutSpec {
        debug_assert_eq!(self.direction, WritingDirection::Horizontal);
        HorizontalLayoutSpec {
            max_width: self.max_width(),
            font_family: self.font_family,
            font_size_px: self.font_size(),
            font_weight: self.font_weight,
        }
    }

    pub(super) fn rows_per_col(self) -> usize {
        debug_assert_eq!(self.direction, WritingDirection::VerticalRl);
        self.constraint_bits as usize
    }

    pub(super) fn max_width(self) -> f32 {
        debug_assert_eq!(self.direction, WritingDirection::Horizontal);
        f32::from_bits(self.constraint_bits)
    }

    pub(super) fn font_size(self) -> f32 {
        self.font_size_px as f32
    }
}

/// Paragraph index in `PaneLayoutCache` coordinate space (splits at `\r\n`, `\n`, and lone `\r`).
/// Distinct from [`crate::writer::TreeParaIdx`] (which splits only at `\n`)
/// so mixing the two coordinate spaces fails at compile time.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct LayoutParaIdx(pub usize);

impl LayoutParaIdx {
    #[inline]
    pub const fn get(self) -> usize {
        self.0
    }

    #[inline]
    pub const fn checked_add(self, rhs: usize) -> Option<Self> {
        match self.0.checked_add(rhs) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }

    #[inline]
    pub const fn checked_sub(self, rhs: usize) -> Option<Self> {
        match self.0.checked_sub(rhs) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }

    #[inline]
    pub const fn saturating_add(self, rhs: usize) -> Self {
        Self(self.0.saturating_add(rhs))
    }

    #[inline]
    pub const fn saturating_sub(self, rhs: usize) -> Self {
        Self(self.0.saturating_sub(rhs))
    }

    #[inline]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }

    #[inline]
    pub const fn prev(self) -> Option<Self> {
        match self.0.checked_sub(1) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }

    #[inline]
    pub const fn offset_from(self, base: Self) -> Option<usize> {
        self.0.checked_sub(base.0)
    }
}

impl std::fmt::Display for LayoutParaIdx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewportAnchor {
    pub para_id: u64,
    pub para_idx_hint: LayoutParaIdx,
    pub local_unit: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParagraphInfo {
    pub para_id: u64,
    pub para_version: u64,
    pub para_start_byte: usize,
    pub para_body_end_byte: usize,
    pub para_end_byte: usize,
    pub para_start_unit: usize,
    pub visual_units: usize,
    pub is_exact: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitParaLocation {
    pub para_idx: LayoutParaIdx,
    pub para_start_byte: usize,
    pub para_start_unit: usize,
    pub local_unit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedVerticalChar {
    pub col: usize,
    pub row: usize,
    pub start_byte: usize,
    pub end_byte: usize,
}

impl PlacedVerticalChar {
    pub fn as_str<'a>(&self, content: &'a str) -> &'a str {
        &content[self.start_byte..self.end_byte]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerticalPlacement {
    pub placed: Vec<PlacedVerticalChar>,
    pub stop_cols: Vec<usize>,
    pub stop_rows: Vec<usize>,
    pub total_cols: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlacedHorizontalChar {
    pub line: usize,
    pub x: f32,
    pub w: f32,
    pub start_byte: usize,
    pub end_byte: usize,
}

impl PlacedHorizontalChar {
    pub fn as_str<'a>(&self, content: &'a str) -> &'a str {
        &content[self.start_byte..self.end_byte]
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HorizontalPlacement {
    pub placed: Vec<PlacedHorizontalChar>,
    pub stop_lines: Vec<usize>,
    pub stop_x: Vec<f32>,
    pub total_lines: usize,
}

/// Purely visual placeholder for deleted text during two-stage deferred reflow.
/// Keeps tail characters at their original pixel coordinates until deletion pauses,
/// preventing overlapping E-Ink GC16 ghosting.
#[derive(Debug, Clone)]
pub struct PhantomDeletionGap {
    pub anchor_byte: usize,
    pub hidden_text: String,
    pub cursor_at_gap_end: bool,
}

#[derive(Debug, Clone)]
pub struct PhantomLayoutView<'a> {
    pub layout_content: Cow<'a, str>,
    pub layout_cursor_byte: usize,
    pub hidden_start_byte: usize,
    pub hidden_end_byte: usize,
}

impl<'a> PhantomLayoutView<'a> {
    pub fn build(content: &'a str, cursor_byte: usize, gap: Option<&PhantomDeletionGap>) -> Self {
        let safe_cursor = snap_to_cluster_boundary(content, cursor_byte.min(content.len()));
        let Some(gap) = gap.filter(|g| !g.hidden_text.is_empty()) else {
            return Self {
                layout_content: Cow::Borrowed(content),
                layout_cursor_byte: safe_cursor,
                hidden_start_byte: usize::MAX,
                hidden_end_byte: usize::MAX,
            };
        };
        let anchor = snap_to_cluster_boundary(content, gap.anchor_byte.min(content.len()));
        let hidden_len = gap.hidden_text.len();
        let mut layout_content = String::with_capacity(content.len().saturating_add(hidden_len));
        layout_content.push_str(&content[..anchor]);
        layout_content.push_str(&gap.hidden_text);
        layout_content.push_str(&content[anchor..]);

        let layout_cursor =
            if safe_cursor > anchor || (safe_cursor == anchor && gap.cursor_at_gap_end) {
                safe_cursor + hidden_len
            } else {
                safe_cursor
            };

        Self {
            layout_content: Cow::Owned(layout_content),
            layout_cursor_byte: layout_cursor,
            hidden_start_byte: anchor,
            hidden_end_byte: anchor + hidden_len,
        }
    }

    pub fn has_gap(&self) -> bool {
        self.hidden_start_byte < self.hidden_end_byte
            && self.hidden_end_byte <= self.layout_content.len()
    }

    pub fn is_hidden(&self, byte_idx: usize) -> bool {
        self.has_gap() && byte_idx >= self.hidden_start_byte && byte_idx < self.hidden_end_byte
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerticalClusterStop {
    pub rel_byte: u32,
    pub local_col: u32,
    pub row: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HorizontalClusterStop {
    pub rel_byte: u32,
    pub local_line: u32,
    pub x: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedVerticalItem {
    pub local_col: u32,
    pub row: u32,
    pub rel_start_byte: u32,
    pub rel_end_byte: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlacedHorizontalItem {
    pub local_line: u32,
    pub x: f32,
    pub w: f32,
    pub rel_start_byte: u32,
    pub rel_end_byte: u32,
}

/// Placement entry for one Ruby annotation segment attached to a single
/// column (vertical) or line (horizontal).
/// Vertical `axis_start..axis_end` is in row-cell units from `bounds.top`;
/// horizontal `axis_start..axis_end` is in pixels from `bounds.left`.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedRubyAnnotation {
    pub local_unit: u32,
    pub axis_start: f32,
    pub axis_end: f32,
    pub font_scale: f32,
    pub base_start_byte: u32,
    pub base_end_byte: u32,
    pub ruby_start_byte: u32,
    pub ruby_end_byte: u32,
}

/// Optional side-annotation track attached to [`ParagraphLayout`].
/// Remains `None` on plain paragraphs with zero Ruby spans (zero heap allocation).
#[derive(Debug, Clone, PartialEq)]
pub struct AnnotationTrack {
    pub font_scale: f32,
    pub rubies: Vec<PlacedRubyAnnotation>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParagraphPlaced {
    Vertical {
        placed: Vec<PlacedVerticalItem>,
        /// `placed[unit_starts[u]..unit_starts[u + 1]]` belongs to column `u`.
        unit_starts: Vec<u32>,
        stops: Vec<VerticalClusterStop>,
    },
    Horizontal {
        placed: Vec<PlacedHorizontalItem>,
        /// `placed[unit_starts[u]..unit_starts[u + 1]]` belongs to line `u`.
        unit_starts: Vec<u32>,
        stops: Vec<HorizontalClusterStop>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParagraphLayout {
    pub visual_units: u32,
    pub data: ParagraphPlaced,
    /// Optional zero-reflow Ruby annotation track (`None` when no Ruby spans are present).
    pub annotations: Option<Box<AnnotationTrack>>,
}

impl ParagraphLayout {
    pub fn has_annotations(&self) -> bool {
        self.annotations.is_some()
    }

    pub fn annotations(&self) -> Option<&AnnotationTrack> {
        self.annotations.as_deref()
    }

    pub(super) fn item_count(&self) -> usize {
        match &self.data {
            ParagraphPlaced::Vertical { placed, .. } => placed.len(),
            ParagraphPlaced::Horizontal { placed, .. } => placed.len(),
        }
    }
}

pub(super) fn paragraph_u32(value: usize) -> u32 {
    u32::try_from(value).expect("a paragraph layout exceeds the 32-bit document limit")
}

pub(super) const MAX_OIDASHI_WALKBACK: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PushKind {
    /// Single non-`NO_LINE_START` cluster that may anchor a pushed tail.
    Anchor,
    /// Single `NO_LINE_START` cluster carried along behind an `Anchor`.
    Carry,
    /// Western word cluster, breaking space, or already-pushed tail.
    Barrier,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct PushEntry {
    pub(super) kind: PushKind,
    pub(super) width: f32,
}

/// Returns how many trailing entries (`1..=MAX_OIDASHI_WALKBACK`) to push out
/// (`追い出し`) when a non-hangable `NO_LINE_START` cluster hits a boundary.
/// Purely driven by `entries` so `collect == false` unit measurement matches
/// full placement identically.
pub(super) fn oidashi_push_count(
    entries: &[PushEntry],
    incoming_width: f32,
    max_new_unit_width: Option<f32>,
) -> Option<usize> {
    let len = entries.len();
    if len < 2 {
        return None;
    }
    let mut pushed_width = 0.0f32;
    let mut anchor_idx = len;
    for step in 1..=MAX_OIDASHI_WALKBACK.min(len - 1) {
        let idx = len - step;
        let entry = entries[idx];
        match entry.kind {
            PushKind::Anchor => {
                pushed_width += entry.width;
                anchor_idx = idx;
                break;
            }
            PushKind::Carry => pushed_width += entry.width,
            PushKind::Barrier => return None,
        }
    }
    if anchor_idx >= len || anchor_idx == 0 {
        return None;
    }
    if max_new_unit_width.is_some_and(|max_w| pushed_width + incoming_width > max_w) {
        return None;
    }
    Some(len - anchor_idx)
}

pub(super) const MAX_LINE_END_KINSOKU_RUN: usize = 4;

/// Returns the exclusive cluster index of the indivisible group starting at a
/// `NO_LINE_END` cluster (up to [`MAX_LINE_END_KINSOKU_RUN`] consecutive single
/// opening marks plus the following glyph, inseparable pair, or Western word),
/// or `None` when the run ends at EOF or a newline.
pub(super) fn line_end_kinsoku_group_end(
    clusters: &[VisibleCluster<'_>],
    start_idx: usize,
    policy: &TypesetPolicy,
) -> Option<usize> {
    let len = clusters.len();
    let mut after = start_idx;
    while after < len && after - start_idx < MAX_LINE_END_KINSOKU_RUN {
        let text = clusters[after].text;
        if matches!(text, "\n" | "\r\n" | "\r")
            || next_word_unit_cluster_end(clusters, after) != after + 1
            || !char_roles_for_cluster(text).contains(NO_LINE_END)
        {
            break;
        }
        after += 1;
    }
    if after >= len || matches!(clusters[after].text, "\n" | "\r\n" | "\r") {
        return None;
    }
    let unit_end = next_word_unit_cluster_end(clusters, after);
    if unit_end > after + 1 {
        Some(unit_end)
    } else if policy.inseparable_pairs
        && after + 1 < len
        && is_inseparable_pair(clusters[after].text, clusters[after + 1].text)
    {
        Some(after + 2)
    } else {
        Some(after + 1)
    }
}
