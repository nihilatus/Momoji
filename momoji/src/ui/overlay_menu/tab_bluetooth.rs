use super::layout::{draw_button, pair_row_rects, MenuLayout};
use super::{MenuTouchAction, OverlayMenuState};
use crate::bluetooth::BtDeviceRow;
use crate::config::WriterFontFamily;
use crate::render::{GrayCanvas, RectF, SwashFontEngine};
use std::collections::HashMap;

const DEVICES_PER_PAGE: usize = 4;
const LIST_BASE_OFFSET: f32 = 142.0;
const DEVICE_ROW_STRIDE: f32 = 74.0;
const DEVICE_ROW_HEIGHT: f32 = 64.0;
const REMOVE_BTN_WIDTH: f32 = 116.0;
const REMOVE_BTN_GAP: f32 = 10.0;

fn is_mac_like_name(name: &str, mac: &str) -> bool {
    let norm_name = name.trim().replace('-', ":");
    let norm_mac = mac.trim().replace('-', ":");
    norm_name.eq_ignore_ascii_case(&norm_mac)
}

fn duplicate_name_counts(devices: &[BtDeviceRow]) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for dev in devices {
        *counts.entry(dev.name.trim().to_lowercase()).or_insert(0) += 1;
    }
    counts
}

fn device_display_name(dev: &BtDeviceRow, name_counts: &HashMap<String, usize>) -> String {
    let is_duplicate = name_counts
        .get(&dev.name.trim().to_lowercase())
        .copied()
        .unwrap_or(0)
        > 1;
    if is_duplicate && !is_mac_like_name(&dev.name, &dev.mac) {
        let mut tail_chars: Vec<char> = dev.mac.trim().chars().rev().take(5).collect();
        tail_chars.reverse();
        let tail: String = tail_chars.into_iter().collect();
        if !tail.is_empty() {
            return format!("{} ({})", dev.name, tail);
        }
    }
    dev.name.clone()
}

fn device_row_label(
    state: &OverlayMenuState,
    dev: &BtDeviceRow,
    name_counts: &HashMap<String, usize>,
) -> String {
    let is_connecting = is_connecting_device(state, dev);
    let tag = if is_connecting {
        "接続中... / タップで中止"
    } else if dev.connected {
        if state.bt_active_keyboard_name.is_some() {
            "接続中(入力可) / タップで切断"
        } else {
            "BT接続済(HID未確立) / タップで切断"
        }
    } else if dev.paired {
        if dev.is_hid_candidate {
            "HID・ペア済 / タップで接続"
        } else {
            "ペア済 / タップで接続"
        }
    } else if dev.is_hid_candidate {
        "HID・未ペア / タップで接続"
    } else {
        "未ペア / タップで接続"
    };
    format!("{}  [{}]", device_display_name(dev, name_counts), tag)
}

fn is_connecting_device(state: &OverlayMenuState, dev: &BtDeviceRow) -> bool {
    state
        .bt_connecting_mac
        .as_deref()
        .map(|m| m.eq_ignore_ascii_case(&dev.mac))
        .unwrap_or(false)
}

fn device_row_rects(
    left: f32,
    right: f32,
    list_top: f32,
    slot: usize,
    can_remove: bool,
) -> (RectF, Option<RectF>) {
    let ry = list_top + (slot as f32) * DEVICE_ROW_STRIDE;
    if can_remove {
        (
            RectF::new(
                left,
                ry,
                right - REMOVE_BTN_WIDTH - REMOVE_BTN_GAP,
                ry + DEVICE_ROW_HEIGHT,
            ),
            Some(RectF::new(
                right - REMOVE_BTN_WIDTH,
                ry,
                right,
                ry + DEVICE_ROW_HEIGHT,
            )),
        )
    } else {
        (RectF::new(left, ry, right, ry + DEVICE_ROW_HEIGHT), None)
    }
}

