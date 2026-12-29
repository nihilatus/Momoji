use super::{WriterRenderModel, MENU_TRIGGER_W, STATUS_BAR_HEIGHT};
use crate::kernel::{RectF, WriterFontFamily, WritingDirection};
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use crate::writer::{compute_page_numbers, format_genko_sheets, WriterViewport};

pub fn menu_trigger_rect(logical_w: usize, logical_h: usize) -> RectF {
    let w = logical_w as f32;
    let h = logical_h as f32;
    RectF::new(w - MENU_TRIGGER_W, h - STATUS_BAR_HEIGHT, w, h)
}

pub fn bt_badge_rect(logical_w: usize, logical_h: usize) -> RectF {
    let trig = menu_trigger_rect(logical_w, logical_h);
    RectF::new(trig.left - 128.0, trig.top, trig.left, trig.bottom)
}

pub(crate) fn render_status_bar(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    viewport: &WriterViewport,
    direction: WritingDirection,
    model: &WriterRenderModel<'_>,
) {
    let w = canvas.width as f32;
    let h = canvas.height as f32;
    let bar_top = h - STATUS_BAR_HEIGHT;
    let trig = menu_trigger_rect(canvas.width, canvas.height);
    let bt_rect = bt_badge_rect(canvas.width, canvas.height);

    canvas.fill_rect(RectF::new(0.0, bar_top, w, h), 0xFF);
    canvas.draw_hline(0.0, w, bar_top, 2.0, 0x00);

    // Right-most menu trigger (geometric 3-bar hamburger icon + "設定")
    canvas.draw_vline(trig.left, bar_top + 10.0, h - 10.0, 2.0, 0x00);
    let trig_font_size = 24.0;
    let label = "設定";
    let text_w = fonts.measure_text(label, WriterFontFamily::Gothic, trig_font_size, 2);
    let icon_w = 22.0f32;
    let bar_h = 3.0f32;
    let bar_gap = 5.0f32;
    let icon_h = 3.0 * bar_h + 2.0 * bar_gap;
    let icon_text_gap = 10.0f32;
    let total_w = icon_w + icon_text_gap + text_w;
    let start_x = trig.center_x() - total_w * 0.5;
    let icon_top = trig.center_y() - icon_h * 0.5;
    for i in 0..3 {
        let y = icon_top + (i as f32) * (bar_h + bar_gap);
        canvas.fill_rect(RectF::new(start_x, y, start_x + icon_w, y + bar_h), 0x00);
    }
    let text_baseline_y = trig.center_y() + trig_font_size * 0.34;
    fonts.draw_text(
        canvas,
        label,
        start_x + icon_w + icon_text_gap,
        text_baseline_y,
        TextStyle::new(WriterFontFamily::Gothic, trig_font_size, 2, 0x00),
        Some(trig),
    );

    if model.show_candidate_bar {
        return;
    }

    // BT keyboard status badge (tappable to open [ 接続 ] tab)
    canvas.draw_vline(bt_rect.left, bar_top + 14.0, h - 14.0, 1.5, 0x88);
    let bt_label = if model.bt_keyboard_connected {
        "KB接続"
    } else {
        "KB未接続"
    };
    let bt_weight = if model.bt_keyboard_connected { 2 } else { 0 };
    fonts.draw_text_centered(
        canvas,
        bt_label,
        bt_rect,
        TextStyle::new(
            WriterFontFamily::Gothic,
            21.0,
            bt_weight,
            if model.bt_keyboard_connected {
                0x00
            } else {
                0x55
            },
        ),
    );

    let baseline_y = bar_top + STATUS_BAR_HEIGHT * 0.64;
    let clip = RectF::new(16.0, bar_top, bt_rect.left - 12.0, h);

    if let Some(notice) = model.status_notice {
        fonts.draw_text(
            canvas,
            notice,
            24.0,
            baseline_y,
            TextStyle::new(WriterFontFamily::Gothic, 24.0, 2, 0x00),
            Some(clip),
        );
        return;
    }

    let (displayed_start, units_per_page, total_units) = viewport.page_window();
    let (cur_page, total_pages) =
        compute_page_numbers(displayed_start, units_per_page, total_units);
    let dirty_mark = if model.doc_dirty { "*" } else { "" };
    let focus_tag = if model.draft_focus_mode {
        " [集中]"
    } else {
        ""
    };
    let ruby_tag = if model.auto_ruby_mode {
        " [ルビ]"
    } else {
        ""
    };
    let browse_tag = if viewport.is_browsing() {
        " [閲覧]"
    } else {
        ""
    };
    let bat_str = if model.battery_pct <= 100 {
        if model.is_charging {
            format!("充電{}%", model.battery_pct)
        } else {
            format!("{}%", model.battery_pct)
        }
    } else {
        String::new()
    };

    let status_line = format!(
        "[{}] {}  {}{}  {}字({}枚)  {}/{}{}{}{}{}",
        model.ime_mode_badge,
        direction.jp_short(),
        model.file_name,
        dirty_mark,
        model.committed_char_count,
        format_genko_sheets(model.committed_genko_cells),
        cur_page,
        total_pages,
        focus_tag,
        ruby_tag,
        browse_tag,
        if bat_str.is_empty() {
            String::new()
        } else {
            format!("  {}", bat_str)
        }
    );

    fonts.draw_text(
        canvas,
        &status_line,
        24.0,
        baseline_y,
        TextStyle::new(WriterFontFamily::Gothic, 23.0, 0, 0x00),
        Some(clip),
    );
}
