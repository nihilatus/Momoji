use crate::kernel::{RectF, WriterFontFamily};
use crate::locale::active as loc;
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use crate::ui::primitives::{draw_button, ButtonSpec};
use crate::writer::{RecoveryCandidate, RecoveryKind, TYPESET_PROFILE_JA};
use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryDialogAction {
    None,
    Accept,
    Discard,
    Defer,
}

const CARD_PAD_X: f32 = 28.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RecoveryDialogLayout {
    pub card: RectF,
    pub header_div_y: f32,
    pub accept_btn: RectF,
    pub discard_btn: RectF,
    pub defer_btn: RectF,
}

impl RecoveryDialogLayout {
    pub fn hit_test(&self, x: f32, y: f32) -> RecoveryDialogAction {
        if self.accept_btn.contains(x, y) {
            RecoveryDialogAction::Accept
        } else if self.discard_btn.contains(x, y) {
            RecoveryDialogAction::Discard
        } else if self.defer_btn.contains(x, y) {
            RecoveryDialogAction::Defer
        } else {
            RecoveryDialogAction::None
        }
    }
}

pub fn compute_recovery_dialog_layout(logical_w: usize, logical_h: usize) -> RecoveryDialogLayout {
    let w = logical_w as f32;
    let h = logical_h as f32;
    let card_w = (w - 64.0).min(820.0);
    let card_h = (h - 96.0).min(560.0);
    let left = (w - card_w) * 0.5;
    let top = (h - card_h) * 0.5;
    let card = RectF::new(left, top, left + card_w, top + card_h);

    let inner_left = card.left + CARD_PAD_X;
    let inner_right = card.right - CARD_PAD_X;
    let header_div_y = card.top + 68.0;

    let primary_top = card.bottom - 166.0;
    let primary_bottom = card.bottom - 100.0;
    let half_w = (inner_right - inner_left - 16.0) * 0.5;
    let accept_btn = RectF::new(inner_left, primary_top, inner_left + half_w, primary_bottom);
    let discard_btn = RectF::new(
        inner_left + half_w + 16.0,
        primary_top,
        inner_right,
        primary_bottom,
    );
    let defer_btn = RectF::new(
        inner_left,
        card.bottom - 84.0,
        inner_right,
        card.bottom - 24.0,
    );

    RecoveryDialogLayout {
        card,
        header_div_y,
        accept_btn,
        discard_btn,
        defer_btn,
    }
}

pub fn render_recovery_dialog(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    candidate: &RecoveryCandidate,
    remaining_count: usize,
) {
    render_recovery_dialog_with_sheet_cells(
        canvas,
        fonts,
        candidate,
        remaining_count,
        TYPESET_PROFILE_JA.genko_cells_per_sheet(),
    );
}

