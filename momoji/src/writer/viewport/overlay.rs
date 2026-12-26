use super::{LayoutConstraint, WriterTypography};
use crate::kernel::TextMeasurer;
use crate::writer::buffer::{AbsoluteClauseSpan, WriterDocumentBuffer};
use crate::writer::cjk_rules::{snap_to_cluster_boundary, DEFAULT_TYPESET_POLICY};
use crate::writer::inline_text::project_paragraph_with_mode;
use crate::writer::layout::{
    place_horizontal_projected_with_ruby, place_vertical_projected_with_ruby, DynMeasurer,
    HorizontalLayoutSpec, LayoutKey, PaneLayoutCache, ParagraphLayout, PhantomDeletionGap,
};
use std::ops::Range;

/// Neutral clause span DTO for transient inline overlays so `writer`
/// stays completely decoupled from `ime`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InlineClauseSpan {
    pub start_byte: usize,
    pub end_byte: usize,
    pub is_focused: bool,
}

/// Neutral IME inline-composition input consumed by `writer/viewport`.
#[derive(Debug, Clone, Copy)]
pub struct InlineOverlayInput<'a> {
    pub text: &'a str,
    pub cursor_byte: usize,
    pub clause_spans: &'a [InlineClauseSpan],
}

pub struct TransientOverlayRequest<'a> {
    pub buf: &'a WriterDocumentBuffer,
    pub typography: WriterTypography,
    pub inline: Option<InlineOverlayInput<'a>>,
    pub phantom_gap: Option<&'a PhantomDeletionGap>,
    pub constraint: LayoutConstraint,
    pub layout_key: LayoutKey,
}

/// One line-ending-delimited slice of a [`ParagraphPatch::text`]; its byte
/// range is patch-local and its layout is relative to the slice body.
pub struct SubParagraph {
    pub byte_range: Range<usize>,
    pub layout: ParagraphLayout,
    pub sub_start_unit: usize,
}

/// Transient text for one committed paragraph: IME inline text and/or a
/// phantom deletion gap, composed in two steps (IME inline text first, then
/// phantom deletion gap). `clause_spans` and `hidden_range` are patch-local
/// byte offsets.
pub struct ParagraphPatch {
    pub para_idx: usize,
    pub para_id: u64,
    pub para_start_byte: usize,
    pub text: String,
    pub subs: Vec<SubParagraph>,
    pub total_visual_units: usize,
    pub(super) unit_delta: isize,
    pub cursor_rel_byte: usize,
    pub clause_spans: Vec<AbsoluteClauseSpan>,
    hidden_range: Option<Range<usize>>,
}

impl ParagraphPatch {
    pub fn is_hidden_local(&self, local_byte: usize) -> bool {
        self.hidden_range
            .as_ref()
            .is_some_and(|range| local_byte >= range.start && local_byte < range.end)
    }

    /// Maps a patch-local byte offset back to committed-document
    /// coordinates: bytes at/after the hidden range shift back by its
    /// length, then the paragraph's committed start is added. This is
    /// the coordinate space `selection_range` lives in, so selection
    /// highlighting must compare in committed coordinates.
    pub fn committed_byte(&self, local_byte: usize) -> usize {
        let unshifted = match &self.hidden_range {
            Some(range) if local_byte >= range.end => {
                local_byte.saturating_sub(range.end - range.start)
            }
            _ => local_byte,
        };
        self.para_start_byte.saturating_add(unshifted)
    }

    /// Sub-paragraph containing `rel` (patch-local), with the offset inside
    /// that sub-paragraph. A rel inside a line-ending separator resolves to
    /// the following sub-paragraph start (or the previous sub-paragraph end
    /// when rel is the separator start itself).
    pub fn sub_for_rel(&self, rel: usize) -> (&SubParagraph, usize) {
        for sub in &self.subs {
            if rel <= sub.byte_range.end {
                let len = sub.byte_range.end - sub.byte_range.start;
                return (sub, rel.saturating_sub(sub.byte_range.start).min(len));
            }
        }
        let last = self
            .subs
            .last()
            .expect("a patch has at least one sub-paragraph");
        let len = last.byte_range.end - last.byte_range.start;
        (last, len)
    }
}

/// Splits patch text at `\r\n` / `\n` / lone `\r`, mirroring the paragraph
/// scan in `writer/layout/index.rs` (including a trailing empty sub-paragraph
/// after a trailing line ending). The two merge flags drop a phantom empty
/// sub when an inserted `\r`/`\n` actually merges with the neighbouring
/// committed line ending into a single `\r\n` cluster in the composed text.
fn split_patch_ranges(text: &str, merge_leading: bool, merge_trailing: bool) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut ranges = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                let end = if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                    i + 2
                } else {
                    i + 1
                };
                ranges.push(start..i);
                start = end;
                i = end;
            }
            b'\n' => {
                ranges.push(start..i);
                start = i + 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    ranges.push(start..bytes.len());
    if merge_leading && ranges.first().is_some_and(|r| r.start == r.end) {
        ranges.remove(0);
    }
    if merge_trailing && ranges.last().is_some_and(|r| r.start == r.end) {
        ranges.pop();
    }
    if ranges.is_empty() {
        ranges.push(0..0);
    }
    ranges
}

