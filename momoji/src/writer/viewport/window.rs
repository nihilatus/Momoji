use super::overlay::TransientOverlay;
use super::{max_carry_units_for_page, FollowAnchor, WriterViewport};
use crate::kernel::TextMeasurer;
use crate::writer::buffer::WriterDocumentBuffer;
use crate::writer::layout::{LayoutParaIdx, PaneLayoutCache, UnitParaLocation, ViewportAnchor};

#[derive(Debug, Clone, Copy)]
pub struct AutoFollowTarget {
    pub cursor_para_start_unit: usize,
    pub cursor_unit: usize,
    pub units_per_page: usize,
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

pub fn virtual_total_units(cache: &PaneLayoutCache, overlay: Option<&TransientOverlay>) -> usize {
    add_unit_delta(
        cache.total_units(),
        overlay.map_or(0, |overlay| overlay.total_delta()),
    )
}

pub fn virtual_para_start_unit(
    cache: &PaneLayoutCache,
    overlay: Option<&TransientOverlay>,
    para_idx: LayoutParaIdx,
) -> usize {
    let committed = cache.paragraph_info(para_idx).unwrap().para_start_unit;
    match overlay {
        Some(overlay) => add_unit_delta(committed, overlay.delta_before_para(para_idx)),
        None => committed,
    }
}

pub fn virtual_unit_to_para(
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

pub(super) fn has_manual_mode(viewport: &WriterViewport) -> bool {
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

pub(super) fn resolve_manual_start_unit(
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

fn peek_cached_start_unit(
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
    pub(super) cursor_para: LayoutParaIdx,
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
        while para_idx.get() < cache.total_paras() {
            let para_start_unit = virtual_para_start_unit(cache, overlay, para_idx);
            if para_start_unit > end_unit {
                break;
            }
            if overlay.is_some_and(|overlay| overlay.patch_for_para(para_idx).is_some()) {
                para_idx = para_idx.next();
                continue;
            }
            let info = cache.paragraph_info(para_idx).unwrap();
            if !info.is_exact {
                let exact_units = cache
                    .ensure_paragraph_layout_buf(buf, para_idx, &mut *measurer)
                    .visual_units as usize;
                changed |= exact_units != info.visual_units;
            }
            para_idx = para_idx.next();
        }
        if !changed {
            break;
        }
    }
}

pub fn resolve_cached_start_unit(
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
