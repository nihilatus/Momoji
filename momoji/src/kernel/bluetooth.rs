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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingPrompt {
    pub id: u64,
    pub kind: PairingPromptKind,
    pub device_mac: String,
    pub device_name: String,
    pub code: Option<String>,
    pub entered: Option<u16>,
    pub summary: String,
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

pub const BT_STATUS_IDLE: &str = "Bluetooth 待機中";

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
