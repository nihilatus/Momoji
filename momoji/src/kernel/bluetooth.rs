use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairingPromptKind {
    /// SSP numeric comparison (`RequestConfirmation`): user verifies the 6-digit number on both
    /// devices and confirms or cancels on Kobo.
    ConfirmPasskey,
    /// Legacy PIN or SSP passkey entry (`DisplayPinCode` / `DisplayPasskey`): user types the
    /// displayed code on the physical Bluetooth keyboard and presses Enter.
    EnterOnKeyboard,
    /// Incoming service/device authorization (`RequestAuthorization`).
    Authorizing,
}

/// Typed summary describing a [`PairingPrompt`] without embedding localized copy in lower layers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairingSummaryKind {
    ConfirmConfirmed,
    ConfirmCode { code: String },
    EnterCode { code: String, entered: Option<u16> },
    Authorizing { mac: String },
    Custom(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingPrompt {
    pub id: u64,
    pub kind: PairingPromptKind,
    pub device_mac: String,
    pub device_name: String,
    pub code: Option<String>,
    pub entered: Option<u16>,
    pub summary: PairingSummaryKind,
    pub confirmed_by_user: bool,
}

impl PairingPrompt {
    /// Formats a 6-digit numeric code as `"123 456"` for readability on E-Ink.
    pub fn formatted_code(&self) -> Option<String> {
        let raw = self.code.as_deref()?.trim();
        if raw.is_empty() {
            return None;
        }
        if raw.len() == 6 && raw.chars().all(|c| c.is_ascii_digit()) {
            Some(format!("{} {}", &raw[..3], &raw[3..]))
        } else {
            Some(raw.to_string())
        }
    }
}

/// Typed Bluetooth adapter/connection status shared across `bluetooth`, `app`, `ui`, and `locale`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum BtStatusKind {
    #[default]
    Idle,
    Off,
    InitializingRadio,
    PoweringOnFor {
        display: String,
    },
    AutoReconnecting {
        display: String,
    },
    OnWifiPowerSaveOff,
    OnAgentMissing {
        reason: Option<String>,
    },
    Scanning,
    ScanStopped,
    PairingAndConnecting {
        mac: String,
    },
    DirectBleConnecting {
        mac: String,
    },
    DirectConnecting {
        mac: String,
    },
    Pairing {
        mac: String,
    },
    Connecting {
        mac: String,
    },
    DeviceNotFound {
        mac: String,
    },
    ConnectCancelled,
    ConnectedReady {
        display: String,
    },
    ConnectedHidUnverified {
        display: String,
    },
    PairingFailed {
        mac: String,
    },
    ConnectFailed {
        mac: String,
    },
    BondInvalid {
        mac: String,
    },
    Disconnected {
        mac: String,
    },
    Removed {
        mac: String,
    },
    /// Pass-through status text used by replay fixtures and unit tests.
    Custom(String),
}

/// Typed outward-facing Bluetooth error shared across `bluetooth`, `app`, and `locale`.
/// `Display` emits concise English/raw diagnostic text for logs; UI copy is formatted in `locale`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BtErrorKind {
    Cancelled,
    Timeout,
    Unsupported,
    Disabled,
    BluedroidUninitialized,
    WmtDuplicateProcesses,
    WmtWifiStartFailed,
    WmtStpbtStartFailed,
    DaemonsUnresponsive,
    PoweredFalse,
    HidNotEstablished,
    DeviceNotFound,
    PairedDeviceNotFound,
    AlreadyConnected,
    AlreadyExists,
    PairingAuthFailed { reason: String },
    PairingFailed { cause: Box<BtErrorKind> },
    PairingFailedPairedFalse,
    ConnectAuthFailed { reason: String },
    ConnectFailed { cause: Box<BtErrorKind> },
    ConnectFailedConnectedFalse,
    DbusSpawnFailed { detail: String },
    DbusWaitFailed { detail: String },
    Raw(String),
}

impl fmt::Display for BtErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("cancelled"),
            Self::Timeout => f.write_str("timeout"),
            Self::Unsupported => f.write_str("unsupported"),
            Self::Disabled => f.write_str("Bluetooth disabled"),
            Self::BluedroidUninitialized => f.write_str("Bluedroid state directory missing"),
            Self::WmtDuplicateProcesses => f.write_str("duplicate wmt_launcher processes"),
            Self::WmtWifiStartFailed => f.write_str("failed to start /dev/wmtWifi"),
            Self::WmtStpbtStartFailed => f.write_str("failed to start /dev/stpbt"),
            Self::DaemonsUnresponsive => f.write_str("MTK Bluetooth daemons unresponsive"),
            Self::PoweredFalse => f.write_str("adapter remained Powered=false"),
            Self::HidNotEstablished => f.write_str("HID keyboard node not established"),
            Self::DeviceNotFound => f.write_str("device not found"),
            Self::PairedDeviceNotFound => f.write_str("paired device not found"),
            Self::AlreadyConnected => f.write_str("AlreadyConnected"),
            Self::AlreadyExists => f.write_str("AlreadyExists"),
            Self::PairingAuthFailed { reason } => write!(f, "pairing auth failed: {reason}"),
            Self::PairingFailed { cause } => write!(f, "pairing failed: {cause}"),
            Self::PairingFailedPairedFalse => f.write_str("pairing failed: Paired=false"),
            Self::ConnectAuthFailed { reason } => write!(f, "connect auth failed: {reason}"),
            Self::ConnectFailed { cause } => write!(f, "connect failed: {cause}"),
            Self::ConnectFailedConnectedFalse => f.write_str("connect failed: Connected=false"),
            Self::DbusSpawnFailed { detail } => write!(f, "dbus-send spawn failed: {detail}"),
            Self::DbusWaitFailed { detail } => write!(f, "dbus-send wait failed: {detail}"),
            Self::Raw(raw) => f.write_str(raw),
        }
    }
}

/// Typed Bluetooth status-bar notification emitted by `BluetoothService` and localized in `app`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BtNoticeKind {
    PoweringOn,
    PoweringOff,
    BtError(BtErrorKind),
    ScanFailed(BtErrorKind),
    Connecting { mac: String },
    Connected { name: String },
    ConnectFailed(BtErrorKind),
    ConnectCancelled,
    Removing { mac: String },
    Removed,
    RemoveFailed(BtErrorKind),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtDeviceRow {
    pub mac: String,
    pub name: String,
    pub paired: bool,
    pub connected: bool,
    pub is_hid_candidate: bool,
    pub is_keyboard_hint: bool,
}

impl BtDeviceRow {
    /// Returns `true` when `name` is just the device's MAC address (with `:` or `-` separators).
    pub fn has_mac_like_name(&self) -> bool {
        let norm_name = self.name.trim().replace('-', ":");
        let norm_mac = self.mac.trim().replace('-', ":");
        norm_name.eq_ignore_ascii_case(&norm_mac)
    }
}