/// All transient patches for one frame (IME and/or phantom gap), sorted by
/// committed paragraph index. At most two patches can exist (one per
/// transient insertion point), so every lookup here is O(1).
pub struct TransientOverlay {
    pub(super) patches: Vec<ParagraphPatch>,
}

impl TransientOverlay {
    pub fn build<M: TextMeasurer + ?Sized>(
        cache: &mut PaneLayoutCache,
        measurer: &mut M,
        req: &TransientOverlayRequest<'_>,
    ) -> Option<Self> {
        let buf = req.buf;
        let typography = req.typography;
        let inline = req.inline;
        let gap = req.phantom_gap.filter(|gap| !gap.hidden_text.is_empty());
        if inline.is_none() && gap.is_none() {
            return None;
        }

        // Step 1: IME inline text inserted at the (snapped) buffer cursor.
        let ime_insert = if inline.is_some() {
            let cursor_global = buf.snap_to_editable_position_at(buf.cursor().min(buf.byte_len()));
            let (para_idx, _) = cache.byte_to_para(cursor_global);
            let info = cache.paragraph_info(para_idx)?;
            let insert_rel = cursor_global
                .saturating_sub(info.para_start_byte)
                .min(info.para_body_end_byte - info.para_start_byte);
            Some((para_idx, insert_rel, cursor_global))
        } else {
            None
        };

        // Step 2: the gap anchor byte is interpreted in display-text
        // coordinates (after the IME insertion), snapped there, and the hidden
        // text is inserted at that point. Map that display position back to
        // (paragraph, step-1-relative offset).
        let phantom_insert = gap.map(|gap| {
            let ime_len = inline.map_or(0, |input| input.text.len());
            let display_len = buf.byte_len().saturating_add(ime_len);
            let pos_raw = gap.anchor_byte.min(display_len);
            if let Some((ime_para, ime_rel, insert_global)) = ime_insert {
                if pos_raw > insert_global && pos_raw < insert_global.saturating_add(ime_len) {
                    return (ime_para, ime_rel.saturating_add(pos_raw - insert_global));
                }
                let committed_pos = if pos_raw >= insert_global.saturating_add(ime_len) {
                    pos_raw - ime_len
                } else {
                    pos_raw
                };
                let (para_idx, _) = cache.byte_to_para(committed_pos.min(buf.byte_len()));
                let info = cache
                    .paragraph_info(para_idx)
                    .expect("phantom paragraph must exist");
                let rel_step1 = if para_idx == ime_para {
                    pos_raw.saturating_sub(info.para_start_byte)
                } else {
                    committed_pos.saturating_sub(info.para_start_byte)
                };
                (para_idx, rel_step1)
            } else {
                let (para_idx, _) = cache.byte_to_para(pos_raw.min(buf.byte_len()));
                let info = cache
                    .paragraph_info(para_idx)
                    .expect("phantom paragraph must exist");
                (para_idx, pos_raw.saturating_sub(info.para_start_byte))
            }
        });

        let committed_cursor = buf.snap_to_editable_position_at(buf.cursor().min(buf.byte_len()));
        let (committed_cursor_para, _) = cache.byte_to_para(committed_cursor);

        let mut affected: Vec<usize> = Vec::new();
        if let Some((para_idx, _, _)) = ime_insert {
            affected.push(para_idx);
        }
        if let Some((para_idx, _)) = phantom_insert {
            if !affected.contains(&para_idx) {
                affected.push(para_idx);
            }
        }
        affected.sort_unstable();

        let mut patches = Vec::with_capacity(affected.len());
        for para_idx in affected {
            let info = cache.paragraph_info(para_idx)?;
            let committed_units = cache
                .ensure_paragraph_layout_buf(buf, para_idx, measurer)
                .visual_units as usize;
            let body_cow = buf.slice_cow(info.para_start_byte..info.para_body_end_byte);
            let body: &str = &body_cow;
            let is_ime_para = ime_insert.is_some_and(|(p, _, _)| p == para_idx);
            let is_phantom_para = phantom_insert.is_some_and(|(p, _)| p == para_idx);

            // Step-1 text: committed body with IME inline text inserted.
            let (mut text, mut clause_spans) = if is_ime_para {
                let ime = inline.expect("ime_insert implies inline input");
                let (_, insert_rel, _) = ime_insert.unwrap();
                let mut text = String::with_capacity(body.len() + ime.text.len());
                text.push_str(&body[..insert_rel]);
                text.push_str(ime.text);
                text.push_str(&body[insert_rel..]);
                let spans = ime
                    .clause_spans
                    .iter()
                    .map(|span| AbsoluteClauseSpan {
                        start_byte: insert_rel + span.start_byte,
                        end_byte: insert_rel + span.end_byte,
                        is_focused: span.is_focused,
                    })
                    .collect();
                (text, spans)
            } else {
                (body.to_string(), Vec::new())
            };

            let cursor_rel_step1: Option<usize> = if is_ime_para {
                let ime = inline.expect("ime_insert implies inline input");
                let (_, insert_rel, _) = ime_insert.unwrap();
                let raw = insert_rel.saturating_add(ime.cursor_byte);
                Some(snap_to_cluster_boundary(&text, raw.min(text.len())))
            } else if inline.is_none() && committed_cursor_para == para_idx {
                Some(committed_cursor.saturating_sub(info.para_start_byte))
            } else {
                None
            };

            // Step 2: insert the phantom hidden text at its step-1 offset.
            let mut hidden_range: Option<Range<usize>> = None;
            let mut cursor_rel_byte = cursor_rel_step1.unwrap_or(0);
            if is_phantom_para {
                let gap = gap.expect("phantom patch requires a gap");
                let (_, rel_raw) = phantom_insert.unwrap();
                let rel = snap_to_cluster_boundary(&text, rel_raw.min(text.len()));
                let hidden_len = gap.hidden_text.len();
                for span in &mut clause_spans {
                    if span.start_byte >= rel {
                        span.start_byte = span.start_byte.saturating_add(hidden_len);
                    }
                    if span.end_byte > rel {
                        span.end_byte = span.end_byte.saturating_add(hidden_len);
                    }
                }
                text.insert_str(rel, &gap.hidden_text);
                hidden_range = Some(rel..rel.saturating_add(hidden_len));
                if let Some(step1_cursor) = cursor_rel_step1 {
                    cursor_rel_byte =
                        if step1_cursor > rel || (step1_cursor == rel && gap.cursor_at_gap_end) {
                            step1_cursor.saturating_add(hidden_len)
                        } else {
                            step1_cursor
                        };
                }
            }

            let terminator = buf.slice_cow(info.para_body_end_byte..info.para_end_byte);
            let merge_trailing = text.ends_with('\r') && terminator.as_ref() == "\n";
            let merge_leading = if para_idx > 0 && text.starts_with('\n') {
                let prev = cache
                    .paragraph_info(para_idx - 1)
                    .expect("previous paragraph");
                buf.slice_cow(prev.para_body_end_byte..prev.para_end_byte)
                    .as_ref()
                    == "\r"
            } else {
                false
            };

            let ranges = split_patch_ranges(&text, merge_leading, merge_trailing);
            let mut subs = Vec::with_capacity(ranges.len());
            let mut sub_start_unit = 0usize;
            for range in ranges {
                let sub_text = &text[range.clone()];
                let projected =
                    project_paragraph_with_mode(sub_text, req.layout_key.projection_mode());
                let layout = match req.constraint {
                    LayoutConstraint::Vertical { rows_per_col } => {
                        place_vertical_projected_with_ruby(
                            &projected,
                            rows_per_col,
                            &DEFAULT_TYPESET_POLICY,
                            req.layout_key.ruby_font_scale(),
                        )
                    }
                    LayoutConstraint::Horizontal { max_width } => {
                        let mut dyn_measurer = DynMeasurer(measurer);
                        place_horizontal_projected_with_ruby(
                            &projected,
                            HorizontalLayoutSpec {
                                max_width,
                                font_family: typography.family,
                                font_size_px: typography.font_size_px,
                                font_weight: typography.weight_level,
                            },
                            &DEFAULT_TYPESET_POLICY,
                            &mut dyn_measurer,
                            req.layout_key.ruby_font_scale(),
                        )
                    }
                };
                let visual_units = layout.visual_units as usize;
                subs.push(SubParagraph {
                    byte_range: range,
                    layout,
                    sub_start_unit,
                });
                sub_start_unit = sub_start_unit.saturating_add(visual_units);
            }
            let total_visual_units = sub_start_unit.max(1);
            patches.push(ParagraphPatch {
                para_idx,
                para_id: info.para_id,
                para_start_byte: info.para_start_byte,
                text,
                subs,
                total_visual_units,
                unit_delta: total_visual_units as isize - committed_units as isize,
                cursor_rel_byte,
                clause_spans,
                hidden_range,
            });
        }

        if patches.is_empty() {
            None
        } else {
            debug_assert!(patches.windows(2).all(|w| w[0].para_idx < w[1].para_idx));
            Some(Self { patches })
        }
    }

    pub fn patch_for_para(&self, para_idx: usize) -> Option<&ParagraphPatch> {
        self.patches.iter().find(|patch| patch.para_idx == para_idx)
    }

    pub(super) fn total_delta(&self) -> isize {
        self.patches
            .iter()
            .fold(0isize, |acc, patch| acc.saturating_add(patch.unit_delta))
    }

    pub(super) fn delta_before_para(&self, para_idx: usize) -> isize {
        self.patches
            .iter()
            .filter(|patch| patch.para_idx < para_idx)
            .fold(0isize, |acc, patch| acc.saturating_add(patch.unit_delta))
    }
}
