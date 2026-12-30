use crate::kernel::PairingPromptKind;
use std::cmp::Ordering;

pub const UNTITLED_HEADING: &str = "（無題）";

// Status bar
pub const STATUS_BAR_MENU_LABEL: &str = "設定";
pub const STATUS_BAR_KB_CONNECTED: &str = "KB接続";
pub const STATUS_BAR_KB_DISCONNECTED: &str = "KB未接続";
pub const STATUS_BAR_TAG_FOCUS: &str = " [集中]";
pub const STATUS_BAR_TAG_RUBY: &str = " [ルビ]";
pub const STATUS_BAR_TAG_BROWSE: &str = " [閲覧]";

pub fn format_status_bar_charging(pct: u8) -> String {
    format!("充電{}%", pct)
}

pub struct StatusBarLineArgs<'a> {
    pub ime_mode_badge: &'a str,
    pub direction_short: &'a str,
    pub file_name: &'a str,
    pub dirty_mark: &'a str,
    pub committed_char_count: usize,
    pub sheets: &'a str,
    pub cur_page: usize,
    pub total_pages: usize,
    pub focus_tag: &'a str,
    pub ruby_tag: &'a str,
    pub browse_tag: &'a str,
    pub battery_suffix: &'a str,
}

pub fn format_status_bar_line(args: &StatusBarLineArgs<'_>) -> String {
    format!(
        "[{}] {}  {}{}  {}字({}枚)  {}/{}{}{}{}{}",
        args.ime_mode_badge,
        args.direction_short,
        args.file_name,
        args.dirty_mark,
        args.committed_char_count,
        args.sheets,
        args.cur_page,
        args.total_pages,
        args.focus_tag,
        args.ruby_tag,
        args.browse_tag,
        args.battery_suffix
    )
}

// Outline view
pub const OUTLINE_TITLE: &str = "アウトライン";
pub const OUTLINE_EMPTY: &str = "見出しなし（行頭に # を入力）";
pub const OUTLINE_PREV_PAGE: &str = "◀ 前へ";
pub const OUTLINE_NEXT_PAGE: &str = "次へ ▶";

pub fn format_outline_char_count(chars: usize) -> String {
    format!("{}字", chars)
}

// Furigana overlay
pub const FURIGANA_TITLE: &str = "ルビ編集";
pub const FURIGANA_READING_PLACEHOLDER: &str = "(読みを入力)";
pub const FURIGANA_READING_LABEL: &str = "読み";
pub const FURIGANA_CONFIRM: &str = "確定";
pub const FURIGANA_REMOVE: &str = "ルビ削除";
pub const FURIGANA_CANCEL: &str = "キャンセル";
pub const FURIGANA_HINT_WITH_EXISTING: &str = "Enter 確定 / 空欄で削除 / Esc 取消";
pub const FURIGANA_HINT_NEW: &str = "Enter 確定 / Esc 取消";

// Lexicon overlay
pub const LEXICON_TAB_DICTIONARY: &str = "辞典";
pub const LEXICON_TAB_THESAURUS: &str = "類語";
pub const LEXICON_BADGE_SYNONYM: &str = "[類]";
pub const LEXICON_BADGE_HOMOPHONE: &str = "[同]";
pub const LEXICON_READ_ONLY_BADGE: &str = "読取専用";
pub const LEXICON_NOT_FOUND: &str = "辞書の項目が見つかりませんでした";
pub const LEXICON_NO_DEFINITIONS: &str = "見出し語の解説はありません";
pub const LEXICON_NO_THESAURUS: &str = "類語・同音語はありません";
pub const LEXICON_SECTION_READ_ONLY: &str = "類語・同音語（読取専用）";
pub const LEXICON_SECTION_REPLACE: &str = "置換候補（類語・同音語）";
pub const LEXICON_NO_CANDIDATES: &str = "置換候補はありません";
pub const LEXICON_USAGE_PREFIX: &str = "用例: ";
pub const LEXICON_GROUP_COMMON_PREFIX: &str = "共通: ";
pub const LEXICON_HINT_READ_ONLY: &str = "↑↓ 閲覧 / Esc 閉じる (読取専用)";
pub const LEXICON_HINT_REPLACE: &str = "↑↓ 選択 / Enter 置換 / Esc 閉じる";
pub const LEXICON_HINT_CLOSE: &str = "Esc 閉じる";
pub const LEXICON_HINT_DICT: &str = "↑↓/PgUp・Dn 閲覧 / Tab 類語 / Esc 閉じる";
pub const LEXICON_HINT_THESAURUS_REPLACE: &str =
    "↑↓ 選択 / ←→ 群切替 / Enter 置換 / Tab 辞典 / Esc 閉じる";
