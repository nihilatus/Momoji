use super::active;
use crate::kernel::{BtErrorKind, BtNoticeKind, BtStatusKind, PairingSummaryKind};

#[test]
fn ime_mode_badge_and_genko_sheets_match_japanese_defaults() {
    assert_eq!(active::ime_mode_badge(true), "あ");
    assert_eq!(active::ime_mode_badge(false), "A");
    assert_eq!(active::format_genko_sheets(200, 400), "0.5");
    assert_eq!(active::format_genko_sheets(400, 400), "1.0");
    assert_eq!(active::UNTITLED_HEADING, "（無題）");
}

#[test]
fn font_weight_label_formats_signed_levels() {
    assert_eq!(active::font_weight_label(-2), "極細 (-2)");
    assert_eq!(active::font_weight_label(0), "標準 (0)");
    assert_eq!(active::font_weight_label(2), "太め (+2)");
    assert_eq!(active::font_weight_label(4), "極濃 (+4)");
}

#[test]
fn bt_error_text_matches_expected_japanese_wording_and_truncation() {
    assert_eq!(
        active::bt_error_text(&BtErrorKind::Cancelled),
        "キャンセルされました"
    );
    assert_eq!(active::bt_error_text(&BtErrorKind::Timeout), "タイムアウト");
    assert_eq!(
        active::bt_error_text(&BtErrorKind::HidNotEstablished),
        "HID未確立（対象デバイスのキーボード入力を確認できません）"
    );
    assert_eq!(
        active::bt_error_text(&BtErrorKind::AlreadyConnected),
        "AlreadyConnected"
    );
    assert_eq!(
        active::bt_error_text(&BtErrorKind::AlreadyExists),
        "AlreadyExists"
    );
    let long_reason = "x".repeat(80);
    assert_eq!(
        active::bt_error_text(&BtErrorKind::PairingAuthFailed {
            reason: "Error org.bluez.Error.AuthenticationFailed: Authentication Failed\nmore"
                .to_string(),
        }),
        "ペアリング失敗: AuthenticationFailed: Authentication Failed"
    );
    assert_eq!(
        active::bt_error_text(&BtErrorKind::ConnectAuthFailed {
            reason: format!("Error org.bluez.Error.Failed: {long_reason}\nPin or Key Missing"),
        }),
        format!("接続できません: Failed: {}", "x".repeat(52))
    );
    assert_eq!(
        active::bt_error_text(&BtErrorKind::PairingFailed {
            cause: Box::new(BtErrorKind::Raw(format!(
                "Error org.bluez.Error.Failed: {long_reason}"
            ))),
        }),
        format!("ペアリング失敗: Failed: {}", "x".repeat(52))
    );
    assert_eq!(
        active::bt_error_text(&BtErrorKind::ConnectFailed {
            cause: Box::new(BtErrorKind::Timeout),
        }),
        "接続できません: タイムアウト"
    );
    assert_eq!(
        active::bt_error_text(&BtErrorKind::Raw(
            "Error org.freedesktop.DBus.Error.UnknownObject: /org/bluez/hci0/dev_AA_BB".to_string()
        )),
        "Error org.freedesktop.DBus.Error.UnknownObject: /org/bluez/hci0/dev_AA_BB"
    );
}

#[test]
fn bt_status_notice_and_pairing_summary_format_expected_copy() {
    assert_eq!(
        active::bt_status_text(&BtStatusKind::Idle),
        "Bluetooth 待機中"
    );
    assert_eq!(
        active::bt_status_text(&BtStatusKind::Custom("接続済: HHKB".to_string())),
        "接続済: HHKB"
    );
    assert_eq!(
        active::bt_notice_text(&BtNoticeKind::ConnectCancelled),
        "接続を中止しました"
    );
    assert_eq!(
        active::bt_notice_text(&BtNoticeKind::ConnectFailed(BtErrorKind::Timeout)),
        "接続失敗: タイムアウト"
    );
    assert_eq!(
        active::pairing_summary_text(&PairingSummaryKind::ConfirmConfirmed),
        "確認済：相手側でペアリング完了をお待ちください..."
    );
    assert_eq!(
        active::pairing_summary_text(&PairingSummaryKind::EnterCode {
            code: "123456".to_string(),
            entered: Some(3),
        }),
        "キーボードで 123456 を入力して Enter（3桁入力済）"
    );
    assert_eq!(
        active::pairing_summary_text(&PairingSummaryKind::Authorizing {
            mac: "AA:BB:CC:DD:EE:FF".to_string(),
        }),
        "ペアリング承認中 (AA:BB:CC:DD:EE:FF)..."
    );
}
