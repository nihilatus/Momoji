use super::status_bar::menu_trigger_rect;
use super::STATUS_BAR_HEIGHT;
use crate::ime::KkcCandidate;
use crate::kernel::{RectF, WriterFontFamily};
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use std::ops::RangeInclusive;

#[derive(Debug, Clone)]
pub struct CandidateSlotLayout {
    pub candidate_index: usize,
    pub display_number: usize,
    pub surface: String,
    pub selected: bool,
    pub rect: RectF,
}

#[derive(Debug, Clone)]
pub struct CandidateBarLayout {
    pub slots: Vec<CandidateSlotLayout>,
    pub visible_range: RangeInclusive<usize>,
    pub page_badge_label: String,
    pub page_badge_rect: RectF,
    pub next_page_start_index: usize,
    pub note_text: Option<String>,
    pub note_rect: Option<RectF>,
    pub note_text_size_px: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateTapAction {
    PickCandidate(usize),
    FocusCandidate(usize),
}

impl CandidateBarLayout {
    pub fn hit_test(&self, x: f32, y: f32) -> Option<CandidateTapAction> {
        for slot in &self.slots {
            if slot.rect.contains(x, y) {
                return Some(CandidateTapAction::PickCandidate(slot.candidate_index));
            }
        }
        if self.page_badge_rect.contains(x, y) {
            return Some(CandidateTapAction::FocusCandidate(
                self.next_page_start_index,
            ));
        }
        None
    }
}

pub fn compute_candidate_bar_layout(
    logical_w: usize,
    logical_h: usize,
    candidates: &[KkcCandidate],
    selected_index: usize,
    body_font_size_px: f32,
    fonts: &mut SwashFontEngine,
) -> Option<CandidateBarLayout> {
    if candidates.is_empty() {
        return None;
    }
    let safe_sel = selected_index.min(candidates.len() - 1);
    let bar_top = logical_h as f32 - STATUS_BAR_HEIGHT;
    let divider_x = menu_trigger_rect(logical_w, logical_h).left;
    let strip_left = 20.0f32;
    let strip_right = (divider_x - 12.0).max(strip_left + 160.0);
    let total_avail_w = strip_right - strip_left;

    let pill_top = bar_top + 9.0;
    let pill_bottom = logical_h as f32 - 9.0;
    let page_badge_w = 86.0f32;
    let page_badge_rect = RectF::new(
        strip_right - page_badge_w,
        pill_top,
        strip_right,
        pill_bottom,
    );

    let note_text_size = (body_font_size_px * 0.55).clamp(22.0, 30.0);
    let note_bar_h = (note_text_size + 14.0).clamp(38.0, 44.0);
    let active_note = candidates[safe_sel]
        .note
        .as_deref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| format!("▶ {}", s));

    let note_rect = active_note.as_ref().map(|note| {
        let bottom = bar_top - 4.0;
        let top = bottom - note_bar_h;
        let desired_w =
            fonts.measure_text(note, WriterFontFamily::Gothic, note_text_size, 0) + 28.0;
        let nw = desired_w.clamp(120.0, total_avail_w);
        RectF::new(strip_left, top, strip_left + nw, bottom)
    });

    let cand_zone_right = (page_badge_rect.left - 12.0).max(strip_left + 120.0);
    let cand_zone_w = cand_zone_right - strip_left;

    // Partition candidates into pages of up to 5 items fitting cand_zone_w
    let mut pages: Vec<RangeInclusive<usize>> = Vec::new();
    let mut idx = 0usize;
    while idx < candidates.len() {
        let page_start = idx;
        let mut used_w = 0.0f32;
        let mut count = 0usize;
        while idx < candidates.len() && count < 5 {
            let label = format!("{}:{}", count + 1, candidates[idx].surface);
            let slot_w = (fonts.measure_text(&label, WriterFontFamily::Gothic, 26.0, 0) + 32.0)
                .min(cand_zone_w);
            let gap = if count > 0 { 10.0 } else { 0.0 };
            if count > 0 && used_w + gap + slot_w > cand_zone_w {
                break;
            }
            used_w += gap + slot_w;
            count += 1;
            idx += 1;
        }
        pages.push(page_start..=(idx - 1));
    }

    let page_idx = pages
        .iter()
        .position(|r| r.contains(&safe_sel))
        .unwrap_or(0);
    let visible_range = pages[page_idx].clone();
    let next_page_idx = (page_idx + 1) % pages.len();
    let next_page_start = *pages[next_page_idx].start();

    let mut slots = Vec::new();
    let mut x = strip_left;
    for (i, cand_idx) in visible_range.clone().enumerate() {
        let label = format!("{}:{}", i + 1, candidates[cand_idx].surface);
        let slot_w = (fonts.measure_text(&label, WriterFontFamily::Gothic, 26.0, 0) + 32.0)
            .min(cand_zone_right - x)
            .max(48.0);
        let rect = RectF::new(x, pill_top, (x + slot_w).min(cand_zone_right), pill_bottom);
        slots.push(CandidateSlotLayout {
            candidate_index: cand_idx,
            display_number: i + 1,
            surface: candidates[cand_idx].surface.clone(),
            selected: cand_idx == safe_sel,
            rect,
        });
        x = rect.right + 10.0;
    }

    Some(CandidateBarLayout {
        slots,
        visible_range,
        page_badge_label: format!("{}/{}", page_idx + 1, pages.len()),
        page_badge_rect,
        next_page_start_index: next_page_start,
        note_text: active_note,
        note_rect,
        note_text_size_px: note_text_size,
    })
}

pub(crate) fn render_candidate_bar(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    layout: &CandidateBarLayout,
) {
    for slot in &layout.slots {
        if slot.selected {
            canvas.fill_rect(slot.rect, 0x00);
        } else {
            canvas.fill_rect(slot.rect, 0xFF);
            canvas.stroke_rect(slot.rect, 2.0, 0x00);
        }
        let label = format!("{}:{}", slot.display_number, slot.surface);
        fonts.draw_text_centered(
            canvas,
            &label,
            slot.rect,
            TextStyle::new(
                WriterFontFamily::Gothic,
                26.0,
                if slot.selected { 2 } else { 0 },
                if slot.selected { 0xFF } else { 0x00 },
            ),
        );
    }

    canvas.fill_rect(layout.page_badge_rect, 0xFF);
    canvas.stroke_rect(layout.page_badge_rect, 2.0, 0x00);
    fonts.draw_text_centered(
        canvas,
        &layout.page_badge_label,
        layout.page_badge_rect,
        TextStyle::new(WriterFontFamily::Gothic, 22.0, 0, 0x00),
    );

    if let (Some(ref note), Some(rect)) = (&layout.note_text, layout.note_rect) {
        canvas.fill_rect(rect, 0xFF);
        canvas.stroke_rect(rect, 2.0, 0x00);
        let baseline_y = rect.center_y() + layout.note_text_size_px * 0.34;
        fonts.draw_text(
            canvas,
            note,
            rect.left + 14.0,
            baseline_y,
            TextStyle::new(WriterFontFamily::Gothic, layout.note_text_size_px, 0, 0x00),
            Some(rect),
        );
    }
}
