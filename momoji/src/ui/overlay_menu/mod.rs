mod layout;
mod tab_basic;
mod tab_bluetooth;
mod tab_draft;
mod tab_input;
mod tab_text;

#[allow(unused_imports)] // public re-export kept for menu layout callers and tests
pub use layout::{compute_menu_layout, compute_menu_layout_for, MenuLayout};

use crate::kernel::{
    BtDeviceRow, BtStatusKind, ImePrefs, PhysicalKeyboardLayout, ScreenOrientation, SpaceWidthMode,
    VerticalImeArrowMode, WriterFontFamily, WritingDirection, AUTO_RUBY_MODE_DEFAULT,
    DRAFT_FOCUS_MODE_DEFAULT, FONT_FAMILY_DEFAULT, FONT_SIZE_DEFAULT_PX, FONT_WEIGHT_DEFAULT,
    SCREEN_ORIENTATION_DEFAULT, WRITING_DIRECTION_DEFAULT,
};
use crate::locale::active as loc;
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use crate::ui::primitives::{draw_button, ButtonSpec};
use crate::writer::{DraftSummary, TYPESET_PROFILE_JA};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuTab {
    Basic,
    Text,
    Input,
    Draft,
    Bluetooth,
}

impl MenuTab {
    pub const ALL: [Self; 5] = [
        Self::Basic,
        Self::Text,
        Self::Input,
        Self::Draft,
        Self::Bluetooth,
    ];
    pub const NO_BLUETOOTH: [Self; 4] = [Self::Basic, Self::Text, Self::Input, Self::Draft];

    pub const fn visible_tabs(has_bluetooth: bool) -> &'static [Self] {
        if has_bluetooth {
            &Self::ALL
        } else {
            &Self::NO_BLUETOOTH
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Basic => loc::MENU_TAB_BASIC,
            Self::Text => loc::MENU_TAB_TEXT,
            Self::Input => loc::MENU_TAB_INPUT,
            Self::Draft => loc::MENU_TAB_DRAFT,
            Self::Bluetooth => loc::MENU_TAB_BLUETOOTH,
        }
    }
}

#[derive(Debug, Clone)]
pub struct OverlayMenuState {
    pub active_tab: MenuTab,
    pub exit_confirm_armed: bool,
    pub has_bluetooth: bool,
    pub device_name: &'static str,
    pub genko_cells_per_sheet: usize,
    pub brightness: u8,
    pub warmth: u8,
    pub has_brightness: bool,
    pub has_warmth: bool,
    pub battery_pct: u8,
    pub is_charging: bool,
    pub direction: WritingDirection,
    pub orientation: ScreenOrientation,
    pub font_size_px: u16,
    pub font_weight: i8,
    pub font_family: WriterFontFamily,
    pub ime: ImePrefs,
    pub draft_focus_mode: bool,
    pub ruby_features_enabled: bool,
    pub auto_ruby_mode: bool,
    pub drafts: Vec<DraftSummary>,
    pub current_draft_id: String,
    pub draft_page: usize,
    pub user_dict_word_count: usize,
    // Phase 4C `[ 原稿 ]` workspace-row state (buttons render inverted
    // while active).
    pub outline_open: bool,
    pub split_enabled: bool,
    pub split_diff_enabled: bool,
    pub open_draft_in_secondary: bool,
    // Bluetooth tab state
    pub bt_powered: bool,
    pub bt_scanning: bool,
    pub bt_status: BtStatusKind,
    pub bt_connecting_mac: Option<String>,
    pub bt_active_keyboard_name: Option<String>,
    pub bt_devices: Vec<BtDeviceRow>,
    pub bt_page: usize,
}

