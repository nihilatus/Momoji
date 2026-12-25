use super::dbus_cli::{dbus_call, dbus_call_timeout, DbusError, ADAPTER_PATH};
use super::parser::extract_quoted_string;
use std::fs;
use std::process::Command;

pub(super) fn bt_debug_enabled() -> bool {
    crate::sys_util::env_flag_enabled(crate::sys_util::ENV_BT_DEBUG)
}

pub(super) fn log_introspection() {
    for path in ["/", "/org/bluez", ADAPTER_PATH] {
        match dbus_call(path, "org.freedesktop.DBus.Introspectable.Introspect", &[]) {
            Ok(xml) => {
                let items: Vec<&str> = xml
                    .lines()
                    .map(|l| l.trim())
                    .filter(|l| {
                        l.starts_with("<interface name=")
                            || l.starts_with("<node name=")
                            || (path == "/"
                                && (l.starts_with("<method name=")
                                    || l.starts_with("<signal name=")))
                    })
                    .collect();
                eprintln!("[bt-mtk] Introspect {} -> {}", path, items.join(" "));
            }
            Err(e) => eprintln!("[bt-mtk] Introspect {} failed: {}", path, e),
        }
    }
    if let Ok(entries) = fs::read_dir("/etc/dbus-1/system.d") {
        for entry in entries.flatten() {
            let fname = entry.file_name().to_string_lossy().into_owned();
            let lower = fname.to_ascii_lowercase();
            if lower.contains("blue") || lower.contains("kobo") || lower.contains("bt") {
                if let Ok(content) = fs::read_to_string(entry.path()) {
                    let lines: Vec<&str> = content
                        .lines()
                        .map(|l| l.trim())
                        .filter(|l| {
                            !l.is_empty()
                                && !l.starts_with("<!--")
                                && (l.contains("policy")
                                    || l.contains("allow")
                                    || l.contains("deny")
                                    || l.contains("Agent")
                                    || l.contains("bluez")
                                    || l.contains("kobo"))
                        })
                        .collect();
                    eprintln!("[bt-mtk] dbus-policy {} -> {}", fname, lines.join(" "));
                }
            }
        }
    }
    if let Ok(entries) = fs::read_dir("/etc/bluetooth") {
        for entry in entries.flatten() {
            let fname = entry.file_name().to_string_lossy().into_owned();
            if let Ok(content) = fs::read_to_string(entry.path()) {
                let lines: Vec<&str> = content
                    .lines()
                    .map(|l| l.trim())
                    .filter(|l| !l.is_empty() && !l.starts_with('#'))
                    .take(30)
                    .collect();
                eprintln!("[bt-mtk] /etc/bluetooth/{} -> {}", fname, lines.join(" | "));
            }
        }
    }
    if let Ok(out) = Command::new("ps").output() {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            let lo = line.to_ascii_lowercase();
            if lo.contains("blue") || lo.contains("bt") || lo.contains("wmt") {
                eprintln!("[bt-ps] {}", line.trim());
            }
        }
    }
    log_bt_kernel_tail();
}

pub(super) fn log_device_introspection_once(dev_path: &str) {
    for (label, path) in [("adapter", ADAPTER_PATH), ("device", dev_path)] {
        match dbus_call(path, "org.freedesktop.DBus.Introspectable.Introspect", &[]) {
            Ok(xml) => {
                let items: Vec<&str> = xml
                    .lines()
                    .map(|l| l.trim())
                    .filter(|l| {
                        l.starts_with("<interface name=")
                            || l.starts_with("<method name=")
                            || l.starts_with("<signal name=")
                    })
                    .collect();
                eprintln!(
                    "[bt-mtk] Introspect {} ({}) -> {}",
                    label,
                    path,
                    items.join(" ")
                );
            }
            Err(e) => eprintln!("[bt-mtk] Introspect {} failed: {}", label, e),
        }
    }
}

