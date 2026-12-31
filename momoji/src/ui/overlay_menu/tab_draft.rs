use super::layout::MenuLayout;
use super::{MenuTouchAction, OverlayMenuState};
use crate::kernel::{RectF, WriterFontFamily};
use crate::locale::active as loc;
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use crate::ui::primitives::{draw_button, ButtonSpec};

/// Phase 4C: four drafts per page (was five) so the workspace action row
/// fits between the top action row and the list without overlapping the
/// pagination row in either screen shape.
const DRAFTS_PER_PAGE: usize = 4;
const TOP_ACTION_TOP_OFFSET: f32 = 6.0;
const TOP_ACTION_HEIGHT: f32 = 56.0;
const WORKSPACE_ROW_TOP_OFFSET: f32 = 68.0;
const WORKSPACE_ROW_HEIGHT: f32 = 52.0;
const HEADER_BASELINE_OFFSET: f32 = 148.0;
const LIST_TOP_OFFSET: f32 = 162.0;
const DRAFT_SLOT_STRIDE: f32 = 72.0;
const DRAFT_SLOT_HEIGHT: f32 = 62.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct DraftRowLayout {
    pub draft_index: usize,
    pub rect: RectF,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct DraftTabLayout {
    pub label_x: f32,
    pub new_btn: RectF,
    pub save_btn: RectF,
    pub dict_btn: RectF,
    pub outline_btn: RectF,
    pub split_btn: RectF,
    pub secondary_btn: RectF,
    pub diff_btn: RectF,
    pub header_y: f32,
    pub page: usize,
    pub total_pages: usize,
    pub rows: Vec<DraftRowLayout>,
    pub pagination: Option<(RectF, RectF)>,
}

fn top_action_rects(left: f32, right: f32, top: f32) -> (RectF, RectF, RectF) {
    let bw = (right - left - 20.0) / 3.0;
    let y0 = top + TOP_ACTION_TOP_OFFSET;
    let y1 = y0 + TOP_ACTION_HEIGHT;
    let new_btn = RectF::new(left, y0, left + bw, y1);
    let save_btn = RectF::new(new_btn.right + 10.0, y0, new_btn.right + 10.0 + bw, y1);
    let dict_btn = RectF::new(save_btn.right + 10.0, y0, right, y1);
    (new_btn, save_btn, dict_btn)
}

/// Phase 4C workspace row (~52px tall) directly below the top action row:
/// アウトライン / 分割表示・分割終了 / 副画面で開く / 差分比較.
fn workspace_action_rects(left: f32, right: f32, top: f32) -> (RectF, RectF, RectF, RectF) {
    let bw = (right - left - 30.0) / 4.0;
    let y0 = top + WORKSPACE_ROW_TOP_OFFSET;
    let y1 = y0 + WORKSPACE_ROW_HEIGHT;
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

fn draft_slot_rect(left: f32, right: f32, top: f32, slot: usize) -> RectF {
    let ry = top + LIST_TOP_OFFSET + (slot as f32) * DRAFT_SLOT_STRIDE;
    RectF::new(left, ry, right, ry + DRAFT_SLOT_HEIGHT)
}

pub(super) fn compute_layout(layout: &MenuLayout, state: &OverlayMenuState) -> DraftTabLayout {
    let (left, right, top) = layout.body_bounds();
    let (new_btn, save_btn, dict_btn) = top_action_rects(left, right, top);
    let (outline_btn, split_btn, secondary_btn, diff_btn) =
        workspace_action_rects(left, right, top);
    let total_pages = state.drafts.len().div_ceil(DRAFTS_PER_PAGE).max(1);
    let page = state.draft_page.min(total_pages - 1);
    let start = page * DRAFTS_PER_PAGE;
    let rows = state
        .drafts
        .iter()
        .enumerate()
        .skip(start)
        .take(DRAFTS_PER_PAGE)
        .enumerate()
        .map(|(slot, (draft_index, _))| DraftRowLayout {
            draft_index,
            rect: draft_slot_rect(left, right, top, slot),
        })
        .collect();
    let pagination = (total_pages > 1).then(|| layout.pagination_rects());

    DraftTabLayout {
        label_x: left,
        new_btn,
        save_btn,
        dict_btn,
        outline_btn,
        split_btn,
        secondary_btn,
        diff_btn,
        header_y: top + HEADER_BASELINE_OFFSET,
        page,
        total_pages,
        rows,
        pagination,
    }
}

impl DraftTabLayout {
    pub(super) fn hit_test(&self, state: &OverlayMenuState, x: f32, y: f32) -> MenuTouchAction {
        if self.new_btn.contains(x, y) {
            return MenuTouchAction::CreateNewDraft;
        }
        if self.save_btn.contains(x, y) {
            return MenuTouchAction::SaveCurrentDraft;
        }
        if self.dict_btn.contains(x, y) {
            return MenuTouchAction::ReloadUserDict;
        }
        if self.outline_btn.contains(x, y) {
            return MenuTouchAction::ToggleOutline;
        }
        if self.split_btn.contains(x, y) {
            return MenuTouchAction::ToggleSplitScreen;
        }
        if self.secondary_btn.contains(x, y) {
            return MenuTouchAction::ToggleOpenDraftInSecondary;
        }
        if self.diff_btn.contains(x, y) {
            return MenuTouchAction::ToggleSplitDiff;
        }

        for row in &self.rows {
            if row.rect.contains(x, y) {
                let Some(draft) = state.drafts.get(row.draft_index) else {
                    continue;
                };
                return if state.open_draft_in_secondary {
                    MenuTouchAction::OpenDraftInSecondary(draft.id.clone())
                } else {
                    MenuTouchAction::SelectDraft(draft.id.clone())
                };
            }
        }

        if let Some((prev_b, next_b)) = self.pagination {
            if prev_b.contains(x, y) {
                return MenuTouchAction::SetDraftPage(self.page.saturating_sub(1));
            }
            if next_b.contains(x, y) {
                return MenuTouchAction::SetDraftPage((self.page + 1).min(self.total_pages - 1));
            }
        }

        MenuTouchAction::None
    }
}

pub(super) fn render_from_layout(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    tab: &DraftTabLayout,
    state: &OverlayMenuState,
) {
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(tab.new_btn, loc::MENU_DRAFT_NEW, false, 22.0),
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(tab.save_btn, loc::MENU_DRAFT_SAVE, false, 22.0),
    );
    let dict_lbl = loc::format_menu_reload_dict(state.user_dict_word_count);
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(tab.dict_btn, &dict_lbl, false, 20.0),
    );

    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(
            tab.outline_btn,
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
        ButtonSpec::new(tab.split_btn, split_label, state.split_enabled, 20.0),
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(
            tab.secondary_btn,
            loc::MENU_DRAFT_OPEN_SECONDARY,
            state.open_draft_in_secondary,
            20.0,
        ),
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(
            tab.diff_btn,
            loc::MENU_DRAFT_DIFF,
            state.split_diff_enabled,
            20.0,
        ),
    );

    let header = loc::format_menu_draft_header(tab.page + 1, tab.total_pages);
    fonts.draw_text(
        canvas,
        &header,
        tab.label_x,
        tab.header_y,
        TextStyle::new(WriterFontFamily::Gothic, 21.0, 1, 0x00),
        None,
    );

    for row in &tab.rows {
        let Some(draft) = state.drafts.get(row.draft_index) else {
            continue;
        };
        let is_cur = draft.id == state.current_draft_id;
        let sheets = loc::format_genko_sheets(draft.genko_cells, state.genko_cells_per_sheet);
        let label = loc::format_menu_draft_row(&draft.title_preview, draft.char_count, &sheets);
        draw_button(
            canvas,
            fonts,
            ButtonSpec::new(row.rect, &label, is_cur, 22.0),
        );
    }

    if let Some((prev_b, next_b)) = tab.pagination {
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

#[cfg(test)]
mod tests;