pub(super) fn render(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    layout: &MenuLayout,
    state: &OverlayMenuState,
) {
    let (left, right, top) = layout.body_bounds();
    let (pwr_btn, scan_btn) = pair_row_rects(left, right, top + 6.0, 58.0);
    draw_button(
        canvas,
        fonts,
        pwr_btn,
        if state.bt_powered {
            "Bluetooth: ON"
        } else {
            "Bluetooth: OFF"
        },
        state.bt_powered,
        23.0,
    );
    draw_button(
        canvas,
        fonts,
        scan_btn,
        if state.bt_scanning {
            "スキャン停止"
        } else {
            "周辺をスキャン"
        },
        state.bt_scanning,
        23.0,
    );

    let kb_info = match &state.bt_active_keyboard_name {
        Some(name) => format!("入力中キーボード: {}（入力可能）", name),
        None => "入力中キーボード: 未接続（ペアリング後に自動接続）".to_string(),
    };
    fonts.draw_text(
        canvas,
        &kb_info,
        left,
        top + 94.0,
        WriterFontFamily::Gothic,
        21.0,
        1,
        0x00,
        None,
    );

    let effective_status = if state.bt_active_keyboard_name.is_some()
        && state.bt_status_text == "Bluetooth 待機中"
    {
        "HIDキーボード稼働中（既存接続を利用中）"
    } else {
        state.bt_status_text.as_str()
    };
    let status_line = if state.bt_devices.is_empty() {
        effective_status.to_string()
    } else {
        format!("{} ／ 一覧 {}件", effective_status, state.bt_devices.len())
    };
    fonts.draw_text(
        canvas,
        &status_line,
        left,
        top + 124.0,
        WriterFontFamily::Gothic,
        20.0,
        0,
        0x33,
        None,
    );

    let list_top = top + LIST_BASE_OFFSET;

    let total_pages = state.bt_devices.len().div_ceil(DEVICES_PER_PAGE).max(1);
    let page = state.bt_page.min(total_pages - 1);
    let start = page * DEVICES_PER_PAGE;

    if state.bt_devices.is_empty() {
        let empty_r = RectF::new(left, list_top + 20.0, right, list_top + 90.0);
        fonts.draw_text_centered(
            canvas,
            "見つかりません。スマホ/キーボードを検出可能にしてから「周辺をスキャン」",
            empty_r,
            WriterFontFamily::Gothic,
            21.0,
            0,
            0x44,
        );
    } else {
        let name_counts = duplicate_name_counts(&state.bt_devices);
        for (slot, dev) in state
            .bt_devices
            .iter()
            .skip(start)
            .take(DEVICES_PER_PAGE)
            .enumerate()
        {
            let is_connecting = is_connecting_device(state, dev);
            let can_remove = (dev.paired || dev.connected) && !is_connecting;
            let (main_rect, remove_rect) =
                device_row_rects(left, right, list_top, slot, can_remove);
            let label = device_row_label(state, dev, &name_counts);
            draw_button(
                canvas,
                fonts,
                main_rect,
                &label,
                dev.connected || is_connecting,
                20.0,
            );
            if let Some(rm) = remove_rect {
                draw_button(canvas, fonts, rm, "解除", false, 20.0);
            }
        }
    }

    if total_pages > 1 {
        let (prev_b, next_b) = layout.pagination_rects();
        let prev_label = format!("◀ 前のページ ({}/{})", page + 1, total_pages);
        let next_label = format!("次のページ ({}/{}) ▶", page + 1, total_pages);
        draw_button(canvas, fonts, prev_b, &prev_label, false, 20.0);
        draw_button(canvas, fonts, next_b, &next_label, false, 20.0);
    }
}

