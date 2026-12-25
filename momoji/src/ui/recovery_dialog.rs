use crate::kernel::{RectF, WriterFontFamily};
use crate::render::{GrayCanvas, SwashFontEngine};
use crate::writer::{format_genko_sheets, RecoveryCandidate, RecoveryKind};
use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryDialogAction {
    None,
    Accept,
    Discard,
    Defer,
}

pub struct RecoveryDialogLayout {
    pub card: RectF,
    pub header_div_y: f32,
    pub accept_btn: RectF,
    pub discard_btn: RectF,
    pub defer_btn: RectF,
}

pub fn compute_recovery_dialog_layout(logical_w: usize, logical_h: usize) -> RecoveryDialogLayout {
    let w = logical_w as f32;
    let h = logical_h as f32;
    let card_w = (w - 64.0).min(820.0);
    let card_h = (h - 96.0).min(560.0);
    let left = (w - card_w) * 0.5;
    let top = (h - card_h) * 0.5;
    let card = RectF::new(left, top, left + card_w, top + card_h);

    let inner_left = card.left + 28.0;
    let inner_right = card.right - 28.0;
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

fn format_duration_jp(secs: u64) -> String {
    if secs < 60 {
        format!("{}秒", secs)
    } else if secs < 3600 {
        format!("{}分", secs / 60)
    } else if secs < 86_400 {
        format!("{}時間", secs / 3600)
    } else {
        format!("{}日", secs / 86_400)
    }
}

fn draw_dialog_button(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    rect: RectF,
    label: &str,
    primary: bool,
    font_size: f32,
) {
    if primary {
        canvas.fill_rect(rect, 0x00);
    } else {
        canvas.fill_rect(rect, 0xFF);
        canvas.stroke_rect(rect, 2.0, 0x00);
    }
    fonts.draw_text_centered(
        canvas,
        label,
        rect,
        WriterFontFamily::Gothic,
        font_size,
        if primary { 2 } else { 0 },
        if primary { 0xFF } else { 0x00 },
    );
}

pub fn render_recovery_dialog(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    candidate: &RecoveryCandidate,
    remaining_count: usize,
) {
    let layout = compute_recovery_dialog_layout(canvas.width, canvas.height);
    let c = layout.card;
    let inner_left = c.left + 28.0;
    let inner_right = c.right - 28.0;
    let text_clip = RectF::new(inner_left, c.top + 8.0, inner_right, c.bottom - 8.0);

    // Crisp E-Ink modal card with bold frame
    canvas.fill_rect(c, 0xFF);
    canvas.stroke_rect(c, 4.0, 0x00);

    fonts.draw_text(
        canvas,
        "未保存・バックアップの復旧確認",
        inner_left,
        c.top + 46.0,
        WriterFontFamily::Gothic,
        26.0,
        2,
        0x00,
        Some(text_clip),
    );
    if remaining_count > 1 {
        let badge = format!("残り {}件", remaining_count);
        let bw = fonts.measure_text(&badge, WriterFontFamily::Gothic, 21.0, 0);
        fonts.draw_text(
            canvas,
            &badge,
            inner_right - bw,
            c.top + 44.0,
            WriterFontFamily::Gothic,
            21.0,
            0,
            0x33,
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

    let file_line = format!(
        "原稿: {}  「{}」",
        candidate.draft_id, candidate.recovery_summary.title_preview
    );
    fonts.draw_text(
        canvas,
        &file_line,
        inner_left,
        layout.header_div_y + 40.0,
        WriterFontFamily::Gothic,
        23.0,
        1,
        0x00,
        Some(text_clip),
    );

    let desc_line = match candidate.kind {
        RecoveryKind::BackupForMissingMain => {
            if candidate.main_summary.is_some() {
                "正式ファイルが空ですが、バックアップ(.bak)に内容が残っています。"
            } else {
                "正式ファイルが見つかりませんが、バックアップ(.bak)が残っています。"
            }
        }
        RecoveryKind::TempFile => {
            if candidate.main_summary.is_some() {
                "保存途中の暫定ファイル(.tmp)が残っています。どちらを使うか選んでください。"
            } else {
                "正式ファイルはありませんが、保存途中の暫定ファイル(.tmp)が残っています。"
            }
        }
    };
    fonts.draw_text(
        canvas,
        desc_line,
        inner_left,
        layout.header_div_y + 76.0,
        WriterFontFamily::Gothic,
        20.0,
        0,
        0x22,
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
        RecoveryKind::BackupForMissingMain => ".bak バックアップ",
        RecoveryKind::TempFile => ".tmp 暫定ファイル",
    };
    let line1 = format!(
        "復旧候補 [{}]: {}字 ({}枚)",
        src_tag,
        candidate.recovery_summary.char_count,
        format_genko_sheets(candidate.recovery_summary.genko_cells)
    );
    let line2 = match &candidate.main_summary {
        Some(main) => format!(
            "正式ファイル: {}字 ({}枚)",
            main.char_count,
            format_genko_sheets(main.genko_cells)
        ),
        None => "正式ファイル: なし（復旧すると復元されます）".to_string(),
    };
    let line3 = match &candidate.main_summary {
        Some(main) => {
            let rec_t = candidate.recovery_summary.last_modified_secs;
            let main_t = main.last_modified_secs;
            match rec_t.cmp(&main_t) {
                Ordering::Greater => format!(
                    "更新時刻比較: 復旧候補の方が {} 新しい",
                    format_duration_jp(rec_t - main_t)
                ),
                Ordering::Less => format!(
                    "更新時刻比較: 正式ファイルの方が {} 新しい",
                    format_duration_jp(main_t - rec_t)
                ),
                Ordering::Equal => "更新時刻比較: 同じ時刻".to_string(),
            }
        }
        None => "復旧しない場合、候補を破棄または次回まで保留できます。".to_string(),
    };

    let row_step = ((info_bottom - info_top) / 3.0).max(34.0);
    fonts.draw_text(
        canvas,
        &line1,
        info_box.left + 18.0,
        info_top + row_step * 0.72,
        WriterFontFamily::Gothic,
        22.0,
        1,
        0x00,
        Some(info_clip),
    );
    fonts.draw_text(
        canvas,
        &line2,
        info_box.left + 18.0,
        info_top + row_step * 1.72,
        WriterFontFamily::Gothic,
        22.0,
        0,
        0x00,
        Some(info_clip),
    );
    fonts.draw_text(
        canvas,
        &line3,
        info_box.left + 18.0,
        info_top + row_step * 2.72,
        WriterFontFamily::Gothic,
        20.0,
        0,
        0x33,
        Some(info_clip),
    );

    fonts.draw_text(
        canvas,
        "キーボード操作: [Y] 復旧 / [N] 破棄 / [Esc] 保留",
        inner_left,
        hint_y,
        WriterFontFamily::Gothic,
        19.0,
        0,
        0x44,
        Some(text_clip),
    );

    let discard_label = if candidate.main_summary.is_some() {
        "破棄して正式版を使用 (N)"
    } else {
        "候補を破棄する (N)"
    };
    draw_dialog_button(
        canvas,
        fonts,
        layout.accept_btn,
        "復旧して開く (Y)",
        true,
        23.0,
    );
    draw_dialog_button(
        canvas,
        fonts,
        layout.discard_btn,
        discard_label,
        false,
        21.0,
    );
    draw_dialog_button(
        canvas,
        fonts,
        layout.defer_btn,
        "今は保留する（次回起動時に再確認 / Esc）",
        false,
        21.0,
    );
}

pub fn hit_test_recovery_dialog(
    logical_w: usize,
    logical_h: usize,
    x: f32,
    y: f32,
) -> RecoveryDialogAction {
    let layout = compute_recovery_dialog_layout(logical_w, logical_h);
    if layout.accept_btn.contains(x, y) {
        RecoveryDialogAction::Accept
    } else if layout.discard_btn.contains(x, y) {
        RecoveryDialogAction::Discard
    } else if layout.defer_btn.contains(x, y) {
        RecoveryDialogAction::Defer
    } else {
        RecoveryDialogAction::None
    }
}
