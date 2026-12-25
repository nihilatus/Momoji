use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct SysfsKeyboardNode {
    pub name: String,
    pub uniq: Option<String>,
    pub phys: Option<String>,
    pub sysfs_path: PathBuf,
}

/// Read-only probe interface for live `uhid` keyboard nodes in `/sys/class/input`.
/// Implemented solely by `crate::input::SysfsHidProbe` and injected into
/// `bluetooth` at composition time so `bluetooth` never depends on `input`.
pub trait HidProbe: Send + Sync {
    fn has_uhid_keyboard(&self) -> bool {
        !self.uhid_keyboard_nodes().is_empty()
    }

    fn uhid_keyboard_nodes(&self) -> Vec<SysfsKeyboardNode>;

    fn describe_sysfs_input_devices(&self) -> String;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct NoopHidProbe;

impl HidProbe for NoopHidProbe {
    fn has_uhid_keyboard(&self) -> bool {
        false
    }

    fn uhid_keyboard_nodes(&self) -> Vec<SysfsKeyboardNode> {
        Vec::new()
    }

    fn describe_sysfs_input_devices(&self) -> String {
        String::new()
    }
}
