use super::layout::{draw_button, MenuLayout};
use super::{MenuTouchAction, OverlayMenuState};
use crate::config::WriterFontFamily;
use crate::render::{GrayCanvas, RectF, SwashFontEngine};
use crate::writer::format_genko_sheets;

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
    draw_button(canvas, fonts, new_btn, "＋ 新規原稿", false, 22.0);
    draw_button(canvas, fonts, save_btn, "今すぐ保存", false, 22.0);
    let dict_lbl = format!("辞書再読込({})", state.user_dict_word_count);
    draw_button(canvas, fonts, dict_btn, &dict_lbl, false, 20.0);

    let (outline_btn, split_btn, secondary_btn, diff_btn) =
        workspace_action_rects(left, right, top);
    draw_button(
        canvas,
        fonts,
        outline_btn,
        "アウトライン",
        state.outline_open,
        20.0,
    );
    let split_label = if state.split_enabled {
        "分割終了"
    } else {
        "分割表示"
    };
    draw_button(
        canvas,
        fonts,
        split_btn,
        split_label,
        state.split_enabled,
        20.0,
    );
    draw_button(
        canvas,
        fonts,
        secondary_btn,
        "副画面で開く",
        state.open_draft_in_secondary,
        20.0,
    );
    draw_button(
        canvas,
        fonts,
        diff_btn,
        "差分比較",
        state.split_diff_enabled,
        20.0,
    );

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
        header_baseline_y(top),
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
mod tests {
    use super::super::compute_menu_layout;
    use super::*;
    use crate::config::ScreenOrientation;
    use crate::ime::{ImePrefs, WritingDirection};
    use crate::writer::DraftSummary;

    fn test_state(drafts: Vec<DraftSummary>, open_in_secondary: bool) -> OverlayMenuState {
        OverlayMenuState {
            active_tab: super::super::MenuTab::Draft,
            exit_confirm_armed: false,
            brightness: 40,
            warmth: 20,
            has_brightness: true,
            has_warmth: true,
            battery_pct: 85,
            is_charging: false,
            direction: WritingDirection::VerticalRl,
            orientation: ScreenOrientation::Portrait0,
            font_size_px: 44,
            font_weight: 0,
            font_family: WriterFontFamily::Mincho,
            ime: ImePrefs::default(),
            draft_focus_mode: false,
            drafts,
            current_draft_id: "draft_1.txt".to_string(),
            draft_page: 0,
            user_dict_word_count: 3,
            outline_open: false,
            split_enabled: false,
            split_diff_enabled: false,
            open_draft_in_secondary: open_in_secondary,
            bt_powered: false,
            bt_scanning: false,
            bt_status_text: String::new(),
            bt_connecting_mac: None,
            bt_active_keyboard_name: None,
            bt_devices: Vec::new(),
            bt_page: 0,
        }
    }

    fn test_drafts(count: usize) -> Vec<DraftSummary> {
        (1..=count)
            .map(|i| DraftSummary {
                id: format!("draft_{i}.txt"),
                file_name: format!("draft_{i}.txt"),
                title_preview: format!("第{i}章"),
                char_count: i * 100,
                genko_cells: i * 100,
                last_modified_secs: 2000,
            })
            .collect()
    }

    #[test]
    fn workspace_row_renders_and_hit_tests_in_both_screen_shapes() {
        let state = test_state(test_drafts(9), false);
        for &(w, h) in &[(1072usize, 1448usize), (1448, 1072)] {
            let layout = compute_menu_layout(w, h);
            let (left, right, top) = layout.body_bounds();
            let (outline_btn, split_btn, secondary_btn, diff_btn) =
                workspace_action_rects(left, right, top);

            // The 52px workspace row sits under the top action row and
            // above the first draft slot; the fourth slot's bottom edge
            // stays clear of the pagination row.
            assert_eq!(outline_btn.bottom - outline_btn.top, 52.0);
            assert!(outline_btn.top >= top + 62.0);
            let fourth_bottom = draft_slot_rect(left, right, top, DRAFTS_PER_PAGE - 1).bottom;
            let (prev_b, _) = layout.pagination_rects();
            assert!(
                fourth_bottom < prev_b.top,
                "4th draft bottom {fourth_bottom} overlaps pagination {} at {w}x{h}",
                prev_b.top
            );
            assert!(
                fourth_bottom <= layout.body_bottom,
                "draft list escapes body"
            );

            for (rect, expected) in [
                (outline_btn, MenuTouchAction::ToggleOutline),
                (split_btn, MenuTouchAction::ToggleSplitScreen),
                (secondary_btn, MenuTouchAction::ToggleOpenDraftInSecondary),
                (diff_btn, MenuTouchAction::ToggleSplitDiff),
            ] {
                assert_eq!(
                    hit_test(&layout, &state, rect.center_x(), rect.center_y()),
                    expected
                );
            }

            // Draft rows select normally while the secondary flag is off...
            let slot0 = draft_slot_rect(left, right, top, 0);
            assert_eq!(
                hit_test(&layout, &state, slot0.center_x(), slot0.center_y()),
                MenuTouchAction::SelectDraft("draft_1.txt".to_string())
            );
            // ...and open in the Secondary pane while it is on.
            let secondary_state = test_state(test_drafts(9), true);
            assert_eq!(
                hit_test(
                    &layout,
                    &secondary_state,
                    slot0.center_x(),
                    slot0.center_y()
                ),
                MenuTouchAction::OpenDraftInSecondary("draft_1.txt".to_string())
            );

            // Four per page: 9 drafts make 3 pages.
            let (prev_b, next_b) = layout.pagination_rects();
            assert_eq!(
                hit_test(&layout, &state, next_b.center_x(), next_b.center_y()),
                MenuTouchAction::SetDraftPage(1)
            );
            assert_eq!(
                hit_test(&layout, &state, prev_b.center_x(), prev_b.center_y()),
                MenuTouchAction::SetDraftPage(0)
            );

            // Rendering both flag states and the split-on label paints
            // without panic (glyph coverage proper is asserted in
            // ui::tests::ui_symbols_and_rendered_screens_are_covered_by_gothic_font).
            let mut canvas = GrayCanvas::new(w, h);
            let mut fonts = SwashFontEngine::empty();
            let mut split_state = test_state(test_drafts(9), true);
            split_state.split_enabled = true;
            split_state.split_diff_enabled = true;
            split_state.outline_open = true;
            render(&mut canvas, &mut fonts, &layout, &split_state);
            render(&mut canvas, &mut fonts, &layout, &state);
        }
    }
}
