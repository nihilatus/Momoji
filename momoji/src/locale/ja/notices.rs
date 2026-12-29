use super::labels::{font_weight_label, screen_orientation_label, writer_font_family_label};
use crate::kernel::{ScreenOrientation, WriterFontFamily};

pub const READ_ONLY_NOTICE: &str = "読み取り専用のため編集できません";
pub const NO_BACKUP_NOTICE: &str = "バックアップ(.bak)がありません";
pub const NOTICE_DIFF_OFF: &str = "差分比較 OFF";
pub const NOTICE_DIFF_ON: &str = "差分比較 ON";
pub const NOTICE_DIFF_NONE: &str = "差分なし";

pub fn format_diff_hunk_notice(ordinal: usize, total: usize) -> String {
    format!("差分 {ordinal}/{total}")
}

pub const SPLIT_TAG_READ_ONLY: &str = " [読専]";
pub const SPLIT_TAG_DIFF: &str = " [差分]";
pub const SPLIT_TAG_SAME_DRAFT: &str = " [同稿]";

pub fn format_orientation_notice(orientation: ScreenOrientation) -> String {
    format!("画面の向き: {}", screen_orientation_label(orientation))
}

pub const NOTICE_FOCUS_MODE_ON: &str = "集中打稿モード ON";
pub const NOTICE_FOCUS_MODE_OFF: &str = "通常編集モード";
pub const NOTICE_AUTO_RUBY_ON: &str = "自動ルビ ON";
pub const NOTICE_AUTO_RUBY_OFF: &str = "自動ルビ OFF";
pub const NOTICE_COPIED_PARAGRAPH: &str = "段落をコピーしました";
pub const NOTICE_COPIED: &str = "コピーしました";
pub const NOTICE_CUT_PARAGRAPH: &str = "段落を切り取りました";
pub const NOTICE_CUT: &str = "切り取りました";

pub fn format_brightness_notice(pct: u8) -> String {
    if pct == 0 {
        "明るさ: 消灯 (0%)".to_string()
    } else {
        format!("明るさ: {}%", pct)
    }
}

pub fn format_warmth_notice(pct: u8, brightness_off: bool) -> String {
    if brightness_off {
        format!("色温度: {}% (消灯中)", pct)
    } else {
        format!("色温度: {}%", pct)
    }
}

pub fn format_font_size_notice(px: u16) -> String {
    format!("文字サイズ: {}px", px)
}

pub fn format_font_weight_notice(level: i8, family: WriterFontFamily) -> String {
    if family.is_variable_weight() {
        format!("文字の太さ: {}", font_weight_label(level))
    } else {
        format!(
            "文字の太さ: {}（{}は固定）",
            font_weight_label(level),
            writer_font_family_label(family)
        )
    }
}

pub fn format_font_family_notice(family: WriterFontFamily) -> String {
    format!("書体: {}", writer_font_family_label(family))
}

pub fn format_keyboard_connected(name: &str) -> String {
    format!("キーボード接続: {}", name)
}

pub const NOTICE_KEYBOARD_DISCONNECTED: &str = "キーボード切断";

pub fn format_user_dict_reloaded(count: usize) -> String {
    format!("ユーザー辞書再読込: {}語", count)
}

pub fn format_aux_failure_draft_saved(aux_label: &str) -> String {
    format!("{}（原稿は保存済）", aux_label)
}

pub fn format_draft_load_failed(id: &str) -> String {
    format!("原稿の読込失敗: {}", id)
}

pub const NOTICE_EXIT_SAVE_FAILED: &str = "保存失敗！再度終了すると未保存のまま終了します";

pub fn format_draft_create_failed_unsaved(err: &dyn std::fmt::Display) -> String {
    format!("原稿作成失敗(未保存): {}", err)
}

pub fn format_save_failed_unsaved(err: &dyn std::fmt::Display) -> String {
    format!("保存失敗(未保存): {}", err)
}

pub const ERR_SAVE_RETRY_BACKOFF: &str = "保存再試行のバックオフ中";

pub fn format_draft_saved(draft_id: &str) -> String {
    format!("保存しました: {}", draft_id)
}