pub const LEXICON_HINT_THESAURUS_READ_ONLY: &str = "↑↓ 閲覧 / ←→ 群切替 / Tab 辞典 / Esc 閉じる";

pub fn format_lexicon_title_with_reading(word: &str, reading: &str) -> String {
    format!("{}（{}）", word, reading)
}

pub fn format_lexicon_tab_with_count(label: &str, count: usize) -> String {
    format!("{} ({})", label, count)
}

pub fn format_lexicon_group_header(index_1based: usize, total: usize, label: &str) -> String {
    format!("群 {}/{}: {}", index_1based, total, label)
}

pub fn format_lexicon_page_indicator(cur_page: usize, total_pages: usize) -> String {
    format!("{}/{}", cur_page, total_pages)
}

pub fn format_lexicon_entry_heading(reading: &str) -> String {
    format!("【{}】", reading)
}

pub fn format_lexicon_entry_line(reading: &str, body_text: &str) -> String {
    if !reading.is_empty() {
        format!("・【{}】{}", reading, body_text)
    } else {
        format!("・{}", body_text)
    }
}

// Zhuyin reverse-lookup overlay
pub const ZHUYIN_TITLE: &str = "注音反査（大千）";
pub const ZHUYIN_PLACEHOLDER: &str = "大千注音（含聲調；1聲=Space）";
pub const ZHUYIN_CLEAR_BTN: &str = "清除";
pub const ZHUYIN_LEXICON_BTN: &str = "辞典・類語";
pub const ZHUYIN_NO_INDEX: &str = "找不到選填注音索引 momoji_zhuyin.bin";
pub const ZHUYIN_EMPTY_GUIDE: &str = "敲擊大千注音鍵位反査日文詞（含送り仮名）";
pub const ZHUYIN_NO_MATCH: &str = "找不到符合的日文詞";
pub const ZHUYIN_BADGE_OKURIGANA: &str = "[送]";
pub const ZHUYIN_BADGE_LEXICON: &str = "[辞]";
pub const ZHUYIN_BADGE_RELAXED: &str = "[音]";
pub const ZHUYIN_HINT_INSERT: &str =
    "↑↓ 選択 / Enter 挿入 / Alt+1-9 直選 / Tab 辞典 / Backspace 修正 / Esc 閉じる";
pub const ZHUYIN_HINT_READ_ONLY: &str =
    "↑↓ 閲覧 / Tab 辞典 / Backspace 修正 / Esc 閉じる (読取専用)";

pub fn format_zhuyin_candidate_title(idx_1based: usize, surface: &str, reading: &str) -> String {
    if !reading.trim().is_empty() && reading.trim() != surface {
        format!("{}. {}（{}）", idx_1based, surface, reading.trim())
    } else {
        format!("{}. {}", idx_1based, surface)
    }
}

// Pairing dialog
pub fn pairing_dialog_title(kind: PairingPromptKind) -> &'static str {
    match kind {
        PairingPromptKind::ConfirmPasskey => "Bluetooth ペアリング確認",
        PairingPromptKind::EnterOnKeyboard => "Bluetooth キーボード PIN入力",
        PairingPromptKind::Authorizing => "Bluetooth ペアリング承認",
    }
}

pub fn format_pairing_device_line(name: &str, mac: &str) -> String {
    if !name.trim().is_empty() && !name.eq_ignore_ascii_case(mac) {
        format!("対象デバイス: {} ({})", name, mac)
    } else {
        format!("対象デバイス: {}", mac)
    }
}

pub const PAIRING_AUTHORIZING_CODE_PLACEHOLDER: &str = "承認処理中...";
pub const PAIRING_CONFIRM_BTN: &str = "ペア設定（確認）";
pub const PAIRING_CANCEL_BTN: &str = "キャンセル";

