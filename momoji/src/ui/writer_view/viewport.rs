use super::{LayoutConstraint, WriterBodyInput};
use crate::render::SwashFontEngine;
use crate::writer::cjk_rules::snap_to_cluster_boundary;
use crate::writer::{
    page_step_next, page_step_prev, place_horizontal_paragraph, place_vertical_paragraph,
    AbsoluteClauseSpan, LayoutKey, PaneLayoutCache, ParagraphLayout, TextMeasurer,
    UnitParaLocation, ViewportAnchor, WriterDocumentBuffer,
};
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FollowAnchor {
    pub(crate) index_epoch: u64,
    pub(crate) layout_key: Option<LayoutKey>,
    pub(crate) units_per_page: usize,
    pub(crate) anchor: ViewportAnchor,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct AutoFollowTarget {
    pub(super) cursor_para_start_unit: usize,
    pub(super) cursor_unit: usize,
    pub(super) units_per_page: usize,
}

pub(super) fn max_carry_units_for_page(units_per_page: usize) -> usize {
    units_per_page / 5
}

pub struct WriterViewport {
    pub manual_start_unit: Option<usize>,
    pub last_total_units: usize,
    pub last_units_per_page: usize,
    pub last_cursor_start_unit: usize,
    pub last_displayed_start_unit: usize,
    pub last_rows_per_col: usize,
    pub last_horizontal_max_width: f32,
    pub(crate) manual_anchor: Option<ViewportAnchor>,
    pub(crate) pending_manual_unit: Option<usize>,
    pub(crate) follow_anchor: Option<FollowAnchor>,
}

impl Default for WriterViewport {
    fn default() -> Self {
        Self {
            manual_start_unit: None,
            last_total_units: 1,
            last_units_per_page: 1,
            last_cursor_start_unit: 0,
            last_displayed_start_unit: 0,
            last_rows_per_col: 18,
            last_horizontal_max_width: 900.0,
            manual_anchor: None,
            pending_manual_unit: None,
            follow_anchor: None,
        }
    }
}

impl WriterViewport {
    pub fn is_browsing(&self) -> bool {
        self.manual_start_unit.is_some()
    }

    pub fn page_prev(&mut self) -> bool {
        let cur = self
            .manual_start_unit
            .unwrap_or(self.last_displayed_start_unit);
        let next = page_step_prev(cur, self.last_units_per_page);
        if next == cur && self.manual_start_unit.is_some() {
            return false;
        }
        self.manual_start_unit = Some(next);
        self.pending_manual_unit = Some(next);
        true
    }

    pub fn page_next(&mut self) -> bool {
        let cur = self
            .manual_start_unit
            .unwrap_or(self.last_displayed_start_unit);
        let max_start = self
            .last_total_units
            .saturating_sub(self.last_units_per_page);
        if cur > max_start {
            return false;
        }
        let next = page_step_next(cur, self.last_units_per_page, self.last_total_units);
        if next == cur && self.manual_start_unit.is_some() {
            return false;
        }
        self.manual_start_unit = Some(next);
        self.pending_manual_unit = Some(next);
        true
    }

    pub fn reset_to_cursor(&mut self) -> bool {
        self.manual_anchor = None;
        self.pending_manual_unit = None;
        self.manual_start_unit.take().is_some()
    }

    pub fn clear_follow_anchor(&mut self) {
        self.follow_anchor = None;
    }

    pub fn set_manual_start_unit(&mut self, unit: usize) {
        self.manual_start_unit = Some(unit);
        self.pending_manual_unit = Some(unit);
        self.manual_anchor = None;
    }

    pub(crate) fn refresh_after_layout_refinement(&mut self, cache: &PaneLayoutCache) {
        let total_units = cache.total_units();
        self.last_total_units = total_units;
        let max_start = total_units.saturating_sub(self.last_units_per_page.max(1));
        if has_manual_mode(self) {
            if let Some(start) =
                resolve_manual_start_unit(self, cache, None, total_units, self.last_units_per_page)
            {
                self.last_displayed_start_unit = start;
                return;
            }
        }
        if let Some(mut saved) = self.follow_anchor {
            if saved.index_epoch == cache.index_epoch() {
                if let Some((start, resolved_anchor)) = cache.resolve_anchor(saved.anchor) {
                    saved.anchor = resolved_anchor;
                    self.follow_anchor = Some(saved);
                    self.last_displayed_start_unit = start.min(total_units.saturating_sub(1));
                    return;
                }
            }
            self.follow_anchor = None;
        }
        self.last_displayed_start_unit = self.last_cursor_start_unit.min(max_start);
    }
}

/// One line-ending-delimited slice of a [`ParagraphPatch::text`]; its byte
/// range is patch-local and its layout is relative to the slice body.
pub(super) struct SubParagraph {
    pub(super) byte_range: Range<usize>,
    pub(super) layout: ParagraphLayout,
    pub(super) sub_start_unit: usize,
}

/// Transient text for one committed paragraph: IME inline text and/or a
/// phantom deletion gap, in the exact order the legacy two-step composition
/// (`build_display_snapshot` then `PhantomLayoutView::build`) produced.
/// `clause_spans` and `hidden_range` are patch-local byte offsets.
pub(crate) struct ParagraphPatch {
    pub(super) para_idx: usize,
    pub(super) para_id: u64,
    pub(super) para_start_byte: usize,
    pub(super) text: String,
    pub(super) subs: Vec<SubParagraph>,
    pub(super) total_visual_units: usize,
    pub(super) unit_delta: isize,
    pub(super) cursor_rel_byte: usize,
    pub(super) clause_spans: Vec<AbsoluteClauseSpan>,
    pub(super) hidden_range: Option<Range<usize>>,
}

impl ParagraphPatch {
    pub(super) fn is_hidden_local(&self, local_byte: usize) -> bool {
        self.hidden_range
            .as_ref()
            .is_some_and(|range| local_byte >= range.start && local_byte < range.end)
    }

    /// Maps a patch-local byte offset back to committed-document
    /// coordinates: bytes at/after the hidden range shift back by its
    /// length, then the paragraph's committed start is added. This is
    /// the coordinate space `selection_range` lives in, so selection
    /// highlighting must compare in committed coordinates.
    pub(super) fn committed_byte(&self, local_byte: usize) -> usize {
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
    pub(super) fn sub_for_rel(&self, rel: usize) -> (&SubParagraph, usize) {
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
/// scan in `writer/layout_cache.rs` (including a trailing empty sub-paragraph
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
pub(crate) struct TransientOverlay {
    pub(super) patches: Vec<ParagraphPatch>,
}

impl TransientOverlay {
    pub(super) fn build(
        input: &WriterBodyInput<'_>,
        constraint: LayoutConstraint,
        cache: &mut PaneLayoutCache,
        fonts: &mut SwashFontEngine,
    ) -> Option<Self> {
        let buf = input.buf;
        let ime = input.ime;
        let typography = input.typography;
        let composing = ime.is_composing();
        let gap = input.phantom_gap.filter(|gap| !gap.hidden_text.is_empty());
        if !composing && gap.is_none() {
            return None;
        }

        // Step 1 (legacy `build_display_snapshot`): IME inline text inserted
        // at the (snapped) buffer cursor.
        let ime_insert = if composing {
            let cursor_global = buf.snap_to_cluster_boundary_at(buf.cursor().min(buf.byte_len()));
            let (para_idx, _) = cache.byte_to_para(cursor_global);
            let info = cache.paragraph_info(para_idx)?;
            let insert_rel = cursor_global
                .saturating_sub(info.para_start_byte)
                .min(info.para_body_end_byte - info.para_start_byte);
            Some((para_idx, insert_rel, cursor_global))
        } else {
            None
        };

        // Step 2 (legacy `PhantomLayoutView::build`): the gap anchor byte is
        // interpreted in display-text coordinates (after the IME insertion),
        // snapped there, and the hidden text is inserted at that point. Map
        // that display position back to (paragraph, step-1-relative offset).
        let phantom_insert = gap.map(|gap| {
            let ime_len = if composing { ime.inline_text.len() } else { 0 };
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

        let committed_cursor = buf.snap_to_cluster_boundary_at(buf.cursor().min(buf.byte_len()));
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
                .ensure_paragraph_layout_buf(
                    buf,
                    para_idx,
                    &mut |s: &str, fam: crate::config::WriterFontFamily, sz: f32, wt: i8| {
                        fonts.measure_text(s, fam, sz, wt)
                    },
                )
                .visual_units as usize;
            let body_cow = buf.slice_cow(info.para_start_byte..info.para_body_end_byte);
            let body: &str = &body_cow;
            let is_ime_para = ime_insert.is_some_and(|(p, _, _)| p == para_idx);
            let is_phantom_para = phantom_insert.is_some_and(|(p, _)| p == para_idx);

            // Step-1 text: committed body with IME inline text inserted.
            let (mut text, mut clause_spans) = if is_ime_para {
                let (_, insert_rel, _) = ime_insert.unwrap();
                let mut text = String::with_capacity(body.len() + ime.inline_text.len());
                text.push_str(&body[..insert_rel]);
                text.push_str(&ime.inline_text);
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
                let (_, insert_rel, _) = ime_insert.unwrap();
                let raw = insert_rel.saturating_add(ime.inline_cursor_byte);
                Some(snap_to_cluster_boundary(&text, raw.min(text.len())))
            } else if !composing && committed_cursor_para == para_idx {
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
                let layout = match constraint {
                    LayoutConstraint::Vertical { rows_per_col } => {
                        place_vertical_paragraph(sub_text, rows_per_col)
                    }
                    LayoutConstraint::Horizontal { max_width } => place_horizontal_paragraph(
                        sub_text,
                        max_width,
                        typography.font_size_px,
                        |cluster| {
                            fonts.measure_text(
                                cluster,
                                typography.family,
                                typography.font_size_px,
                                typography.weight_level,
                            )
                        },
                    ),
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

    pub(super) fn patch_for_para(&self, para_idx: usize) -> Option<&ParagraphPatch> {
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

pub(super) fn add_unit_delta(value: usize, delta: isize) -> usize {
    if delta >= 0 {
        value.saturating_add(delta as usize)
    } else {
        value.saturating_sub(delta.unsigned_abs())
    }
}

fn committed_from_virtual(value: usize, delta: isize) -> usize {
    // Inverse of `add_unit_delta`.
    if delta >= 0 {
        value.saturating_sub(delta as usize)
    } else {
        value.saturating_add(delta.unsigned_abs())
    }
}

pub(super) fn virtual_total_units(
    cache: &PaneLayoutCache,
    overlay: Option<&TransientOverlay>,
) -> usize {
    add_unit_delta(
        cache.total_units(),
        overlay.map_or(0, |overlay| overlay.total_delta()),
    )
}

pub(super) fn virtual_para_start_unit(
    cache: &PaneLayoutCache,
    overlay: Option<&TransientOverlay>,
    para_idx: usize,
) -> usize {
    let committed = cache.paragraph_info(para_idx).unwrap().para_start_unit;
    match overlay {
        Some(overlay) => add_unit_delta(committed, overlay.delta_before_para(para_idx)),
        None => committed,
    }
}

pub(super) fn virtual_unit_to_para(
    cache: &PaneLayoutCache,
    overlay: Option<&TransientOverlay>,
    global_unit: usize,
) -> UnitParaLocation {
    let Some(overlay) = overlay else {
        return cache.unit_to_para(global_unit);
    };
    let mut delta_before: isize = 0;
    for patch in &overlay.patches {
        let committed_start = cache
            .paragraph_info(patch.para_idx)
            .unwrap()
            .para_start_unit;
        let virtual_start = add_unit_delta(committed_start, delta_before);
        if global_unit < virtual_start {
            let committed_unit = committed_from_virtual(global_unit, delta_before);
            let mut location = cache.unit_to_para(committed_unit);
            location.para_start_unit = add_unit_delta(location.para_start_unit, delta_before);
            return location;
        }
        if global_unit < virtual_start.saturating_add(patch.total_visual_units) {
            return UnitParaLocation {
                para_idx: patch.para_idx,
                para_start_byte: patch.para_start_byte,
                para_start_unit: virtual_start,
                local_unit: global_unit - virtual_start,
            };
        }
        delta_before = delta_before.saturating_add(patch.unit_delta);
    }
    let committed_unit = committed_from_virtual(global_unit, delta_before);
    let mut location = cache.unit_to_para(committed_unit);
    location.para_start_unit = add_unit_delta(location.para_start_unit, delta_before);
    location
}

fn has_manual_mode(viewport: &WriterViewport) -> bool {
    viewport.pending_manual_unit.is_some()
        || viewport.manual_anchor.is_some()
        || viewport.manual_start_unit.is_some()
}

fn resolve_anchor_virtual(
    anchor: ViewportAnchor,
    cache: &PaneLayoutCache,
    overlay: Option<&TransientOverlay>,
) -> Option<(usize, ViewportAnchor)> {
    let patch_anchor = overlay.and_then(|overlay| {
        overlay
            .patches
            .iter()
            .find(|patch| patch.para_id == anchor.para_id)
            .map(|patch| (patch.para_idx, patch.total_visual_units))
    });
    if let Some((para_idx, patch_units)) = patch_anchor {
        let local_unit = anchor.local_unit.min(patch_units.saturating_sub(1));
        let start = virtual_para_start_unit(cache, overlay, para_idx) + local_unit;
        Some((
            start,
            ViewportAnchor {
                para_id: anchor.para_id,
                para_idx_hint: para_idx,
                local_unit,
            },
        ))
    } else {
        cache.resolve_anchor(anchor).map(|(committed, resolved)| {
            let start = add_unit_delta(
                committed,
                overlay.map_or(0, |o| o.delta_before_para(resolved.para_idx_hint)),
            );
            (start, resolved)
        })
    }
}

fn peek_manual_start_unit(
    viewport: &WriterViewport,
    cache: &PaneLayoutCache,
    overlay: Option<&TransientOverlay>,
    total_units: usize,
    units_per_page: usize,
) -> Option<usize> {
    let max_start = total_units.saturating_sub(units_per_page.max(1));
    if let Some(pending) = viewport.pending_manual_unit {
        return Some(pending.min(max_start));
    }
    if let Some(anchor) = viewport.manual_anchor {
        return resolve_anchor_virtual(anchor, cache, overlay)
            .map(|(start, _)| start.min(max_start));
    }
    viewport
        .manual_start_unit
        .map(|manual| manual.min(max_start))
}

fn resolve_manual_start_unit(
    viewport: &mut WriterViewport,
    cache: &PaneLayoutCache,
    overlay: Option<&TransientOverlay>,
    total_units: usize,
    units_per_page: usize,
) -> Option<usize> {
    let max_start = total_units.saturating_sub(units_per_page.max(1));
    if let Some(pending) = viewport.pending_manual_unit.take() {
        let start = pending.min(max_start);
        let location = virtual_unit_to_para(cache, overlay, start);
        let para_id = cache.paragraph_info(location.para_idx).unwrap().para_id;
        viewport.manual_start_unit = Some(start);
        viewport.manual_anchor = Some(ViewportAnchor {
            para_id,
            para_idx_hint: location.para_idx,
            local_unit: location.local_unit,
        });
        return Some(start);
    }
    if let Some(anchor) = viewport.manual_anchor {
        if let Some((resolved_start, resolved_anchor)) =
            resolve_anchor_virtual(anchor, cache, overlay)
        {
            let start = resolved_start.min(max_start);
            viewport.manual_anchor = Some(resolved_anchor);
            viewport.manual_start_unit = Some(start);
            return Some(start);
        }
        viewport.manual_anchor = None;
        viewport.manual_start_unit = None;
        return None;
    }
    if let Some(manual) = viewport.manual_start_unit {
        let start = manual.min(max_start);
        let location = virtual_unit_to_para(cache, overlay, start);
        let para_id = cache.paragraph_info(location.para_idx).unwrap().para_id;
        viewport.manual_anchor = Some(ViewportAnchor {
            para_id,
            para_idx_hint: location.para_idx,
            local_unit: location.local_unit,
        });
        viewport.manual_start_unit = Some(start);
        return Some(start);
    }
    None
}

fn compute_auto_follow_start(
    follow_anchor: Option<FollowAnchor>,
    cache: &PaneLayoutCache,
    overlay: Option<&TransientOverlay>,
    target: AutoFollowTarget,
) -> (usize, Option<ViewportAnchor>) {
    let per_page = target.units_per_page.max(1);
    if let Some(saved) = follow_anchor {
        if saved.index_epoch == cache.index_epoch() {
            if let Some((cur_start, resolved_anchor)) =
                resolve_anchor_virtual(saved.anchor, cache, overlay)
            {
                let page_end_exclusive = cur_start.saturating_add(per_page);
                if target.cursor_unit >= cur_start && target.cursor_unit < page_end_exclusive {
                    return (cur_start, Some(resolved_anchor));
                }
                let same_geometry =
                    saved.layout_key == cache.layout_key() && saved.units_per_page == per_page;
                if same_geometry && target.cursor_unit >= page_end_exclusive {
                    let max_carry = max_carry_units_for_page(per_page);
                    let carry_start = target.cursor_unit.saturating_sub(max_carry);
                    let start = target.cursor_para_start_unit.max(carry_start);
                    return (start, None);
                }
                return (
                    target
                        .cursor_unit
                        .saturating_sub(per_page.saturating_sub(1)),
                    None,
                );
            }
        }
    }
    (
        target
            .cursor_unit
            .saturating_sub(per_page.saturating_sub(1)),
        None,
    )
}

pub(super) fn peek_cached_start_unit(
    viewport: &WriterViewport,
    cache: &PaneLayoutCache,
    overlay: Option<&TransientOverlay>,
    total_units: usize,
    target: AutoFollowTarget,
) -> usize {
    if has_manual_mode(viewport) {
        if let Some(start) =
            peek_manual_start_unit(viewport, cache, overlay, total_units, target.units_per_page)
        {
            return start;
        }
    }
    compute_auto_follow_start(viewport.follow_anchor, cache, overlay, target)
        .0
        .min(total_units.saturating_sub(1))
}

pub(super) struct VisibleWindowRequest {
    pub(super) cursor_para: usize,
    pub(super) cursor_sub_start_unit: usize,
    pub(super) cursor_local_unit: usize,
    pub(super) units_per_page: usize,
}

pub(super) fn pre_materialize_visible_window<M: TextMeasurer + ?Sized>(
    viewport: &WriterViewport,
    cache: &mut PaneLayoutCache,
    buf: &WriterDocumentBuffer,
    overlay: Option<&TransientOverlay>,
    measurer: &mut M,
    request: VisibleWindowRequest,
) {
    let units_per_page = request.units_per_page.max(1);
    loop {
        let para_base = virtual_para_start_unit(cache, overlay, request.cursor_para);
        let cursor_para_start_unit = para_base + request.cursor_sub_start_unit;
        let cursor_unit = para_base + request.cursor_local_unit;
        let total_units = virtual_total_units(cache, overlay).max(cursor_unit + 1);
        let start_unit = peek_cached_start_unit(
            viewport,
            cache,
            overlay,
            total_units,
            AutoFollowTarget {
                cursor_para_start_unit,
                cursor_unit,
                units_per_page,
            },
        );
        let end_unit = start_unit + units_per_page - 1;
        let first = virtual_unit_to_para(cache, overlay, start_unit);
        let mut para_idx = first.para_idx;
        let mut changed = false;
        while para_idx < cache.total_paras() {
            let para_start_unit = virtual_para_start_unit(cache, overlay, para_idx);
            if para_start_unit > end_unit {
                break;
            }
            if overlay.is_some_and(|overlay| overlay.patch_for_para(para_idx).is_some()) {
                para_idx += 1;
                continue;
            }
            let info = cache.paragraph_info(para_idx).unwrap();
            if !info.is_exact {
                let exact_units = cache
                    .ensure_paragraph_layout_buf(buf, para_idx, &mut *measurer)
                    .visual_units as usize;
                changed |= exact_units != info.visual_units;
            }
            para_idx += 1;
        }
        if !changed {
            break;
        }
    }
}

pub(super) fn resolve_cached_start_unit(
    viewport: &mut WriterViewport,
    cache: &PaneLayoutCache,
    overlay: Option<&TransientOverlay>,
    total_units: usize,
    target: AutoFollowTarget,
) -> usize {
    let per_page = target.units_per_page.max(1);
    if has_manual_mode(viewport) {
        if let Some(start) =
            resolve_manual_start_unit(viewport, cache, overlay, total_units, per_page)
        {
            return start;
        }
    }
    let (raw_start, kept_anchor) =
        compute_auto_follow_start(viewport.follow_anchor, cache, overlay, target);
    let start = raw_start.min(total_units.saturating_sub(1));
    let anchor = kept_anchor.unwrap_or_else(|| {
        let location = virtual_unit_to_para(cache, overlay, start);
        let para_id = cache.paragraph_info(location.para_idx).unwrap().para_id;
        ViewportAnchor {
            para_id,
            para_idx_hint: location.para_idx,
            local_unit: location.local_unit,
        }
    });
    viewport.follow_anchor = Some(FollowAnchor {
        index_epoch: cache.index_epoch(),
        layout_key: cache.layout_key(),
        units_per_page: per_page,
        anchor,
    });
    start
}
