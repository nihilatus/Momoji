use super::{WriterRenderModel, MENU_TRIGGER_W, STATUS_BAR_HEIGHT};
use crate::kernel::{RectF, WriterFontFamily, WritingDirection};
use crate::locale::active as loc;
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use crate::writer::compute_page_numbers;
use crate::writer::WriterViewport;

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
    genko_cells_per_sheet: usize,
    model: &WriterRenderModel<'_>,
) {
    let w = canvas.width as f32;
    let h = canvas.height as f32;
    let bar_top = h - STATUS_BAR_HEIGHT;
    let trig = menu_trigger_rect(canvas.width, canvas.height);
    let bt_rect = bt_badge_rect(canvas.width, canvas.height);

    canvas.fill_rect(RectF::new(0.0, bar_top, w, h), 0xFF);
    canvas.draw_hline(0.0, w, bar_top, 2.0, 0x00);

    // Right-most menu trigger (geometric 3-bar hamburger icon + menu label)
    canvas.draw_vline(trig.left, bar_top + 10.0, h - 10.0, 2.0, 0x00);
    let trig_font_size = 24.0;
    let label = loc::STATUS_BAR_MENU_LABEL;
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

    // BT keyboard status badge (tappable to open the Bluetooth tab)
    canvas.draw_vline(bt_rect.left, bar_top + 14.0, h - 14.0, 1.5, 0x88);
    let bt_label = if model.bt_keyboard_connected {
        loc::STATUS_BAR_KB_CONNECTED
    } else {
        loc::STATUS_BAR_KB_DISCONNECTED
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
        loc::STATUS_BAR_TAG_FOCUS
    } else {
        ""
    };
    let ruby_tag = if model.auto_ruby_mode {
        loc::STATUS_BAR_TAG_RUBY
    } else {
        ""
    };
    let browse_tag = if viewport.is_browsing() {
        loc::STATUS_BAR_TAG_BROWSE
    } else {
        ""
    };
    let bat_str = if model.battery_pct <= 100 {
        if model.is_charging {
            loc::format_status_bar_charging(model.battery_pct)
        } else {
            format!("{}%", model.battery_pct)
        }
    } else {
        String::new()
    };
    let sheets = loc::format_genko_sheets(model.committed_genko_cells, genko_cells_per_sheet);
    let battery_suffix = if bat_str.is_empty() {
        String::new()
    } else {
        format!("  {}", bat_str)
    };
    let status_line = loc::format_status_bar_line(&loc::StatusBarLineArgs {
        ime_mode_badge: model.ime_mode_badge,
        direction_short: loc::writing_direction_short(direction),
        file_name: model.file_name,
        dirty_mark,
        committed_char_count: model.committed_char_count,
        sheets: &sheets,
        cur_page,
        total_pages,
        focus_tag,
        ruby_tag,
        browse_tag,
        battery_suffix: &battery_suffix,
    });

    fonts.draw_text(
        canvas,
        &status_line,
        24.0,
        baseline_y,
        TextStyle::new(WriterFontFamily::Gothic, 23.0, 0, 0x00),
        Some(clip),
    );
}
