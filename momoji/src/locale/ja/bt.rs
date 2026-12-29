use crate::kernel::{BtErrorKind, BtNoticeKind, BtStatusKind, PairingSummaryKind};

pub const BT_STATUS_HID_ACTIVE: &str = "HIDキーボード稼働中（既存接続を利用中）";

fn short_err(e: &str) -> String {
    let first = e.lines().next().unwrap_or(e).trim();
    let first = first.strip_prefix("Error ").unwrap_or(first);
    let first = first.strip_prefix("org.bluez.Error.").unwrap_or(first);
    first.chars().take(60).collect()
}

pub fn bt_status_text(status: &BtStatusKind) -> String {
    match status {
        BtStatusKind::Idle => "Bluetooth 待機中".to_string(),
        BtStatusKind::Off => "Bluetooth OFF".to_string(),
        BtStatusKind::InitializingRadio => "MTK 無線チップを初期化中...".to_string(),
        BtStatusKind::PoweringOnFor { display } => {
            format!("Bluetooth を起動中（{}）...", display)
        }
        BtStatusKind::AutoReconnecting { display } => format!("自動再接続中 ({})...", display),
        BtStatusKind::OnWifiPowerSaveOff => "Bluetooth ON（Wi-Fi 省電力オフ）".to_string(),
        BtStatusKind::OnAgentMissing { reason } => format!(
            "Bluetooth ON（ペアリング用エージェント未登録: {}）",
            reason.as_deref().unwrap_or("不明")
        ),
        BtStatusKind::Scanning => "周辺キーボードを検索中（検出可能）...".to_string(),
        BtStatusKind::ScanStopped => "スキャン停止".to_string(),
        BtStatusKind::PairingAndConnecting { mac } => {
            format!("ペアリング/接続中 ({})...", mac)
        }
        BtStatusKind::DirectBleConnecting { mac } => format!("BLE直接接続中 ({})...", mac),
        BtStatusKind::DirectConnecting { mac } => format!("直接接続中 ({})...", mac),
        BtStatusKind::Pairing { mac } => format!("ペアリング中 ({})...", mac),
        BtStatusKind::Connecting { mac } => format!("接続中 ({})...", mac),
        BtStatusKind::DeviceNotFound { mac } => {
            format!("未検出 ({})：スキャンしてください", mac)
        }
        BtStatusKind::ConnectCancelled => "接続を中止しました".to_string(),
        BtStatusKind::ConnectedReady { display } => format!("接続済（入力可能）: {}", display),
        BtStatusKind::ConnectedHidUnverified { display } => {
            format!(
                "BT接続済・対象HID未確認: {}（接続先を確認してください）",
                display
            )
        }
        BtStatusKind::PairingFailed { mac } => format!("ペアリング失敗 ({})", mac),
        BtStatusKind::ConnectFailed { mac } => format!("接続できません ({})", mac),
        BtStatusKind::BondInvalid { mac } => {
            format!("ペア情報無効 ({})：解除して再ペアしてください", mac)
        }
        BtStatusKind::Disconnected { mac } => format!("切断済 ({})", mac),
        BtStatusKind::Removed { mac } => format!("ペア解除済 ({})", mac),
        BtStatusKind::Custom(text) => text.clone(),
    }
}

