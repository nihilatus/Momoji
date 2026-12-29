pub const MENU_TAB_BASIC: &str = "基本";
pub const MENU_TAB_TEXT: &str = "文字";
pub const MENU_TAB_INPUT: &str = "入力";
pub const MENU_TAB_DRAFT: &str = "原稿";
pub const MENU_TAB_BLUETOOTH: &str = "接続";

pub const MENU_TITLE: &str = "設定メニュー";
pub const MENU_REFRESH_BTN: &str = "画面リフレッシュ";
pub const MENU_EXIT_ARMED: &str = "もう一度タップで終了";
pub fn format_menu_exit_default(device_name: &str) -> String {
    format!("{device_name}に戻る")
}

pub fn format_menu_battery(pct: u8, is_charging: bool) -> String {
    if is_charging {
        format!("充電中 {}%", pct)
    } else {
        format!("電池 {}%", pct)
    }
}

pub const MENU_SLIDER_MINUS: &str = "−";
pub const MENU_SLIDER_PLUS: &str = "＋";
pub const MENU_LABEL_STANDARD: &str = "標準";
pub const MENU_LABEL_LIGHT_OFF: &str = "消灯";

pub fn format_menu_brightness(pct: u8, detected: bool) -> String {
    if detected {
        format!("明るさ\u{3000}{}%", pct)
    } else {
        format!("明るさ\u{3000}{}% (未検出)", pct)
    }
}

pub fn format_menu_warmth(pct: u8, detected: bool) -> String {
    if detected {
        format!("色温度\u{3000}{}%", pct)
    } else {
        format!("色温度\u{3000}{}% (未検出)", pct)
    }
}

pub const MENU_DIRECTION_TITLE: &str = "書字方向";
pub const MENU_DIRECTION_VERTICAL: &str = "縦書き";
pub const MENU_DIRECTION_HORIZONTAL: &str = "横書き";
pub const MENU_ORIENTATION_TITLE: &str = "画面の向き";

pub const MENU_PREVIEW_TITLE: &str = "プレビュー";
pub const MENU_PREVIEW_SAMPLE: &str = "面白き 事も無き世を 面白く";
pub const MENU_FONT_FAMILY_TITLE: &str = "書体";

pub fn format_menu_font_size(px: u16) -> String {
    format!("文字サイズ\u{3000}{}px", px)
}

pub fn format_menu_font_weight(weight_label: &str) -> String {
    format!("文字の太さ\u{3000}{}", weight_label)
}

pub const MENU_IME_MODE_TITLE: &str = "内蔵IME 入力モード";
pub const MENU_IME_MODE_NATIVE: &str = "あ 日本語";
pub const MENU_IME_MODE_DIRECT: &str = "A 直接英数";
pub const MENU_KB_LAYOUT_TITLE: &str = "物理キーボード配列";
pub const MENU_SPACE_WIDTH_TITLE: &str = "未変換時の空白キー";
pub const MENU_VERTICAL_ARROW_TITLE: &str = "縦書き変換中の矢印キー";
pub const MENU_DRAFT_MODE_TITLE: &str = "執筆モード (Ctrl+D)";
pub const MENU_DRAFT_MODE_NORMAL: &str = "通常編集";
pub const MENU_DRAFT_MODE_FOCUS: &str = "集中打稿";
pub const MENU_AUTO_RUBY_TITLE: &str = "自動ルビ (Ctrl+Shift+J)";
pub const MENU_TOGGLE_OFF: &str = "OFF";
pub const MENU_TOGGLE_ON: &str = "ON";

pub const MENU_DRAFT_NEW: &str = "＋ 新規原稿";
pub const MENU_DRAFT_SAVE: &str = "今すぐ保存";
pub const MENU_DRAFT_OUTLINE: &str = "アウトライン";
pub const MENU_DRAFT_SPLIT_END: &str = "分割終了";
pub const MENU_DRAFT_SPLIT_START: &str = "分割表示";
pub const MENU_DRAFT_OPEN_SECONDARY: &str = "副画面で開く";
pub const MENU_DRAFT_DIFF: &str = "差分比較";
pub const MENU_DRAFT_PREV_PAGE: &str = "◀ 前のページ";
pub const MENU_DRAFT_NEXT_PAGE: &str = "次のページ ▶";

pub fn format_menu_reload_dict(count: usize) -> String {
    format!("辞書再読込({})", count)
}

pub fn format_menu_draft_header(page: usize, total_pages: usize) -> String {
    format!(
        "本機内の原稿一覧（.adds/momoji/drafts）  {}/{}",
        page, total_pages
    )
}

pub fn format_menu_draft_row(title: &str, char_count: usize, sheets: &str) -> String {
    format!("{}  ({}字 / {}枚)", title, char_count, sheets)
}

pub const MENU_BT_POWER_ON: &str = "Bluetooth: ON";
pub const MENU_BT_POWER_OFF: &str = "Bluetooth: OFF";
pub const MENU_BT_SCAN_STOP: &str = "スキャン停止";
pub const MENU_BT_SCAN_START: &str = "周辺をスキャン";
pub const MENU_BT_EMPTY_LIST: &str =
    "見つかりません。スマホ/キーボードを検出可能にしてから「周辺をスキャン」";
pub const MENU_BT_REMOVE: &str = "解除";
pub const MENU_BT_TAG_CONNECTING: &str = "接続中... / タップで中止";
pub const MENU_BT_TAG_CONNECTED_READY: &str = "接続中(入力可) / タップで切断";
pub const MENU_BT_TAG_CONNECTED_NO_HID: &str = "BT接続済(HID未確立) / タップで切断";
pub const MENU_BT_TAG_HID_PAIRED: &str = "HID・ペア済 / タップで接続";
pub const MENU_BT_TAG_PAIRED: &str = "ペア済 / タップで接続";
pub const MENU_BT_TAG_HID_UNPAIRED: &str = "HID・未ペア / タップで接続";
pub const MENU_BT_TAG_UNPAIRED: &str = "未ペア / タップで接続";

pub fn format_menu_bt_active_keyboard(name: Option<&str>) -> String {
    match name {
        Some(name) => format!("入力中キーボード: {}（入力可能）", name),
        None => "入力中キーボード: 未接続（ペアリング後に自動接続）".to_string(),
    }
}

pub fn format_menu_bt_status_with_count(status: &str, count: usize) -> String {
    format!("{} ／ 一覧 {}件", status, count)
}

pub fn format_menu_bt_prev_page(page: usize, total_pages: usize) -> String {
    format!("◀ 前のページ ({}/{})", page, total_pages)
}

pub fn format_menu_bt_next_page(page: usize, total_pages: usize) -> String {
    format!("次のページ ({}/{}) ▶", page, total_pages)
}