impl Default for OverlayMenuState {
    fn default() -> Self {
        // Writing defaults use the `kernel` types and constants shared with
        // the persisted configuration defaults so the menu DTO and config
        // cannot drift apart silently without a `ui -> config` edge.
        Self {
            active_tab: MenuTab::Basic,
            exit_confirm_armed: false,
            has_bluetooth: true,
            device_name: "Kobo",
            genko_cells_per_sheet: TYPESET_PROFILE_JA.genko_cells_per_sheet(),
            brightness: 0,
            warmth: 0,
            has_brightness: false,
            has_warmth: false,
            battery_pct: 0,
            is_charging: false,
            direction: WRITING_DIRECTION_DEFAULT,
            orientation: SCREEN_ORIENTATION_DEFAULT,
            font_size_px: FONT_SIZE_DEFAULT_PX,
            font_weight: FONT_WEIGHT_DEFAULT,
            font_family: FONT_FAMILY_DEFAULT,
            ime: ImePrefs::default(),
            draft_focus_mode: DRAFT_FOCUS_MODE_DEFAULT,
            ruby_features_enabled: TYPESET_PROFILE_JA.ruby_features_enabled,
            auto_ruby_mode: AUTO_RUBY_MODE_DEFAULT,
            drafts: Vec::new(),
            current_draft_id: String::new(),
            draft_page: 0,
            user_dict_word_count: 0,
            outline_open: false,
            split_enabled: false,
            split_diff_enabled: false,
            open_draft_in_secondary: false,
            bt_powered: false,
            bt_scanning: false,
            bt_status: BtStatusKind::Idle,
            bt_connecting_mac: None,
            bt_active_keyboard_name: None,
            bt_devices: Vec::new(),
            bt_page: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuTouchAction {
    None,
    CloseMenu,
    SelectTab(MenuTab),
    SetBrightness(u8),
    SetWarmth(u8),
    SetDirection(WritingDirection),
    SetOrientation(ScreenOrientation),
    SetFontSize(u16),
    SetFontWeight(i8),
    SetFontFamily(WriterFontFamily),
    SetNativeImeMode(bool),
    SetKeyboardLayout(PhysicalKeyboardLayout),
    SetSpaceWidthMode(SpaceWidthMode),
    SetVerticalArrowMode(VerticalImeArrowMode),
    SetDraftFocusMode(bool),
    SetAutoRubyMode(bool),
    CreateNewDraft,
    SaveCurrentDraft,
    ReloadUserDict,
    SelectDraft(String),
    SetDraftPage(usize),
    // Phase 4C `[ 原稿 ]` workspace row.
    ToggleOutline,
    ToggleSplitScreen,
    ToggleSplitDiff,
    ToggleOpenDraftInSecondary,
    OpenDraftInSecondary(String),
    BtTogglePower(bool),
    BtToggleScan,
    BtConnectDevice(String),
    BtDisconnectDevice(String),
    BtCancelConnect,
    BtRemoveDevice(String),
    BtSetPage(usize),
    FullRefresh,
    ArmExitConfirm,
    ConfirmExit,
}

fn effective_active_tab(state: &OverlayMenuState) -> MenuTab {
    if !state.has_bluetooth && state.active_tab == MenuTab::Bluetooth {
        MenuTab::Basic
    } else {
        state.active_tab
    }
}

pub fn render_overlay_menu(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    state: &OverlayMenuState,
) {
    let layout = compute_menu_layout_for(canvas.width, canvas.height, state.has_bluetooth);
    let active_tab = effective_active_tab(state);
    let c = layout.card;

    // Crisp E-Ink card with double border
    canvas.fill_rect(c, 0xFF);
    canvas.stroke_rect(c, 4.0, 0x00);

    fonts.draw_text(
        canvas,
        loc::MENU_TITLE,
        c.left + 24.0,
        c.top + 48.0,
        TextStyle::new(WriterFontFamily::Gothic, 28.0, 2, 0x00),
        None,
    );
    if state.battery_pct <= 100 {
        let bat = loc::format_menu_battery(state.battery_pct, state.is_charging);
        let bw = fonts.measure_text(&bat, WriterFontFamily::Gothic, 22.0, 0);
        fonts.draw_text(
            canvas,
            &bat,
            layout.close_btn.left - bw - 18.0,
            c.top + 46.0,
            TextStyle::new(WriterFontFamily::Gothic, 22.0, 0, 0x00),
            None,
        );
    }
    canvas.fill_rect(layout.close_btn, 0xFF);
    canvas.stroke_rect(layout.close_btn, 2.0, 0x00);
    canvas.draw_cross(
        layout.close_btn.center_x(),
        layout.close_btn.center_y(),
        20.0,
        3.0,
        0x00,
    );
    canvas.draw_hline(
        c.left + 16.0,
        c.right - 16.0,
        layout.header_div_y,
        2.0,
        0x00,
    );

    for &(tab, rect) in &layout.tab_btns {
        draw_button(
            canvas,
            fonts,
            ButtonSpec::new(rect, tab.label(), active_tab == tab, 23.0),
        );
    }
    canvas.draw_hline(c.left + 16.0, c.right - 16.0, layout.tab_div_y, 2.0, 0x00);

    match active_tab {
        MenuTab::Basic => tab_basic::render(canvas, fonts, &layout, state),
        MenuTab::Text => tab_text::render(canvas, fonts, &layout, state),
        MenuTab::Input => tab_input::render(canvas, fonts, &layout, state),
        MenuTab::Draft => tab_draft::render(canvas, fonts, &layout, state),
        MenuTab::Bluetooth => tab_bluetooth::render(canvas, fonts, &layout, state),
    }

    canvas.draw_hline(
        c.left + 16.0,
        c.right - 16.0,
        layout.bottom_div_y,
        2.0,
        0x00,
    );
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(layout.refresh_btn, loc::MENU_REFRESH_BTN, false, 23.0),
    );
    let exit_label = if state.exit_confirm_armed {
        loc::MENU_EXIT_ARMED.to_string()
    } else {
        loc::format_menu_exit_default(state.device_name)
    };
    draw_button(
        canvas,
        fonts,
        ButtonSpec::new(layout.exit_btn, &exit_label, state.exit_confirm_armed, 23.0),
    );
}

pub fn hit_test_overlay_menu(
    logical_w: usize,
    logical_h: usize,
    state: &OverlayMenuState,
    x: f32,
    y: f32,
) -> MenuTouchAction {
    let layout = compute_menu_layout_for(logical_w, logical_h, state.has_bluetooth);
    let active_tab = effective_active_tab(state);
    if !layout.card.contains(x, y) || layout.close_btn.contains(x, y) {
        return MenuTouchAction::CloseMenu;
    }
    for &(tab, rect) in &layout.tab_btns {
        if rect.contains(x, y) {
            return MenuTouchAction::SelectTab(tab);
        }
    }
    if layout.refresh_btn.contains(x, y) {
        return MenuTouchAction::FullRefresh;
    }
    if layout.exit_btn.contains(x, y) {
        return if state.exit_confirm_armed {
            MenuTouchAction::ConfirmExit
        } else {
            MenuTouchAction::ArmExitConfirm
        };
    }

    match active_tab {
        MenuTab::Basic => tab_basic::hit_test(&layout, state, x, y),
        MenuTab::Text => tab_text::hit_test(&layout, state, x, y),
        MenuTab::Input => tab_input::hit_test(&layout, state, x, y),
        MenuTab::Draft => tab_draft::hit_test(&layout, state, x, y),
        MenuTab::Bluetooth => tab_bluetooth::hit_test(&layout, state, x, y),
    }
}