pub fn bt_error_text(err: &BtErrorKind, device_name: &str) -> String {
    match err {
        BtErrorKind::Cancelled => "キャンセルされました".to_string(),
        BtErrorKind::Timeout => "タイムアウト".to_string(),
        BtErrorKind::Unsupported => "未対応".to_string(),
        BtErrorKind::Disabled => "Bluetooth disabled".to_string(),
        BtErrorKind::BluedroidUninitialized => {
            format!("Bluedroid 未初期化（先に {device_name} 本体の設定で Bluetooth を一度オンにしてください）")
        }
        BtErrorKind::WmtDuplicateProcesses => {
            "WMT 無線ドライバ異常（再起動してください）".to_string()
        }
        BtErrorKind::WmtWifiStartFailed => {
            "WMT ドライバ (/dev/wmtWifi) を起動できません".to_string()
        }
        BtErrorKind::WmtStpbtStartFailed => {
            "WMT ドライバ (/dev/stpbt) を起動できません".to_string()
        }
        BtErrorKind::DaemonsUnresponsive => {
            "Bluetooth デーモンが応答しません（再起動してください）".to_string()
        }
        BtErrorKind::PoweredFalse => "Bluetooth を起動できません（Powered=false）".to_string(),
        BtErrorKind::HidNotEstablished => {
            "HID未確立（対象デバイスのキーボード入力を確認できません）".to_string()
        }
        BtErrorKind::DeviceNotFound => "デバイス未検出（先に「周辺をスキャン」を実行）".to_string(),
        BtErrorKind::PairedDeviceNotFound => "ペア済みデバイス未検出".to_string(),
        BtErrorKind::AlreadyConnected => "AlreadyConnected".to_string(),
        BtErrorKind::AlreadyExists => "AlreadyExists".to_string(),
        BtErrorKind::PairingAuthFailed { reason } => {
            format!("ペアリング失敗: {}", short_err(reason))
        }
        BtErrorKind::PairingFailed { cause } => {
            format!(
                "ペアリング失敗: {}",
                short_err(&bt_error_text(cause, device_name))
            )
        }
        BtErrorKind::PairingFailedPairedFalse => "ペアリング失敗: Paired=false".to_string(),
        BtErrorKind::ConnectAuthFailed { reason } => {
            format!("接続できません: {}", short_err(reason))
        }
        BtErrorKind::ConnectFailed { cause } => {
            format!(
                "接続できません: {}",
                short_err(&bt_error_text(cause, device_name))
            )
        }
        BtErrorKind::ConnectFailedConnectedFalse => "接続できません: Connected=false".to_string(),
        BtErrorKind::DbusSpawnFailed { detail } => format!("dbus-send 実行失敗: {}", detail),
        BtErrorKind::DbusWaitFailed { detail } => format!("dbus-send 待機失敗: {}", detail),
        BtErrorKind::Raw(raw) => raw.clone(),
    }
}

pub fn bt_notice_text(notice: &BtNoticeKind, device_name: &str) -> String {
    match notice {
        BtNoticeKind::PoweringOn => "Bluetooth を起動中...".to_string(),
        BtNoticeKind::PoweringOff => "Bluetooth を停止中...".to_string(),
        BtNoticeKind::BtError(err) => format!("BT エラー: {}", bt_error_text(err, device_name)),
        BtNoticeKind::ScanFailed(err) => {
            format!("スキャン失敗: {}", bt_error_text(err, device_name))
        }
        BtNoticeKind::Connecting { mac } => format!("接続中 ({})...", mac),
        BtNoticeKind::Connected { name } => format!("接続完了: {}", name),
        BtNoticeKind::ConnectFailed(err) => {
            format!("接続失敗: {}", bt_error_text(err, device_name))
        }
        BtNoticeKind::ConnectCancelled => "接続を中止しました".to_string(),
        BtNoticeKind::Removing { mac } => format!("ペア解除中 ({})...", mac),
        BtNoticeKind::Removed => "ペア解除しました".to_string(),
        BtNoticeKind::RemoveFailed(err) => format!("解除失敗: {}", bt_error_text(err, device_name)),
    }
}

pub fn pairing_summary_text(summary: &PairingSummaryKind) -> String {
    match summary {
        PairingSummaryKind::ConfirmConfirmed => {
            "確認済：相手側でペアリング完了をお待ちください...".to_string()
        }
        PairingSummaryKind::ConfirmCode { code } => {
            format!(
                "確認コード {}：相手側と一致したら「ペア設定（確認）」をタップ",
                code
            )
        }
        PairingSummaryKind::EnterCode { code, entered } => match entered {
            Some(n) => format!("キーボードで {} を入力して Enter（{}桁入力済）", code, n),
            None => format!("キーボードで {} を入力して Enter", code),
        },
        PairingSummaryKind::Authorizing { mac } => format!("ペアリング承認中 ({})...", mac),
        PairingSummaryKind::Custom(text) => text.clone(),
    }
}
