use crate::config::{
    font_weight_jp_label, ScreenOrientation, WriterFontFamily, FONT_SIZE_DEFAULT_PX,
    FONT_SIZE_MAX_PX, FONT_SIZE_MIN_PX, FONT_SIZE_STEP_PX, FONT_WEIGHT_DEFAULT, FONT_WEIGHT_MAX,
    FONT_WEIGHT_MIN,
};
use crate::ime::{
    PhysicalKeyboardLayout, SpaceWidthMode, VerticalImeArrowMode, WritingDirection,
};
use crate::render::{GrayCanvas, RectF, SwashFontEngine};
use crate::writer::{format_genko_sheets, DraftSummary};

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

    pub fn jp_label(self) -> &'static str {
        match self {
            Self::Basic => "基本",
            Self::Text => "文字",
            Self::Input => "入力",
            Self::Draft => "原稿",
            Self::Bluetooth => "接続",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtDeviceRow {
    pub mac: String,
    pub name: String,
    pub paired: bool,
    pub connected: bool,
    pub is_hid: bool,
}

#[derive(Debug, Clone)]
pub struct OverlayMenuState {
    pub active_tab: MenuTab,
    pub exit_confirm_armed: bool,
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
    pub japanese_mode: bool,
    pub keyboard_layout: PhysicalKeyboardLayout,
    pub space_width_mode: SpaceWidthMode,
    pub vertical_arrow_mode: VerticalImeArrowMode,
    pub draft_focus_mode: bool,
    pub drafts: Vec<DraftSummary>,
    pub current_draft_id: String,
    pub draft_page: usize,
    pub user_dict_word_count: usize,
    // Bluetooth tab state
    pub bt_powered: bool,
    pub bt_scanning: bool,
    pub bt_status_text: String,
    pub bt_passkey_hint: Option<String>,
    pub bt_connecting_mac: Option<String>,
    pub bt_active_keyboard_name: Option<String>,
    pub bt_devices: Vec<BtDeviceRow>,
    pub bt_page: usize,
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
    SetJapaneseMode(bool),
    SetKeyboardLayout(PhysicalKeyboardLayout),
    SetSpaceWidthMode(SpaceWidthMode),
    SetVerticalArrowMode(VerticalImeArrowMode),
    SetDraftFocusMode(bool),
    CreateNewDraft,
    SaveCurrentDraft,
    ReloadUserDict,
    SelectDraft(String),
    SetDraftPage(usize),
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

pub struct MenuLayout {
    pub card: RectF,
    pub close_btn: RectF,
    pub header_div_y: f32,
    pub tab_btns: Vec<(MenuTab, RectF)>,
    pub tab_div_y: f32,
    pub body_top: f32,
    pub body_bottom: f32,
    pub bottom_div_y: f32,
    pub refresh_btn: RectF,
    pub exit_btn: RectF,
}

pub fn compute_menu_layout(logical_w: usize, logical_h: usize) -> MenuLayout {
    let w = logical_w as f32;
    let h = logical_h as f32;
    let card_w = (w - 48.0).min(880.0);
    let card_h = (h - 48.0).min(940.0);
    let left = (w - card_w) * 0.5;
    let top = (h - card_h) * 0.5;
    let card = RectF::new(left, top, left + card_w, top + card_h);

    let close_btn = RectF::new(card.right - 84.0, card.top + 12.0, card.right - 16.0, card.top + 64.0);
    let header_div_y = card.top + 74.0;

    let tab_top = header_div_y + 12.0;
    let tab_h = 56.0;
    let tab_gap = 10.0;
    let inner_left = card.left + 20.0;
    let inner_right = card.right - 20.0;
    let tab_count = MenuTab::ALL.len() as f32;
    let tab_w = ((inner_right - inner_left) - tab_gap * (tab_count - 1.0)) / tab_count;
    let tab_btns: Vec<(MenuTab, RectF)> = MenuTab::ALL
        .iter()
        .enumerate()
        .map(|(i, &tab)| {
            let x0 = inner_left + (i as f32) * (tab_w + tab_gap);
            (tab, RectF::new(x0, tab_top, x0 + tab_w, tab_top + tab_h))
        })
        .collect();

    let tab_div_y = tab_top + tab_h + 12.0;
    let bottom_div_y = card.bottom - 88.0;
    let btn_top = bottom_div_y + 14.0;
    let btn_bot = card.bottom - 16.0;
    let half_w = (inner_right - inner_left - 16.0) * 0.5;
    let refresh_btn = RectF::new(inner_left, btn_top, inner_left + half_w, btn_bot);
    let exit_btn = RectF::new(inner_left + half_w + 16.0, btn_top, inner_right, btn_bot);

    MenuLayout {
        card,
        close_btn,
        header_div_y,
        tab_btns,
        tab_div_y,
        body_top: tab_div_y + 16.0,
        body_bottom: bottom_div_y - 12.0,
        bottom_div_y,
        refresh_btn,
        exit_btn,
    }
}

fn draw_button(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    rect: RectF,
    label: &str,
    selected: bool,
    font_size: f32,
) {
    if selected {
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
        if selected { 2 } else { 0 },
        if selected { 0xFF } else { 0x00 },
    );
}

fn draw_bar(canvas: &mut GrayCanvas, rect: RectF, ratio: f32) {
    canvas.fill_rect(rect, 0xFF);
    canvas.stroke_rect(rect, 2.0, 0x00);
    let fill_w = (rect.width() - 8.0) * ratio.clamp(0.0, 1.0);
    if fill_w > 1.0 {
        canvas.fill_rect(
            RectF::new(rect.left + 4.0, rect.top + 4.0, rect.left + 4.0 + fill_w, rect.bottom - 4.0),
            0x00,
        );
    }
}

fn slider_row_rects(left: f32, right: f32, y: f32, h: f32) -> (RectF, RectF, RectF, RectF) {
    let reset = RectF::new(left, y, left + 96.0, y + h);
    let minus = RectF::new(reset.right + 10.0, y, reset.right + 80.0, y + h);
    let plus = RectF::new(right - 70.0, y, right, y + h);
    let bar = RectF::new(minus.right + 10.0, y + 6.0, plus.left - 10.0, y + h - 6.0);
    (reset, minus, bar, plus)
}

fn pair_row_rects(left: f32, right: f32, y: f32, h: f32) -> (RectF, RectF) {
    let w = (right - left - 14.0) * 0.5;
    (
        RectF::new(left, y, left + w, y + h),
        RectF::new(left + w + 14.0, y, right, y + h),
    )
}

pub fn render_overlay_menu(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    state: &OverlayMenuState,
) {
    let layout = compute_menu_layout(canvas.width, canvas.height);
    let c = layout.card;

    // Crisp E-Ink card with double border
    canvas.fill_rect(c, 0xFF);
    canvas.stroke_rect(c, 4.0, 0x00);

    fonts.draw_text(
        canvas,
        "設定メニュー",
        c.left + 24.0,
        c.top + 48.0,
        WriterFontFamily::Gothic,
        28.0,
        2,
        0x00,
        None,
    );
    if state.battery_pct <= 100 {
        let bat = if state.is_charging {
            format!("充電中 {}%", state.battery_pct)
        } else {
            format!("電池 {}%", state.battery_pct)
        };
        let bw = fonts.measure_text(&bat, WriterFontFamily::Gothic, 22.0, 0);
        fonts.draw_text(
            canvas,
            &bat,
            layout.close_btn.left - bw - 18.0,
            c.top + 46.0,
            WriterFontFamily::Gothic,
            22.0,
            0,
            0x00,
            None,
        );
    }
    draw_button(canvas, fonts, layout.close_btn, "✕", false, 26.0);
    canvas.draw_hline(c.left + 16.0, c.right - 16.0, layout.header_div_y, 2.0, 0x00);

    for &(tab, rect) in &layout.tab_btns {
        draw_button(canvas, fonts, rect, tab.jp_label(), state.active_tab == tab, 23.0);
    }
    canvas.draw_hline(c.left + 16.0, c.right - 16.0, layout.tab_div_y, 2.0, 0x00);

    let left = c.left + 24.0;
    let right = c.right - 24.0;
    let top = layout.body_top;

    match state.active_tab {
        MenuTab::Basic => {
            let b_label = if state.has_brightness {
                format!("明るさ　{}%", state.brightness)
            } else {
                format!("明るさ　{}% (未検出)", state.brightness)
            };
            fonts.draw_text(canvas, &b_label, left, top + 24.0, WriterFontFamily::Gothic, 23.0, 1, 0x00, None);
            let (b_off, b_m, b_bar, b_p) = slider_row_rects(left, right, top + 36.0, 56.0);
            draw_button(canvas, fonts, b_off, "消灯", state.brightness == 0, 22.0);
            draw_button(canvas, fonts, b_m, "−", false, 26.0);
            draw_bar(canvas, b_bar, state.brightness as f32 / 100.0);
            draw_button(canvas, fonts, b_p, "＋", false, 26.0);

            let y2 = top + 116.0;
            let w_label = if state.has_warmth {
                format!("色温度　{}%", state.warmth)
            } else {
                format!("色温度　{}% (未検出)", state.warmth)
            };
            fonts.draw_text(canvas, &w_label, left, y2 + 24.0, WriterFontFamily::Gothic, 23.0, 1, 0x00, None);
            let (w_rst, w_m, w_bar, w_p) = slider_row_rects(left, right, y2 + 36.0, 56.0);
            draw_button(canvas, fonts, w_rst, "標準", state.warmth == 0, 22.0);
            draw_button(canvas, fonts, w_m, "−", false, 26.0);
            draw_bar(canvas, w_bar, state.warmth as f32 / 100.0);
            draw_button(canvas, fonts, w_p, "＋", false, 26.0);

            let y3 = top + 232.0;
            fonts.draw_text(canvas, "書字方向", left, y3 + 24.0, WriterFontFamily::Gothic, 23.0, 1, 0x00, None);
            let (v_btn, h_btn) = pair_row_rects(left, right, y3 + 36.0, 58.0);
            draw_button(canvas, fonts, v_btn, "縦書き", state.direction == WritingDirection::VerticalRl, 24.0);
            draw_button(canvas, fonts, h_btn, "横書き", state.direction == WritingDirection::Horizontal, 24.0);

            let y4 = top + 350.0;
            fonts.draw_text(canvas, "画面の向き", left, y4 + 24.0, WriterFontFamily::Gothic, 23.0, 1, 0x00, None);
            let ow = (right - left - 30.0) / 4.0;
            for (i, orient) in ScreenOrientation::ALL.iter().enumerate() {
                let r = RectF::new(
                    left + (i as f32) * (ow + 10.0),
                    y4 + 36.0,
                    left + (i as f32) * (ow + 10.0) + ow,
                    y4 + 94.0,
                );
                draw_button(canvas, fonts, r, orient.jp_label(), state.orientation == *orient, 22.0);
            }
        }
        MenuTab::Text => {
            fonts.draw_text(canvas, "プレビュー", left, top + 24.0, WriterFontFamily::Gothic, 23.0, 1, 0x00, None);
            let preview_box = RectF::new(left, top + 34.0, right, top + 150.0);
            canvas.fill_rect(preview_box, 0xFF);
            canvas.stroke_rect(preview_box, 2.0, 0x00);
            fonts.draw_text_centered(
                canvas,
                "面白き 事も無き世を 面白く",
                preview_box,
                state.font_family,
                (state.font_size_px as f32).min(54.0),
                state.font_weight,
                0x00,
            );

            let y2 = top + 170.0;
            let s_label = format!("文字サイズ　{}px", state.font_size_px);
            fonts.draw_text(canvas, &s_label, left, y2 + 24.0, WriterFontFamily::Gothic, 23.0, 1, 0x00, None);
            let (s_rst, s_m, s_bar, s_p) = slider_row_rects(left, right, y2 + 36.0, 56.0);
            draw_button(canvas, fonts, s_rst, "標準", state.font_size_px == FONT_SIZE_DEFAULT_PX, 22.0);
            draw_button(canvas, fonts, s_m, "−", false, 26.0);
            let s_ratio = (state.font_size_px - FONT_SIZE_MIN_PX) as f32
                / (FONT_SIZE_MAX_PX - FONT_SIZE_MIN_PX) as f32;
            draw_bar(canvas, s_bar, s_ratio);
            draw_button(canvas, fonts, s_p, "＋", false, 26.0);

            let y3 = top + 286.0;
            let w_label = format!("文字の太さ　{}", font_weight_jp_label(state.font_weight));
            fonts.draw_text(canvas, &w_label, left, y3 + 24.0, WriterFontFamily::Gothic, 23.0, 1, 0x00, None);
            let (w_rst, w_m, w_bar, w_p) = slider_row_rects(left, right, y3 + 36.0, 56.0);
            draw_button(canvas, fonts, w_rst, "標準", state.font_weight == FONT_WEIGHT_DEFAULT, 22.0);
            draw_button(canvas, fonts, w_m, "−", false, 26.0);
            let w_ratio = (state.font_weight - FONT_WEIGHT_MIN) as f32
                / (FONT_WEIGHT_MAX - FONT_WEIGHT_MIN) as f32;
            draw_bar(canvas, w_bar, w_ratio);
            draw_button(canvas, fonts, w_p, "＋", false, 26.0);

            let y4 = top + 402.0;
            fonts.draw_text(canvas, "書体", left, y4 + 24.0, WriterFontFamily::Gothic, 23.0, 1, 0x00, None);
            let fw = (right - left - 24.0) / 3.0;
            for (i, fam) in WriterFontFamily::ALL.iter().enumerate() {
                let r = RectF::new(
                    left + (i as f32) * (fw + 12.0),
                    y4 + 36.0,
                    left + (i as f32) * (fw + 12.0) + fw,
                    y4 + 98.0,
                );
                if state.font_family == *fam {
                    canvas.fill_rect(r, 0x00);
                } else {
                    canvas.fill_rect(r, 0xFF);
                    canvas.stroke_rect(r, 2.0, 0x00);
                }
                fonts.draw_text_centered(
                    canvas,
                    fam.jp_label(),
                    r,
                    *fam,
                    26.0,
                    if state.font_family == *fam { 2 } else { 0 },
                    if state.font_family == *fam { 0xFF } else { 0x00 },
                );
            }
        }
        MenuTab::Input => {
            let rows = [
                ("内蔵IME 入力モード", "あ 日本語", "A 直接英数", state.japanese_mode),
                (
                    "物理キーボード配列",
                    PhysicalKeyboardLayout::Us.jp_label(),
                    PhysicalKeyboardLayout::Jis.jp_label(),
                    state.keyboard_layout == PhysicalKeyboardLayout::Us,
                ),
                (
                    "未変換時の空白キー",
                    SpaceWidthMode::GenkoFullWidth.jp_label(),
                    SpaceWidthMode::MarkdownHalfWidth.jp_label(),
                    state.space_width_mode == SpaceWidthMode::GenkoFullWidth,
                ),
                (
                    "縦書き変換中の矢印キー",
                    VerticalImeArrowMode::StandardIme.jp_label(),
                    VerticalImeArrowMode::VisualDirection.jp_label(),
                    state.vertical_arrow_mode == VerticalImeArrowMode::StandardIme,
                ),
                ("執筆モード (Ctrl+D)", "通常編集", "集中打稿", !state.draft_focus_mode),
            ];
            for (i, &(title, left_lbl, right_lbl, left_sel)) in rows.iter().enumerate() {
                let ry = top + (i as f32) * 102.0;
                fonts.draw_text(canvas, title, left, ry + 22.0, WriterFontFamily::Gothic, 22.0, 1, 0x00, None);
                let (lbtn, rbtn) = pair_row_rects(left, right, ry + 32.0, 54.0);
                draw_button(canvas, fonts, lbtn, left_lbl, left_sel, 22.0);
                draw_button(canvas, fonts, rbtn, right_lbl, !left_sel, 22.0);
            }
        }
        MenuTab::Draft => {
            let bw = (right - left - 20.0) / 3.0;
            let new_btn = RectF::new(left, top + 6.0, left + bw, top + 62.0);
            let save_btn = RectF::new(new_btn.right + 10.0, top + 6.0, new_btn.right + 10.0 + bw, top + 62.0);
            let dict_btn = RectF::new(save_btn.right + 10.0, top + 6.0, right, top + 62.0);
            draw_button(canvas, fonts, new_btn, "＋ 新規原稿", false, 22.0);
            draw_button(canvas, fonts, save_btn, "今すぐ保存", false, 22.0);
            let dict_lbl = format!("辞書再読込({})", state.user_dict_word_count);
            draw_button(canvas, fonts, dict_btn, &dict_lbl, false, 20.0);

            let per_page = 5usize;
            let total_pages = state.drafts.len().div_ceil(per_page).max(1);
            let page = state.draft_page.min(total_pages - 1);
            let header = format!(
                "本機内の原稿一覧（.adds/kobodeck/drafts）  {}/{}",
                page + 1,
                total_pages
            );
            fonts.draw_text(canvas, &header, left, top + 96.0, WriterFontFamily::Gothic, 21.0, 1, 0x00, None);

            let start = page * per_page;
            for (slot, draft) in state.drafts.iter().skip(start).take(per_page).enumerate() {
                let ry = top + 110.0 + (slot as f32) * 72.0;
                let rect = RectF::new(left, ry, right, ry + 62.0);
                let is_cur = draft.id == state.current_draft_id;
                let label = format!(
                    "{}  ({}字 / {}枚)",
                    draft.title_preview,
                    draft.char_count,
                    format_genko_sheets(draft.char_count)
                );
                draw_button(canvas, fonts, rect, &label, is_cur, 22.0);
            }

            if total_pages > 1 {
                let py = layout.body_bottom - 52.0;
                let (prev_b, next_b) = pair_row_rects(left, right, py, 48.0);
                draw_button(canvas, fonts, prev_b, "◀ 前のページ", false, 21.0);
                draw_button(canvas, fonts, next_b, "次のページ ▶", false, 21.0);
            }
        }
        MenuTab::Bluetooth => {
            let (pwr_btn, scan_btn) = pair_row_rects(left, right, top + 6.0, 58.0);
            draw_button(
                canvas,
                fonts,
                pwr_btn,
                if state.bt_powered { "Bluetooth: ON" } else { "Bluetooth: OFF" },
                state.bt_powered,
                23.0,
            );
            draw_button(
                canvas,
                fonts,
                scan_btn,
                if state.bt_scanning { "スキャン停止" } else { "周辺をスキャン" },
                state.bt_scanning,
                23.0,
            );

            let kb_info = match &state.bt_active_keyboard_name {
                Some(name) => format!("入力中キーボード: {}（入力可能）", name),
                None => "入力中キーボード: 未接続（ペアリング後に自動接続）".to_string(),
            };
            fonts.draw_text(canvas, &kb_info, left, top + 94.0, WriterFontFamily::Gothic, 21.0, 1, 0x00, None);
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
                format!(
                    "{} ／ 一覧 {}件",
                    effective_status,
                    state.bt_devices.len()
                )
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


            let mut list_top = top + 142.0;
            if let Some(ref passkey) = state.bt_passkey_hint {
                let box_r = RectF::new(left, list_top, right, list_top + 56.0);
                canvas.fill_rect(box_r, 0x00);
                fonts.draw_text_centered(
                    canvas,
                    passkey,
                    box_r,
                    WriterFontFamily::Gothic,
                    24.0,
                    2,
                    0xFF,
                );
                list_top += 66.0;
            }

            let per_page = 4usize;
            let total_pages = state.bt_devices.len().div_ceil(per_page).max(1);
            let page = state.bt_page.min(total_pages - 1);
            let start = page * per_page;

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
                for (slot, dev) in state.bt_devices.iter().skip(start).take(per_page).enumerate() {
                    let ry = list_top + (slot as f32) * 74.0;
                    let is_connecting = state
                        .bt_connecting_mac
                        .as_deref()
                        .map(|m| m.eq_ignore_ascii_case(&dev.mac))
                        .unwrap_or(false);
                    let can_remove = (dev.paired || dev.connected) && !is_connecting;
                    let (main_rect, remove_rect) = if can_remove {
                        let remove_w = 116.0;
                        let gap = 10.0;
                        (
                            RectF::new(left, ry, right - remove_w - gap, ry + 64.0),
                            Some(RectF::new(right - remove_w, ry, right, ry + 64.0)),
                        )
                    } else {
                        (RectF::new(left, ry, right, ry + 64.0), None)
                    };
                    let tag = if is_connecting {
                        "接続中... / タップで中止"
                    } else if dev.connected {
                        if state.bt_active_keyboard_name.is_some() {
                            "接続中(入力可) / タップで切断"
                        } else {
                            "BT接続済(HID未確立) / タップで切断"
                        }
                    } else if dev.paired {
                        if dev.is_hid {
                            "HID・ペア済 / タップで接続"
                        } else {
                            "ペア済 / タップで接続"
                        }
                    } else if dev.is_hid {
                        "HID・未ペア / タップで接続"
                    } else {
                        "未ペア / タップで接続"
                    };
                    let label = format!("{}  [{}]", dev.name, tag);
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
                let py = layout.body_bottom - 52.0;
                let (prev_b, next_b) = pair_row_rects(left, right, py, 48.0);
                let prev_label = format!("◀ 前のページ ({}/{})", page + 1, total_pages);
                let next_label = format!("次のページ ({}/{}) ▶", page + 1, total_pages);
                draw_button(canvas, fonts, prev_b, &prev_label, false, 20.0);
                draw_button(canvas, fonts, next_b, &next_label, false, 20.0);
            }
        }
    }

    canvas.draw_hline(c.left + 16.0, c.right - 16.0, layout.bottom_div_y, 2.0, 0x00);
    draw_button(canvas, fonts, layout.refresh_btn, "画面リフレッシュ", false, 23.0);
    let exit_label = if state.exit_confirm_armed {
        "もう一度タップで終了"
    } else {
        "Koboに戻る"
    };
    draw_button(canvas, fonts, layout.exit_btn, exit_label, state.exit_confirm_armed, 23.0);
}

pub fn hit_test_overlay_menu(
    logical_w: usize,
    logical_h: usize,
    state: &OverlayMenuState,
    x: f32,
    y: f32,
) -> MenuTouchAction {
    let layout = compute_menu_layout(logical_w, logical_h);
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

    let left = layout.card.left + 24.0;
    let right = layout.card.right - 24.0;
    let top = layout.body_top;

    match state.active_tab {
        MenuTab::Basic => {
            let (b_off, b_m, b_bar, b_p) = slider_row_rects(left, right, top + 36.0, 56.0);
            if b_off.contains(x, y) {
                return MenuTouchAction::SetBrightness(0);
            }
            if b_m.contains(x, y) {
                return MenuTouchAction::SetBrightness(state.brightness.saturating_sub(10));
            }
            if b_p.contains(x, y) {
                return MenuTouchAction::SetBrightness((state.brightness + 10).min(100));
            }
            if b_bar.contains(x, y) {
                let pct = (((x - b_bar.left) / b_bar.width().max(1.0)) * 100.0).round() as u8;
                return MenuTouchAction::SetBrightness(pct.min(100));
            }

            let y2 = top + 116.0;
            let (w_rst, w_m, w_bar, w_p) = slider_row_rects(left, right, y2 + 36.0, 56.0);
            if w_rst.contains(x, y) {
                return MenuTouchAction::SetWarmth(0);
            }
            if w_m.contains(x, y) {
                return MenuTouchAction::SetWarmth(state.warmth.saturating_sub(10));
            }
            if w_p.contains(x, y) {
                return MenuTouchAction::SetWarmth((state.warmth + 10).min(100));
            }
            if w_bar.contains(x, y) {
                let pct = (((x - w_bar.left) / w_bar.width().max(1.0)) * 100.0).round() as u8;
                return MenuTouchAction::SetWarmth(pct.min(100));
            }

            let y3 = top + 232.0;
            let (v_btn, h_btn) = pair_row_rects(left, right, y3 + 36.0, 58.0);
            if v_btn.contains(x, y) {
                return MenuTouchAction::SetDirection(WritingDirection::VerticalRl);
            }
            if h_btn.contains(x, y) {
                return MenuTouchAction::SetDirection(WritingDirection::Horizontal);
            }

            let y4 = top + 350.0;
            let ow = (right - left - 30.0) / 4.0;
            for (i, orient) in ScreenOrientation::ALL.iter().enumerate() {
                let r = RectF::new(
                    left + (i as f32) * (ow + 10.0),
                    y4 + 36.0,
                    left + (i as f32) * (ow + 10.0) + ow,
                    y4 + 94.0,
                );
                if r.contains(x, y) {
                    return MenuTouchAction::SetOrientation(*orient);
                }
            }
        }
        MenuTab::Text => {
            let y2 = top + 170.0;
            let (s_rst, s_m, s_bar, s_p) = slider_row_rects(left, right, y2 + 36.0, 56.0);
            if s_rst.contains(x, y) {
                return MenuTouchAction::SetFontSize(FONT_SIZE_DEFAULT_PX);
            }
            if s_m.contains(x, y) {
                return MenuTouchAction::SetFontSize(
                    state.font_size_px.saturating_sub(FONT_SIZE_STEP_PX).max(FONT_SIZE_MIN_PX),
                );
            }
            if s_p.contains(x, y) {
                return MenuTouchAction::SetFontSize(
                    (state.font_size_px + FONT_SIZE_STEP_PX).min(FONT_SIZE_MAX_PX),
                );
            }
            if s_bar.contains(x, y) {
                let ratio = ((x - s_bar.left) / s_bar.width().max(1.0)).clamp(0.0, 1.0);
                let steps = ((ratio * (FONT_SIZE_MAX_PX - FONT_SIZE_MIN_PX) as f32)
                    / FONT_SIZE_STEP_PX as f32)
                    .round() as u16;
                return MenuTouchAction::SetFontSize(
                    (FONT_SIZE_MIN_PX + steps * FONT_SIZE_STEP_PX).min(FONT_SIZE_MAX_PX),
                );
            }

            let y3 = top + 286.0;
            let (w_rst, w_m, w_bar, w_p) = slider_row_rects(left, right, y3 + 36.0, 56.0);
            if w_rst.contains(x, y) {
                return MenuTouchAction::SetFontWeight(FONT_WEIGHT_DEFAULT);
            }
            if w_m.contains(x, y) {
                return MenuTouchAction::SetFontWeight((state.font_weight - 1).max(FONT_WEIGHT_MIN));
            }
            if w_p.contains(x, y) {
                return MenuTouchAction::SetFontWeight((state.font_weight + 1).min(FONT_WEIGHT_MAX));
            }
            if w_bar.contains(x, y) {
                let ratio = ((x - w_bar.left) / w_bar.width().max(1.0)).clamp(0.0, 1.0);
                let idx = (ratio * (FONT_WEIGHT_MAX - FONT_WEIGHT_MIN) as f32).round() as i8;
                return MenuTouchAction::SetFontWeight((FONT_WEIGHT_MIN + idx).clamp(FONT_WEIGHT_MIN, FONT_WEIGHT_MAX));
            }

            let y4 = top + 402.0;
            let fw = (right - left - 24.0) / 3.0;
            for (i, fam) in WriterFontFamily::ALL.iter().enumerate() {
                let r = RectF::new(
                    left + (i as f32) * (fw + 12.0),
                    y4 + 36.0,
                    left + (i as f32) * (fw + 12.0) + fw,
                    y4 + 98.0,
                );
                if r.contains(x, y) {
                    return MenuTouchAction::SetFontFamily(*fam);
                }
            }
        }
        MenuTab::Input => {
            for i in 0..5 {
                let ry = top + (i as f32) * 102.0;
                let (lbtn, rbtn) = pair_row_rects(left, right, ry + 32.0, 54.0);
                if lbtn.contains(x, y) {
                    return match i {
                        0 => MenuTouchAction::SetJapaneseMode(true),
                        1 => MenuTouchAction::SetKeyboardLayout(PhysicalKeyboardLayout::Us),
                        2 => MenuTouchAction::SetSpaceWidthMode(SpaceWidthMode::GenkoFullWidth),
                        3 => MenuTouchAction::SetVerticalArrowMode(VerticalImeArrowMode::StandardIme),
                        _ => MenuTouchAction::SetDraftFocusMode(false),
                    };
                }
                if rbtn.contains(x, y) {
                    return match i {
                        0 => MenuTouchAction::SetJapaneseMode(false),
                        1 => MenuTouchAction::SetKeyboardLayout(PhysicalKeyboardLayout::Jis),
                        2 => MenuTouchAction::SetSpaceWidthMode(SpaceWidthMode::MarkdownHalfWidth),
                        3 => MenuTouchAction::SetVerticalArrowMode(VerticalImeArrowMode::VisualDirection),
                        _ => MenuTouchAction::SetDraftFocusMode(true),
                    };
                }
            }
        }
        MenuTab::Draft => {
            let bw = (right - left - 20.0) / 3.0;
            let new_btn = RectF::new(left, top + 6.0, left + bw, top + 62.0);
            let save_btn = RectF::new(new_btn.right + 10.0, top + 6.0, new_btn.right + 10.0 + bw, top + 62.0);
            let dict_btn = RectF::new(save_btn.right + 10.0, top + 6.0, right, top + 62.0);
            if new_btn.contains(x, y) {
                return MenuTouchAction::CreateNewDraft;
            }
            if save_btn.contains(x, y) {
                return MenuTouchAction::SaveCurrentDraft;
            }
            if dict_btn.contains(x, y) {
                return MenuTouchAction::ReloadUserDict;
            }

            let per_page = 5usize;
            let total_pages = state.drafts.len().div_ceil(per_page).max(1);
            let page = state.draft_page.min(total_pages - 1);
            let start = page * per_page;
            for (slot, draft) in state.drafts.iter().skip(start).take(per_page).enumerate() {
                let ry = top + 110.0 + (slot as f32) * 72.0;
                let rect = RectF::new(left, ry, right, ry + 62.0);
                if rect.contains(x, y) {
                    return MenuTouchAction::SelectDraft(draft.id.clone());
                }
            }

            if total_pages > 1 {
                let py = layout.body_bottom - 52.0;
                let (prev_b, next_b) = pair_row_rects(left, right, py, 48.0);
                if prev_b.contains(x, y) {
                    return MenuTouchAction::SetDraftPage(page.saturating_sub(1));
                }
                if next_b.contains(x, y) {
                    return MenuTouchAction::SetDraftPage((page + 1).min(total_pages - 1));
                }
            }
        }
        MenuTab::Bluetooth => {
            let (pwr_btn, scan_btn) = pair_row_rects(left, right, top + 6.0, 58.0);
            if pwr_btn.contains(x, y) {
                return MenuTouchAction::BtTogglePower(!state.bt_powered);
            }
            if scan_btn.contains(x, y) {
                return MenuTouchAction::BtToggleScan;
            }

            let list_top = if state.bt_passkey_hint.is_some() {
                top + 208.0
            } else {
                top + 142.0
            };
            let per_page = 4usize;
            let total_pages = state.bt_devices.len().div_ceil(per_page).max(1);
            let page = state.bt_page.min(total_pages - 1);
            let start = page * per_page;
            for (slot, dev) in state.bt_devices.iter().skip(start).take(per_page).enumerate() {
                let ry = list_top + (slot as f32) * 74.0;
                let is_connecting = state
                    .bt_connecting_mac
                    .as_deref()
                    .map(|m| m.eq_ignore_ascii_case(&dev.mac))
                    .unwrap_or(false);
                let can_remove = (dev.paired || dev.connected) && !is_connecting;
                let (main_rect, remove_rect) = if can_remove {
                    let remove_w = 116.0;
                    let gap = 10.0;
                    (
                        RectF::new(left, ry, right - remove_w - gap, ry + 64.0),
                        Some(RectF::new(right - remove_w, ry, right, ry + 64.0)),
                    )
                } else {
                    (RectF::new(left, ry, right, ry + 64.0), None)
                };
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
                let py = layout.body_bottom - 52.0;
                let (prev_b, next_b) = pair_row_rects(left, right, py, 48.0);
                if prev_b.contains(x, y) {
                    return MenuTouchAction::BtSetPage(page.saturating_sub(1));
                }
                if next_b.contains(x, y) {
                    return MenuTouchAction::BtSetPage((page + 1).min(total_pages - 1));
                }
            }
        }
    }

    MenuTouchAction::None
}
