use super::layout::{draw_button, MenuLayout};
use super::{MenuTouchAction, OverlayMenuState};
use crate::config::WriterFontFamily;
use crate::render::{GrayCanvas, RectF, SwashFontEngine};
use crate::writer::format_genko_sheets;

const DRAFTS_PER_PAGE: usize = 5;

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

fn draft_slot_rect(left: f32, right: f32, top: f32, slot: usize) -> RectF {
    let ry = top + 110.0 + (slot as f32) * 72.0;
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
    draw_button(canvas, fonts, new_btn, "＋ 新規原稿", false, 22.0);
    draw_button(canvas, fonts, save_btn, "今すぐ保存", false, 22.0);
    let dict_lbl = format!("辞書再読込({})", state.user_dict_word_count);
    draw_button(canvas, fonts, dict_btn, &dict_lbl, false, 20.0);

    let total_pages = state.drafts.len().div_ceil(DRAFTS_PER_PAGE).max(1);
    let page = state.draft_page.min(total_pages - 1);
    let header = format!(
        "本機内の原稿一覧（.adds/momoji/drafts）  {}/{}",
        page + 1,
        total_pages
    );
    fonts.draw_text(
        canvas,
        &header,
        left,
        top + 96.0,
        WriterFontFamily::Gothic,
        21.0,
        1,
        0x00,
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
        let label = format!(
            "{}  ({}字 / {}枚)",
            draft.title_preview,
            draft.char_count,
            format_genko_sheets(draft.genko_cells)
        );
        draw_button(canvas, fonts, rect, &label, is_cur, 22.0);
    }

    if total_pages > 1 {
        let (prev_b, next_b) = layout.pagination_rects();
        draw_button(canvas, fonts, prev_b, "◀ 前のページ", false, 21.0);
        draw_button(canvas, fonts, next_b, "次のページ ▶", false, 21.0);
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
            return MenuTouchAction::SelectDraft(draft.id.clone());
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