pub(super) fn hit_test(
    layout: &MenuLayout,
    state: &OverlayMenuState,
    x: f32,
    y: f32,
) -> MenuTouchAction {
    let (left, right, top) = layout.body_bounds();
    let (pwr_btn, scan_btn) = pair_row_rects(left, right, top + 6.0, 58.0);
    if pwr_btn.contains(x, y) {
        return MenuTouchAction::BtTogglePower(!state.bt_powered);
    }
    if scan_btn.contains(x, y) {
        return MenuTouchAction::BtToggleScan;
    }

    let list_top = top + LIST_BASE_OFFSET;
    let total_pages = state.bt_devices.len().div_ceil(DEVICES_PER_PAGE).max(1);
    let page = state.bt_page.min(total_pages - 1);
    let start = page * DEVICES_PER_PAGE;

    for (slot, dev) in state
        .bt_devices
        .iter()
        .skip(start)
        .take(DEVICES_PER_PAGE)
        .enumerate()
    {
        let is_connecting = is_connecting_device(state, dev);
        let can_remove = (dev.paired || dev.connected) && !is_connecting;
        let (main_rect, remove_rect) = device_row_rects(left, right, list_top, slot, can_remove);
        if let Some(rm) = remove_rect {
            if rm.contains(x, y) {
                return MenuTouchAction::BtRemoveDevice(dev.mac.clone());
            }
        }
        if main_rect.contains(x, y) {
            return if is_connecting {
                MenuTouchAction::BtCancelConnect
            } else if dev.connected {
                MenuTouchAction::BtDisconnectDevice(dev.mac.clone())
            } else {
                MenuTouchAction::BtConnectDevice(dev.mac.clone())
            };
        }
    }

    if total_pages > 1 {
        let (prev_b, next_b) = layout.pagination_rects();
        if prev_b.contains(x, y) {
            return MenuTouchAction::BtSetPage(page.saturating_sub(1));
        }
        if next_b.contains(x, y) {
            return MenuTouchAction::BtSetPage((page + 1).min(total_pages - 1));
        }
    }

    MenuTouchAction::None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ScreenOrientation, WriterFontFamily};
    use crate::ime::{ImePrefs, WritingDirection};
    use crate::ui::MenuTab;

    #[test]
    fn duplicate_device_names_add_mac_tail_in_ui_labels_without_mutating_rows() {
        let state = OverlayMenuState {
            active_tab: MenuTab::Bluetooth,
            exit_confirm_armed: false,
            brightness: 40,
            warmth: 20,
            has_brightness: true,
            has_warmth: true,
            battery_pct: 85,
            is_charging: false,
            direction: WritingDirection::VerticalRl,
            orientation: ScreenOrientation::Landscape90,
            font_size_px: 44,
            font_weight: 0,
            font_family: WriterFontFamily::Mincho,
            ime: ImePrefs::default(),
            draft_focus_mode: false,
            drafts: Vec::new(),
            current_draft_id: String::new(),
            draft_page: 0,
            user_dict_word_count: 0,
            outline_open: false,
            split_enabled: false,
            split_diff_enabled: false,
            open_draft_in_secondary: false,
            bt_powered: true,
            bt_scanning: false,
            bt_status_text: "Bluetooth ON".into(),
            bt_connecting_mac: None,
            bt_active_keyboard_name: Some("Momoji JIS KB".into()),
            bt_devices: vec![
                BtDeviceRow {
                    mac: "5A:11:22:33:44:55".into(),
                    name: "Momoji JIS KB".into(),
                    paired: true,
                    connected: true,
                    is_hid_candidate: true,
                    is_keyboard_hint: true,
                },
                BtDeviceRow {
                    mac: "E4:17:D8:EC:04:1E".into(),
                    name: "HHKB-Hybrid_1".into(),
                    paired: true,
                    connected: false,
                    is_hid_candidate: true,
                    is_keyboard_hint: true,
                },
                BtDeviceRow {
                    mac: "11:22:33:44:55:66".into(),
                    name: "11-22-33-44-55-66".into(),
                    paired: false,
                    connected: false,
                    is_hid_candidate: true,
                    is_keyboard_hint: false,
                },
                BtDeviceRow {
                    mac: "11:22:33:44:55:66".into(),
                    name: "11-22-33-44-55-66".into(),
                    paired: false,
                    connected: false,
                    is_hid_candidate: true,
                    is_keyboard_hint: false,
                },
                BtDeviceRow {
                    mac: "6B:11:22:33:AA:BB".into(),
                    name: "momoji jis kb".into(),
                    paired: true,
                    connected: false,
                    is_hid_candidate: true,
                    is_keyboard_hint: true,
                },
            ],
            bt_page: 0,
        };

        let counts = duplicate_name_counts(&state.bt_devices);
        assert!(device_row_label(&state, &state.bt_devices[0], &counts)
            .starts_with("Momoji JIS KB (44:55)  ["));
        assert!(
            device_row_label(&state, &state.bt_devices[1], &counts).starts_with("HHKB-Hybrid_1  [")
        );
        assert!(device_row_label(&state, &state.bt_devices[2], &counts)
            .starts_with("11-22-33-44-55-66  ["));
        assert!(device_row_label(&state, &state.bt_devices[4], &counts)
            .starts_with("momoji jis kb (AA:BB)  ["));

        assert_eq!(state.bt_devices[0].name, "Momoji JIS KB");
        assert_eq!(state.bt_devices[4].name, "momoji jis kb");
    }
}