pub(super) fn log_device_props(tag: &str, dev_path: &str) -> Result<String, DbusError> {
    match dbus_call(
        dev_path,
        "org.freedesktop.DBus.Properties.GetAll",
        &["string:org.bluez.Device1"],
    ) {
        Ok(out) => {
            let mut pairs: Vec<String> = Vec::new();
            let mut cur_key: Option<String> = None;
            let mut in_uuids = false;
            let mut uuids: Vec<String> = Vec::new();
            for raw in out.lines() {
                let line = raw.trim();
                if in_uuids {
                    if line.starts_with(']') {
                        pairs.push(format!("UUIDs=[{}]", uuids.join(",")));
                        uuids.clear();
                        in_uuids = false;
                    } else if let Some(u) = extract_quoted_string(line) {
                        uuids.push(u);
                    }
                    continue;
                }
                if let Some(key) = cur_key.take() {
                    if key == "UUIDs" {
                        if line.contains("array [") && line.contains(']') {
                            pairs.push("UUIDs=[]".to_string());
                        } else if line.contains("array [") {
                            in_uuids = true;
                        }
                    } else if let Some(val) = line.strip_prefix("variant") {
                        pairs.push(format!("{}={}", key, val.trim()));
                    }
                    continue;
                }
                if line.starts_with("string \"") {
                    if let Some(k) = extract_quoted_string(line) {
                        cur_key = Some(k);
                    }
                }
            }
            eprintln!("[bt-mtk] {} {} -> {}", tag, dev_path, pairs.join(" | "));
            Ok(out)
        }
        Err(e) => {
            eprintln!("[bt-mtk] {} {} GetAll failed: {}", tag, dev_path, e);
            Err(e)
        }
    }
}

pub(super) fn log_bt_kernel_tail() {
    if let Ok(out) = Command::new("dmesg").output() {
        let text = String::from_utf8_lossy(&out.stdout);
        let hits: Vec<&str> = text
            .lines()
            .filter(|l| {
                let lo = l.to_ascii_lowercase();
                lo.contains("uhid") || lo.contains("hid") || lo.contains("input:")
            })
            .rev()
            .take(8)
            .collect();
        for line in hits.into_iter().rev() {
            eprintln!("[bt-dmesg] {}", line.trim());
        }
    }
}

pub(super) fn log_wmt_kernel_tail() {
    if let Ok(out) = Command::new("dmesg").output() {
        let text = String::from_utf8_lossy(&out.stdout);
        let hits: Vec<&str> = text
            .lines()
            .filter(|line| {
                let lower = line.to_ascii_lowercase();
                ["wmt", "stpbt", "stpwmt", "mtk_axi", "connsys", "btif"]
                    .iter()
                    .any(|needle| lower.contains(needle))
            })
            .rev()
            .take(8)
            .collect();
        for line in hits.into_iter().rev() {
            eprintln!("[bt-wmt-dmesg] {}", line.trim());
        }
    }
}

pub(super) fn log_input_devices(tag: &str, hid_probe: &dyn crate::kernel::HidProbe) {
    eprintln!(
        "[bt-mtk] {} inputs: [{}]",
        tag,
        hid_probe.describe_sysfs_input_devices()
    );
}

/// Logs key `Adapter1` state flags (`Powered`, `Discoverable`, `DiscoverableTimeout`,
/// `Pairable`, `Discovering`) on connection failures while omitting local addresses.
pub(super) fn log_adapter_connect_diagnostics() {
    match dbus_call_timeout(
        ADAPTER_PATH,
        "org.freedesktop.DBus.Properties.GetAll",
        &["string:org.bluez.Adapter1"],
        Some(1_000),
    ) {
        Ok(out) => {
            let mut pairs: Vec<String> = Vec::new();
            let mut cur_key: Option<String> = None;
            for raw in out.lines() {
                let line = raw.trim();
                if let Some(key) = cur_key.take() {
                    if matches!(
                        key.as_str(),
                        "Powered"
                            | "Discoverable"
                            | "DiscoverableTimeout"
                            | "Pairable"
                            | "Discovering"
                    ) {
                        if let Some(val) = line.strip_prefix("variant") {
                            pairs.push(format!("{}={}", key, val.trim()));
                        }
                    }
                    continue;
                }
                if line.starts_with("string \"") {
                    if let Some(k) = extract_quoted_string(line) {
                        cur_key = Some(k);
                    }
                }
            }
            eprintln!(
                "[bt-mtk] adapter-diag {} -> {}",
                ADAPTER_PATH,
                pairs.join(" | ")
            );
        }
        Err(e) => eprintln!(
            "[bt-mtk] adapter-diag {} GetAll failed: {}",
            ADAPTER_PATH, e
        ),
    }
}