pub fn format_draft_saved_with_aux(draft_id: &str, aux_label: &str) -> String {
    format!("保存しました: {}（{}）", draft_id, aux_label)
}

pub const NOTICE_SAVE_FAILED_RETRY: &str = "保存に失敗しました。次回の再試行まで変更を保持します";

pub const AUX_FAIL_CONFIG_AND_LEARNING: &str = "設定・学習の保存失敗";
pub const AUX_FAIL_CONFIG: &str = "設定の保存失敗";
pub const AUX_FAIL_LEARNING: &str = "学習辞書の保存失敗";

pub const NOTICE_WAL_QUARANTINED_CONFLICT: &str = "外部編集を検出したため差分ログを退避しました";
pub const NOTICE_WAL_QUARANTINED_CORRUPT: &str = "差分ログ破損のため退避しました";
pub const NOTICE_WAL_RECOVERED: &str = "前回終了時の自動保存を復元しました";

pub fn format_recovered(recovered_id: &str) -> String {
    format!("復旧しました: {}", recovered_id)
}

pub fn format_recovered_with_aux(recovered_id: &str, aux_label: &str) -> String {
    format!("復旧しました: {}（{}）", recovered_id, aux_label)
}

pub fn format_recovery_failed(err: &dyn std::fmt::Display) -> String {
    format!("復旧失敗: {}", err)
}

pub fn format_recovery_discarded(draft_id: &str) -> String {
    format!("復旧候補を破棄: {}", draft_id)
}

pub fn format_recovery_discard_failed(err: &dyn std::fmt::Display) -> String {
    format!("破棄失敗: {}", err)
}

pub const NOTICE_RECOVERY_DEFERRED: &str = "復旧を保留しました（次回起動時に再確認）";

pub const NOTICE_RUBY_DRAFT_FOCUS: &str = "集中打稿モード中はルビ編集できません";
pub const NOTICE_RUBY_READ_ONLY: &str = "読取専用のためルビ編集できません";
pub const NOTICE_RUBY_MULTI_PARA: &str = "ルビ編集は単一段落内で選択してください";
pub const NOTICE_RUBY_NO_TARGET: &str = "ルビを付ける対象が見つかりません";
pub const NOTICE_RUBY_TOO_LONG: &str = "ルビ対象は32文字以内にしてください";
pub const NOTICE_RUBY_FORBIDDEN_BASE: &str = "ルビ記号を含む範囲は対象にできません";
pub const NOTICE_RUBY_STALE_BINDING: &str = "本文が変更されたためルビ編集を中止しました";

pub const NOTICE_LEXICON_MULTI_PARA: &str = "辞書引きは単一段落内で選択してください";
pub const NOTICE_LEXICON_NO_TARGET: &str = "辞書を引く語が見つかりません";
pub const NOTICE_LEXICON_DRAFT_FOCUS_REPLACE: &str = "集中打稿モード中は置換できません";
pub const NOTICE_LEXICON_STALE_BINDING: &str = "本文が変更されたため置換を中止しました";

pub const NOTICE_BT_BOND_INVALID: &str = "ペア情報が無効です。解除して再ペアリングしてください";

pub const NOTICE_SPLIT_ON: &str = "分割画面 ON";
pub const NOTICE_SPLIT_OFF: &str = "分割画面 OFF";

pub fn format_new_draft(new_id: &str) -> String {
    format!("新規原稿: {}", new_id)
}

pub fn format_new_draft_with_aux(new_id: &str, aux_label: &str) -> String {
    format!("新規原稿: {}（{}）", new_id, aux_label)
}

pub fn format_new_draft_failed(err: &dyn std::fmt::Display) -> String {
    format!("新規原稿の作成失敗: {}", err)
}

pub const NOTICE_SLEEP_SAVE_FAILED: &str = "保存失敗のため休眠を中止しました";

pub const STATUS_LOW_BATTERY_SAVED: &str = "Low battery.\nDraft saved. Powering off...";
pub const STATUS_LOW_BATTERY_SAVE_FAILED: &str = "Low battery.\nDraft save failed. Powering off...";
pub fn format_returning_to_home(device_name: &str) -> String {
    format!("Returning to {device_name}...\n\nRebooting cleanly...")
}
