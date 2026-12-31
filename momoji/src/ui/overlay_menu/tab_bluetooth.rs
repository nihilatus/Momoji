use super::layout::{pair_row_rects, MenuLayout};
use super::{MenuTouchAction, OverlayMenuState};
use crate::kernel::{BtDeviceRow, BtStatusKind, RectF, WriterFontFamily};
use crate::locale::active as loc;
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use crate::ui::primitives::{draw_button, ButtonSpec};
use std::collections::HashMap;

const DEVICES_PER_PAGE: usize = 4;
const TOP_BTN_TOP_OFFSET: f32 = 6.0;
const TOP_BTN_HEIGHT: f32 = 58.0;
const KB_INFO_BASELINE_OFFSET: f32 = 94.0;
const STATUS_BASELINE_OFFSET: f32 = 124.0;
const LIST_BASE_OFFSET: f32 = 142.0;
const DEVICE_ROW_STRIDE: f32 = 74.0;
const DEVICE_ROW_HEIGHT: f32 = 64.0;
const REMOVE_BTN_WIDTH: f32 = 116.0;
const REMOVE_BTN_GAP: f32 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct BluetoothRowLayout {
    pub device_index: usize,
    pub main_rect: RectF,
    pub remove_rect: Option<RectF>,
    pub is_connecting: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct BluetoothTabLayout {
    pub label_x: f32,
    pub power_btn: RectF,
    pub scan_btn: RectF,
    pub kb_info_y: f32,
    pub status_y: f32,
    pub empty_rect: RectF,
    pub page: usize,
    pub total_pages: usize,
    pub rows: Vec<BluetoothRowLayout>,
    pub pagination: Option<(RectF, RectF)>,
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
    if is_duplicate && !dev.has_mac_like_name() {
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
        loc::MENU_BT_TAG_CONNECTING
    } else if dev.connected {
        if state.bt_active_keyboard_name.is_some() {
            loc::MENU_BT_TAG_CONNECTED_READY
        } else {
            loc::MENU_BT_TAG_CONNECTED_NO_HID
        }
    } else if dev.paired {
        if dev.is_hid_candidate {
            loc::MENU_BT_TAG_HID_PAIRED
        } else {
            loc::MENU_BT_TAG_PAIRED
        }
    } else if dev.is_hid_candidate {
        loc::MENU_BT_TAG_HID_UNPAIRED
    } else {
        loc::MENU_BT_TAG_UNPAIRED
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

pub(super) fn compute_layout(layout: &MenuLayout, state: &OverlayMenuState) -> BluetoothTabLayout {
    let (left, right, top) = layout.body_bounds();
    let (power_btn, scan_btn) =
        pair_row_rects(left, right, top + TOP_BTN_TOP_OFFSET, TOP_BTN_HEIGHT);
    let list_top = top + LIST_BASE_OFFSET;
    let total_pages = state.bt_devices.len().div_ceil(DEVICES_PER_PAGE).max(1);
    let page = state.bt_page.min(total_pages - 1);
    let start = page * DEVICES_PER_PAGE;
    let rows = state
        .bt_devices
        .iter()
        .enumerate()
        .skip(start)
        .take(DEVICES_PER_PAGE)
        .enumerate()
        .map(|(slot, (device_index, dev))| {
            let is_connecting = is_connecting_device(state, dev);
            let can_remove = (dev.paired || dev.connected) && !is_connecting;
            let (main_rect, remove_rect) =
                device_row_rects(left, right, list_top, slot, can_remove);
            BluetoothRowLayout {
                device_index,
                main_rect,
                remove_rect,
                is_connecting,
            }
        })
        .collect();
    let pagination = (total_pages > 1).then(|| layout.pagination_rects());

    BluetoothTabLayout {
        label_x: left,
        power_btn,
        scan_btn,
        kb_info_y: top + KB_INFO_BASELINE_OFFSET,
        status_y: top + STATUS_BASELINE_OFFSET,
        empty_rect: RectF::new(left, list_top + 20.0, right, list_top + 90.0),
        page,
        total_pages,
        rows,
        pagination,
    }
}

impl BluetoothTabLayout {
    pub(super) fn hit_test(&self, state: &OverlayMenuState, x: f32, y: f32) -> MenuTouchAction {
        if self.power_btn.contains(x, y) {
            return MenuTouchAction::BtTogglePower(!state.bt_powered);
        }
        if self.scan_btn.contains(x, y) {
            return MenuTouchAction::BtToggleScan;
        }

        for row in &self.rows {
            let Some(dev) = state.bt_devices.get(row.device_index) else {
                continue;
            };
            if let Some(rm) = row.remove_rect {
                if rm.contains(x, y) {
                    return MenuTouchAction::BtRemoveDevice(dev.mac.clone());
                }
            }
            if row.main_rect.contains(x, y) {
                return if row.is_connecting {
                    MenuTouchAction::BtCancelConnect
                } else if dev.connected {
                    MenuTouchAction::BtDisconnectDevice(dev.mac.clone())
                } else {
                    MenuTouchAction::BtConnectDevice(dev.mac.clone())
                };
            }
        }

        if let Some((prev_b, next_b)) = self.pagination {
            if prev_b.contains(x, y) {
                return MenuTouchAction::BtSetPage(self.page.saturating_sub(1));
            }
            if next_b.contains(x, y) {
                return MenuTouchAction::BtSetPage((self.page + 1).min(self.total_pages - 1));
            }
        }

        MenuTouchAction::None
    }
}

pub(super) fn render_from_layout(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    tab: &BluetoothTabLayout,
    state: &OverlayMenuState,
) {
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(
            tab.power_btn,
            if state.bt_powered {
                loc::MENU_BT_POWER_ON
            } else {
                loc::MENU_BT_POWER_OFF
            },
            state.bt_powered,
            23.0,
        ),
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(
            tab.scan_btn,
            if state.bt_scanning {
                loc::MENU_BT_SCAN_STOP
            } else {
                loc::MENU_BT_SCAN_START
            },
            state.bt_scanning,
            23.0,
        ),
    );

    let kb_info = loc::format_menu_bt_active_keyboard(state.bt_active_keyboard_name.as_deref());
    fonts.draw_text(
        canvas,
        &kb_info,
        tab.label_x,
        tab.kb_info_y,
        TextStyle::new(WriterFontFamily::Gothic, 21.0, 1, 0x00),
        None,
    );

    let effective_status =
        if state.bt_active_keyboard_name.is_some() && state.bt_status == BtStatusKind::Idle {
            loc::BT_STATUS_HID_ACTIVE.to_string()
        } else {
            loc::bt_status_text(&state.bt_status)
        };
    let status_line = if state.bt_devices.is_empty() {
        effective_status
    } else {
        loc::format_menu_bt_status_with_count(&effective_status, state.bt_devices.len())
    };
    fonts.draw_text(
        canvas,
        &status_line,
        tab.label_x,
        tab.status_y,
        TextStyle::new(WriterFontFamily::Gothic, 20.0, 0, 0x33),
        None,
    );

    if state.bt_devices.is_empty() {
        fonts.draw_text_centered(
            canvas,
            loc::MENU_BT_EMPTY_LIST,
            tab.empty_rect,
            TextStyle::new(WriterFontFamily::Gothic, 21.0, 0, 0x44),
        );
    } else {
        let name_counts = duplicate_name_counts(&state.bt_devices);
        for row in &tab.rows {
            let Some(dev) = state.bt_devices.get(row.device_index) else {
                continue;
            };
            let label = device_row_label(state, dev, &name_counts);
            draw_button(
                canvas,
                fonts,
                ButtonSpec::new(
                    row.main_rect,
                    &label,
                    dev.connected || row.is_connecting,
                    20.0,
                ),
            );
            if let Some(rm) = row.remove_rect {
                draw_button(
                    canvas,
                    fonts,
                    ButtonSpec::new(rm, loc::MENU_BT_REMOVE, false, 20.0),
                );
            }
        }
    }

    if let Some((prev_b, next_b)) = tab.pagination {
        let prev_label = loc::format_menu_bt_prev_page(tab.page + 1, tab.total_pages);
        let next_label = loc::format_menu_bt_next_page(tab.page + 1, tab.total_pages);
        draw_button(
            canvas,
            fonts,
            ButtonSpec::new(prev_b, &prev_label, false, 20.0),
        );
        draw_button(
            canvas,
            fonts,
            ButtonSpec::new(next_b, &next_label, false, 20.0),
        );
    }
}

#[cfg(test)]
mod tests;