pub fn pairing_dialog_instructions(
    kind: PairingPromptKind,
    confirmed_by_user: bool,
    entered: Option<u16>,
    device_name: &str,
) -> (String, &'static str) {
    match kind {
        PairingPromptKind::ConfirmPasskey if confirmed_by_user => (
            format!("{device_name} 側で確認しました。"),
            "相手側でも「ペア設定」をタップして完了をお待ちください。",
        ),
        PairingPromptKind::ConfirmPasskey => (
            "相手側の画面に表示された番号と一致していますか？".to_string(),
            "一致していれば「ペア設定（確認）」をタップしてください。",
        ),
        PairingPromptKind::EnterOnKeyboard => {
            let l1 = match entered {
                Some(n) => format!("キーボードで上の番号を入力して Enter（{}桁入力済）", n),
                None => "キーボードで上の番号を入力して Enter を押してください。".to_string(),
            };
            (l1, "入力後、接続完了まで数秒かかる場合があります。")
        }
        PairingPromptKind::Authorizing => (
            "Bluetooth 機器からのペアリング承認を処理しています。".to_string(),
            "完了するまでこのままお待ちください。",
        ),
    }
}

// Recovery dialog
pub const RECOVERY_TITLE: &str = "未保存・バックアップの復旧確認";
pub const RECOVERY_DESC_BACKUP_WITH_MAIN: &str =
    "正式ファイルが空ですが、バックアップ(.bak)に内容が残っています。";
pub const RECOVERY_DESC_BACKUP_NO_MAIN: &str =
    "正式ファイルが見つかりませんが、バックアップ(.bak)が残っています。";
pub const RECOVERY_DESC_TEMP_WITH_MAIN: &str =
    "保存途中の暫定ファイル(.tmp)が残っています。どちらを使うか選んでください。";
pub const RECOVERY_DESC_TEMP_NO_MAIN: &str =
    "正式ファイルはありませんが、保存途中の暫定ファイル(.tmp)が残っています。";
pub const RECOVERY_SRC_BACKUP: &str = ".bak バックアップ";
pub const RECOVERY_SRC_TEMP: &str = ".tmp 暫定ファイル";
pub const RECOVERY_MAIN_NONE: &str = "正式ファイル: なし（復旧すると復元されます）";
pub const RECOVERY_TIME_EQUAL: &str = "更新時刻比較: 同じ時刻";
pub const RECOVERY_NO_MAIN_HINT: &str = "復旧しない場合、候補を破棄または次回まで保留できます。";
pub const RECOVERY_KEY_HINT: &str = "キーボード操作: [Y] 復旧 / [N] 破棄 / [Esc] 保留";
pub const RECOVERY_DISCARD_WITH_MAIN: &str = "破棄して正式版を使用 (N)";
pub const RECOVERY_DISCARD_NO_MAIN: &str = "候補を破棄する (N)";
pub const RECOVERY_ACCEPT_BTN: &str = "復旧して開く (Y)";
pub const RECOVERY_DEFER_BTN: &str = "今は保留する（次回起動時に再確認 / Esc）";

pub fn format_duration(secs: u64) -> String {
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

pub fn format_recovery_remaining(count: usize) -> String {
    format!("残り {}件", count)
}

pub fn format_recovery_file_line(draft_id: &str, title_preview: &str) -> String {
    format!("原稿: {}  「{}」", draft_id, title_preview)
}

pub fn format_recovery_candidate_line(src_tag: &str, char_count: usize, sheets: &str) -> String {
    format!("復旧候補 [{}]: {}字 ({}枚)", src_tag, char_count, sheets)
}

pub fn format_recovery_main_line(char_count: usize, sheets: &str) -> String {
    format!("正式ファイル: {}字 ({}枚)", char_count, sheets)
}

pub fn format_recovery_time_compare(cmp: Ordering, delta_secs: u64) -> String {
    match cmp {
        Ordering::Greater => format!(
            "更新時刻比較: 復旧候補の方が {} 新しい",
            format_duration(delta_secs)
        ),
        Ordering::Less => format!(
            "更新時刻比較: 正式ファイルの方が {} 新しい",
            format_duration(delta_secs)
        ),
        Ordering::Equal => RECOVERY_TIME_EQUAL.to_string(),
    }
}
