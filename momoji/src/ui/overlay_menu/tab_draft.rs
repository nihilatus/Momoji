use super::layout::MenuLayout;
use super::{MenuTouchAction, OverlayMenuState};
use crate::kernel::{RectF, WriterFontFamily};
use crate::locale::active as loc;
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use crate::ui::primitives::{draw_button, ButtonSpec};
use crate::writer::GENKO_CELLS_PER_SHEET;

/// Phase 4C: four drafts per page (was five) so the workspace action row
/// fits between the top action row and the list without overlapping the
/// pagination row in either screen shape.
const DRAFTS_PER_PAGE: usize = 4;

fn top_action_rects(left: f32, right: f32, top: f32) -> (RectF, RectF, RectF) {
    let bw = (right - left - 20.0) / 3.0;
    let new_btn = RectF::new(left, top + 6.0, left + bw, top + 62.0);
    let save_btn = RectF::new(
        new_btn.right + 10.0,
        top + 6.0,
        new_btn.right + 10.0 + bw,
        top + 62.0,
    );
    let dict_btn = RectF::new(save_btn.right + 10.0, top + 6.0, right, top + 62.0);
    (new_btn, save_btn, dict_btn)
}

/// Phase 4C workspace row (~52px tall) directly below the top action row:
/// アウトライン / 分割表示・分割終了 / 副画面で開く / 差分比較.
fn workspace_action_rects(left: f32, right: f32, top: f32) -> (RectF, RectF, RectF, RectF) {
    let bw = (right - left - 30.0) / 4.0;
    let y0 = top + 68.0;
    let y1 = y0 + 52.0;
    let outline_btn = RectF::new(left, y0, left + bw, y1);
    let split_btn = RectF::new(
        outline_btn.right + 10.0,
        y0,
        outline_btn.right + 10.0 + bw,
        y1,
    );
    let secondary_btn = RectF::new(split_btn.right + 10.0, y0, split_btn.right + 10.0 + bw, y1);
    let diff_btn = RectF::new(secondary_btn.right + 10.0, y0, right, y1);
    (outline_btn, split_btn, secondary_btn, diff_btn)
}

fn header_baseline_y(top: f32) -> f32 {
    top + 148.0
}

fn draft_slot_rect(left: f32, right: f32, top: f32, slot: usize) -> RectF {
    let ry = top + 162.0 + (slot as f32) * 72.0;
    RectF::new(left, ry, right, ry + 62.0)
}

pub(super) fn render(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    layout: &MenuLayout,
    state: &OverlayMenuState,
) {
    let (left, right, top) = layout.body_bounds();
    let (new_btn, save_btn, dict_btn) = top_action_rects(left, right, top);
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(new_btn, loc::MENU_DRAFT_NEW, false, 22.0),
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(save_btn, loc::MENU_DRAFT_SAVE, false, 22.0),
    );
    let dict_lbl = loc::format_menu_reload_dict(state.user_dict_word_count);
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(dict_btn, &dict_lbl, false, 20.0),
    );

    let (outline_btn, split_btn, secondary_btn, diff_btn) =
        workspace_action_rects(left, right, top);
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(
            outline_btn,
            loc::MENU_DRAFT_OUTLINE,
            state.outline_open,
            20.0,
        ),
    );
    let split_label = if state.split_enabled {
        loc::MENU_DRAFT_SPLIT_END
    } else {
        loc::MENU_DRAFT_SPLIT_START
    };
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(split_btn, split_label, state.split_enabled, 20.0),
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(
            secondary_btn,
            loc::MENU_DRAFT_OPEN_SECONDARY,
            state.open_draft_in_secondary,
            20.0,
        ),
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(
            diff_btn,
            loc::MENU_DRAFT_DIFF,
            state.split_diff_enabled,
            20.0,
        ),
    );

    let total_pages = state.drafts.len().div_ceil(DRAFTS_PER_PAGE).max(1);
    let page = state.draft_page.min(total_pages - 1);
    let header = loc::format_menu_draft_header(page + 1, total_pages);
    fonts.draw_text(
        canvas,
        &header,
        left,
        header_baseline_y(top),
        TextStyle::new(WriterFontFamily::Gothic, 21.0, 1, 0x00),
        None,
    );

    let start = page * DRAFTS_PER_PAGE;
    for (slot, draft) in state
        .drafts
        .iter()
        .skip(start)
        .take(DRAFTS_PER_PAGE)
        .enumerate()
    {
        let rect = draft_slot_rect(left, right, top, slot);
        let is_cur = draft.id == state.current_draft_id;
        let sheets = loc::format_genko_sheets(draft.genko_cells, GENKO_CELLS_PER_SHEET);
        let label = loc::format_menu_draft_row(&draft.title_preview, draft.char_count, &sheets);
        draw_button(canvas, fonts, ButtonSpec::new(rect, &label, is_cur, 22.0));
    }

    if total_pages > 1 {
        let (prev_b, next_b) = layout.pagination_rects();
        draw_button(
            canvas,
            fonts,
            ButtonSpec::new(prev_b, loc::MENU_DRAFT_PREV_PAGE, false, 21.0),
        );
        draw_button(
            canvas,
            fonts,
            ButtonSpec::new(next_b, loc::MENU_DRAFT_NEXT_PAGE, false, 21.0),
        );
    }
}

pub(super) fn hit_test(
    layout: &MenuLayout,
    state: &OverlayMenuState,
    x: f32,
    y: f32,
) -> MenuTouchAction {
    let (left, right, top) = layout.body_bounds();
    let (new_btn, save_btn, dict_btn) = top_action_rects(left, right, top);
    if new_btn.contains(x, y) {
        return MenuTouchAction::CreateNewDraft;
    }
    if save_btn.contains(x, y) {
        return MenuTouchAction::SaveCurrentDraft;
    }
    if dict_btn.contains(x, y) {
        return MenuTouchAction::ReloadUserDict;
    }

    let (outline_btn, split_btn, secondary_btn, diff_btn) =
        workspace_action_rects(left, right, top);
    if outline_btn.contains(x, y) {
        return MenuTouchAction::ToggleOutline;
    }
    if split_btn.contains(x, y) {
        return MenuTouchAction::ToggleSplitScreen;
    }
    if secondary_btn.contains(x, y) {
        return MenuTouchAction::ToggleOpenDraftInSecondary;
    }
    if diff_btn.contains(x, y) {
        return MenuTouchAction::ToggleSplitDiff;
    }

    let total_pages = state.drafts.len().div_ceil(DRAFTS_PER_PAGE).max(1);
    let page = state.draft_page.min(total_pages - 1);
    let start = page * DRAFTS_PER_PAGE;
    for (slot, draft) in state
        .drafts
        .iter()
        .skip(start)
        .take(DRAFTS_PER_PAGE)
        .enumerate()
    {
        if draft_slot_rect(left, right, top, slot).contains(x, y) {
            return if state.open_draft_in_secondary {
                MenuTouchAction::OpenDraftInSecondary(draft.id.clone())
            } else {
                MenuTouchAction::SelectDraft(draft.id.clone())
            };
        }
    }

    if total_pages > 1 {
        let (prev_b, next_b) = layout.pagination_rects();
        if prev_b.contains(x, y) {
            return MenuTouchAction::SetDraftPage(page.saturating_sub(1));
        }
        if next_b.contains(x, y) {
            return MenuTouchAction::SetDraftPage((page + 1).min(total_pages - 1));
        }
    }

    MenuTouchAction::None
}

#[cfg(test)]
mod tests;