pub fn render_recovery_dialog_with_sheet_cells(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    candidate: &RecoveryCandidate,
    remaining_count: usize,
    genko_cells_per_sheet: usize,
) {
    let layout = compute_recovery_dialog_layout(canvas.width, canvas.height);
    let c = layout.card;
    let inner_left = c.left + CARD_PAD_X;
    let inner_right = c.right - CARD_PAD_X;
    let text_clip = RectF::new(inner_left, c.top + 8.0, inner_right, c.bottom - 8.0);

    // Crisp E-Ink modal card with bold frame
    canvas.fill_rect(c, 0xFF);
    canvas.stroke_rect(c, 4.0, 0x00);

    fonts.draw_text(
        canvas,
        loc::RECOVERY_TITLE,
        inner_left,
        c.top + 46.0,
        TextStyle::new(WriterFontFamily::Gothic, 26.0, 2, 0x00),
        Some(text_clip),
    );
    if remaining_count > 1 {
        let badge = loc::format_recovery_remaining(remaining_count);
        let bw = fonts.measure_text(&badge, WriterFontFamily::Gothic, 21.0, 0);
        fonts.draw_text(
            canvas,
            &badge,
            inner_right - bw,
            c.top + 44.0,
            TextStyle::new(WriterFontFamily::Gothic, 21.0, 0, 0x33),
            Some(text_clip),
        );
    }
    canvas.draw_hline(
        c.left + 16.0,
        c.right - 16.0,
        layout.header_div_y,
        2.0,
        0x00,
    );

    let file_line = loc::format_recovery_file_line(
        &candidate.draft_id,
        &candidate.recovery_summary.title_preview,
    );
    fonts.draw_text(
        canvas,
        &file_line,
        inner_left,
        layout.header_div_y + 40.0,
        TextStyle::new(WriterFontFamily::Gothic, 23.0, 1, 0x00),
        Some(text_clip),
    );

    let desc_line = match candidate.kind {
        RecoveryKind::BackupForMissingMain => {
            if candidate.main_summary.is_some() {
                loc::RECOVERY_DESC_BACKUP_WITH_MAIN
            } else {
                loc::RECOVERY_DESC_BACKUP_NO_MAIN
            }
        }
        RecoveryKind::TempFile => {
            if candidate.main_summary.is_some() {
                loc::RECOVERY_DESC_TEMP_WITH_MAIN
            } else {
                loc::RECOVERY_DESC_TEMP_NO_MAIN
            }
        }
    };
    fonts.draw_text(
        canvas,
        desc_line,
        inner_left,
        layout.header_div_y + 76.0,
        TextStyle::new(WriterFontFamily::Gothic, 20.0, 0, 0x22),
        Some(text_clip),
    );

    let hint_y = layout.accept_btn.top - 20.0;
    let info_top = layout.header_div_y + 96.0;
    let info_bottom = (hint_y - 32.0).max(info_top + 116.0);
    let info_box = RectF::new(inner_left, info_top, inner_right, info_bottom);
    canvas.fill_rect(info_box, 0xFF);
    canvas.stroke_rect(info_box, 2.0, 0x00);

    let info_clip = RectF::new(
        info_box.left + 16.0,
        info_box.top + 8.0,
        info_box.right - 16.0,
        info_box.bottom - 8.0,
    );
    let src_tag = match candidate.kind {
        RecoveryKind::BackupForMissingMain => loc::RECOVERY_SRC_BACKUP,
        RecoveryKind::TempFile => loc::RECOVERY_SRC_TEMP,
    };
    let rec_sheets = loc::format_genko_sheets(
        candidate.recovery_summary.genko_cells,
        genko_cells_per_sheet,
    );
    let line1 = loc::format_recovery_candidate_line(
        src_tag,
        candidate.recovery_summary.char_count,
        &rec_sheets,
    );
    let line2 = match &candidate.main_summary {
        Some(main) => {
            let main_sheets = loc::format_genko_sheets(main.genko_cells, genko_cells_per_sheet);
            loc::format_recovery_main_line(main.char_count, &main_sheets)
        }
        None => loc::RECOVERY_MAIN_NONE.to_string(),
    };
    let line3 = match &candidate.main_summary {
        Some(main) => {
            let rec_t = candidate.recovery_summary.last_modified_secs;
            let main_t = main.last_modified_secs;
            let cmp = rec_t.cmp(&main_t);
            let delta = match cmp {
                Ordering::Greater => rec_t - main_t,
                Ordering::Less => main_t - rec_t,
                Ordering::Equal => 0,
            };
            loc::format_recovery_time_compare(cmp, delta)
        }
        None => loc::RECOVERY_NO_MAIN_HINT.to_string(),
    };

    let row_step = ((info_bottom - info_top) / 3.0).max(34.0);
    fonts.draw_text(
        canvas,
        &line1,
        info_box.left + 18.0,
        info_top + row_step * 0.72,
        TextStyle::new(WriterFontFamily::Gothic, 22.0, 1, 0x00),
        Some(info_clip),
    );
    fonts.draw_text(
        canvas,
        &line2,
        info_box.left + 18.0,
        info_top + row_step * 1.72,
        TextStyle::new(WriterFontFamily::Gothic, 22.0, 0, 0x00),
        Some(info_clip),
    );
    fonts.draw_text(
        canvas,
        &line3,
        info_box.left + 18.0,
        info_top + row_step * 2.72,
        TextStyle::new(WriterFontFamily::Gothic, 20.0, 0, 0x33),
        Some(info_clip),
    );

    fonts.draw_text(
        canvas,
        loc::RECOVERY_KEY_HINT,
        inner_left,
        hint_y,
        TextStyle::new(WriterFontFamily::Gothic, 19.0, 0, 0x44),
        Some(text_clip),
    );

    let discard_label = if candidate.main_summary.is_some() {
        loc::RECOVERY_DISCARD_WITH_MAIN
    } else {
        loc::RECOVERY_DISCARD_NO_MAIN
    };
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(layout.accept_btn, loc::RECOVERY_ACCEPT_BTN, true, 23.0),
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(layout.discard_btn, discard_label, false, 21.0),
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(layout.defer_btn, loc::RECOVERY_DEFER_BTN, false, 21.0),
    );
}

pub fn hit_test_recovery_dialog(
    logical_w: usize,
    logical_h: usize,
    x: f32,
    y: f32,
) -> RecoveryDialogAction {
    compute_recovery_dialog_layout(logical_w, logical_h).hit_test(x, y)
}
