use super::bt_config::load_bt_config_names;
use super::dbus_cli::{
    dbus_call, is_mtk_bus_running_bounded, DbusError, ADAPTER_PATH, MTK_DBUS_DEST,
};
use super::diag::{bt_debug_enabled, log_introspection, log_wmt_kernel_tail};
use super::parser::{parse_managed_objects, sort_managed_devices};
use super::radio::{
    ensure_wmt_loaded, is_wmt_ready, stop_mtk_processes, wmt_launcher_state, WmtLauncherState,
    MTK_PROCESSES, MTK_STATE_DIR,
};
use super::{
    remaining_budget_ms, MtkBluedroidBackend, ADAPTER_POWER_SET_TIMEOUT_MS,
    BLUEDROID_ON_TIMEOUT_MS, MTK_POWER_SETTLE, POWER_OFF_CALL_TIMEOUT_MS,
};
use crate::bluetooth::agent::PairingAgent;
use crate::bluetooth::{BtDeviceRow, BtStatusSnapshot, WakeHealthReport};
use std::collections::HashMap;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
enum PowerOnError {
    Cancelled,
    Dbus(DbusError),
    DaemonsUnresponsive,
    PoweredFalse,
}

impl PowerOnError {
    fn to_user_message(&self) -> String {
        match self {
            PowerOnError::Cancelled => DbusError::Cancelled.to_user_message(),
            PowerOnError::Dbus(e) => e.to_user_message(),
            PowerOnError::DaemonsUnresponsive => {
                "Bluetooth デーモンが応答しません（再起動してください）".to_string()
            }
            PowerOnError::PoweredFalse => "Bluetooth を起動できません（Powered=false）".to_string(),
        }
    }
}

trait PowerOnRecoveryOps {
    fn is_cancelled(&mut self) -> bool;
    fn ask_mtk_power_on(&mut self) -> Result<(), DbusError>;
    fn powered_within(&mut self, limit: Duration) -> bool;
    fn stop_mtk_processes(&mut self) -> bool;
    fn log_wmt_diagnostics(&mut self);
}

fn log_wmt_diagnostics(context: &str) {
    let state = wmt_launcher_state(Path::new("/proc"));
    eprintln!("[bt-mtk] {} wmt_launcher state: {:?}", context, state);
    if let WmtLauncherState::Duplicate(pids) = &state {
        eprintln!(
            "[bt-mtk] WARNING: duplicate wmt_launcher processes during {}: {:?}",
            context, pids
        );
    }
    log_wmt_kernel_tail();
}

fn run_power_on_with_recovery<O: PowerOnRecoveryOps>(ops: &mut O) -> Result<(), PowerOnError> {
    match ops.ask_mtk_power_on() {
        Ok(()) => {
            if ops.is_cancelled() {
                return Err(PowerOnError::Cancelled);
            }
            if ops.powered_within(MTK_POWER_SETTLE) {
                return Ok(());
            }
            if ops.is_cancelled() {
                return Err(PowerOnError::Cancelled);
            }
            eprintln!(
                "[bt-mtk] Adapter did not become Powered=true within {}s (stale/unresponsive btservice?); restarting mtkbtd/btservice",
                MTK_POWER_SETTLE.as_secs()
            );
        }
        Err(DbusError::Cancelled) => return Err(PowerOnError::Cancelled),
        Err(e) => {
            if ops.is_cancelled() {
                return Err(PowerOnError::Cancelled);
            }
            eprintln!(
                "[bt-mtk] Bluetooth power-on attempt failed: {}; restarting mtkbtd/btservice",
                e
            );
        }
    }

    if ops.is_cancelled() {
        return Err(PowerOnError::Cancelled);
    }
    ops.log_wmt_diagnostics();
    let stopped = ops.stop_mtk_processes();
    if ops.is_cancelled() {
        return Err(PowerOnError::Cancelled);
    }
    if !stopped {
        ops.log_wmt_diagnostics();
        return Err(PowerOnError::DaemonsUnresponsive);
    }

    if let Err(e) = ops.ask_mtk_power_on() {
        if matches!(e, DbusError::Cancelled) || ops.is_cancelled() {
            return Err(PowerOnError::Cancelled);
        }
        eprintln!("[bt-mtk] Bluetooth power-on retry failed: {}", e);
        ops.log_wmt_diagnostics();
        return Err(PowerOnError::Dbus(e));
    }
    if ops.is_cancelled() {
        return Err(PowerOnError::Cancelled);
    }
    if !ops.powered_within(MTK_POWER_SETTLE) {
        if ops.is_cancelled() {
            return Err(PowerOnError::Cancelled);
        }
        ops.log_wmt_diagnostics();
        return Err(PowerOnError::PoweredFalse);
    }
    Ok(())
}

struct MtkPowerOnRecovery<'a> {
    backend: &'a mut MtkBluedroidBackend,
}

impl PowerOnRecoveryOps for MtkPowerOnRecovery<'_> {
    fn is_cancelled(&mut self) -> bool {
        self.backend.is_cancelled()
    }

    fn ask_mtk_power_on(&mut self) -> Result<(), DbusError> {
        self.backend.ask_mtk_power_on()
    }

    fn powered_within(&mut self, limit: Duration) -> bool {
        self.backend.powered_within(limit)
    }

    fn stop_mtk_processes(&mut self) -> bool {
        let stopped = stop_mtk_processes(Path::new("/proc"), &MTK_PROCESSES, None);
        self.backend.agent_registered = false;
        stopped
    }

    fn log_wmt_diagnostics(&mut self) {
        log_wmt_diagnostics("power-on recovery");
    }
}

impl MtkBluedroidBackend {
    fn ask_mtk_power_on(&self) -> Result<(), DbusError> {
        let on_t0 = Instant::now();
        match self.dbus_call_bounded(
            "/",
            "com.kobo.bluetooth.BluedroidManager1.On",
            &[],
            BLUEDROID_ON_TIMEOUT_MS,
            None,
        ) {
            Ok(_) => eprintln!(
                "[bt-mtk] BluedroidManager1.On -> OK ({:.2}s)",
                on_t0.elapsed().as_secs_f32()
            ),
            Err(DbusError::Cancelled) => return Err(DbusError::Cancelled),
            Err(e) => eprintln!(
                "[bt-mtk] BluedroidManager1.On -> {} ({:.2}s)",
                e,
                on_t0.elapsed().as_secs_f32()
            ),
        }
        let set_t0 = Instant::now();
        let res = self
            .dbus_call_bounded(
                ADAPTER_PATH,
                "org.freedesktop.DBus.Properties.Set",
                &[
                    "string:org.bluez.Adapter1",
                    "string:Powered",
                    "variant:boolean:true",
                ],
                ADAPTER_POWER_SET_TIMEOUT_MS,
                None,
            )
            .map(|_| ());
        if let Err(ref e) = res {
            if !matches!(e, DbusError::Cancelled) {
                eprintln!(
                    "[bt-mtk] Adapter1.Set(Powered=true) -> {} ({:.2}s)",
                    e,
                    set_t0.elapsed().as_secs_f32()
                );
            }
        }
        res
    }

    fn powered_within(&self, limit: Duration) -> bool {
        let started = Instant::now();
        loop {
            if self.query_powered() {
                return true;
            }
            if self.is_cancelled() || started.elapsed() >= limit {
                return false;
            }
            thread::sleep(Duration::from_millis(250));
        }
    }

    /// Exports + registers our `org.bluez.Agent1` as default agent on the MTK stack.
    /// Momoji owns the foreground while Nickel is stopped, so register our own agent for SSP.
    pub(super) fn ensure_agent(&mut self) {
        if self.agent_registered {
            return;
        }
        if self.agent.is_none() {
            let Some(sink) = self.sink.clone() else {
                return;
            };
            match PairingAgent::start(sink) {
                Ok(a) => self.agent = Some(a),
                Err(e) => {
                    eprintln!("[bt-mtk] Pairing agent start failed: {}", e);
                    self.agent_error = Some(e);
                    return;
                }
            }
        }
        if let Some(agent) = self.agent.as_ref() {
            match agent.register(MTK_DBUS_DEST) {
                Ok(_) => {
                    self.agent_registered = true;
                    self.agent_error = None;
                }
                Err(e) => {
                    eprintln!("[bt-mtk] Pairing agent registration failed: {}", e);
                    self.agent_error = Some(e);
                }
            }
        }
    }

    /// One-shot diagnostic dump of the interfaces the MTK daemon exposes (goes to momoji.log).
    /// Heavy dumps are gated behind `MOMOJI_BT_DEBUG=1` to keep normal logs concise.
    fn log_introspection_once(&mut self) {
        if self.introspected {
            return;
        }
        self.introspected = true;
        if !bt_debug_enabled() {
            return;
        }
        log_introspection();
    }

    pub(super) fn is_mtk_bus_running_until(&self, deadline: Option<Instant>) -> bool {
        if self.is_cancelled() {
            return false;
        }
        let Some(timeout_ms) = remaining_budget_ms(deadline, 1_500) else {
            return false;
        };
        is_mtk_bus_running_bounded(timeout_ms, self.cancel.as_deref())
    }

    pub(super) fn query_powered(&self) -> bool {
        self.query_powered_until(None)
    }

    pub(super) fn query_powered_state_until(
        &self,
        deadline: Option<Instant>,
    ) -> Result<bool, DbusError> {
        if !is_wmt_ready() || !self.is_mtk_bus_running_until(deadline) {
            return Ok(false);
        }
        self.dbus_call_bounded(
            ADAPTER_PATH,
            "org.freedesktop.DBus.Properties.Get",
            &["string:org.bluez.Adapter1", "string:Powered"],
            1_500,
            deadline,
        )
        .map(|out| out.contains("boolean true"))
    }

    pub(super) fn query_powered_until(&self, deadline: Option<Instant>) -> bool {
        self.query_powered_state_until(deadline).unwrap_or(false)
    }

    fn query_discovering_default(&self, default: bool, deadline: Option<Instant>) -> bool {
        self.dbus_call_bounded(
            ADAPTER_PATH,
            "org.freedesktop.DBus.Properties.Get",
            &["string:org.bluez.Adapter1", "string:Discovering"],
            1_500,
            deadline,
        )
        .map(|out| out.contains("boolean true"))
        .unwrap_or(default)
    }

    /// Stops any active discovery loop — including one left behind by another process —
    /// without waking `mtkbtd` if the bus is not running. Keeps `Discoverable` untouched so
    /// Classic BR/EDR HID keyboards can reconnect immediately after scanning stops.
    pub(super) fn settle_discovery(&mut self) {
        self.settle_discovery_until(None);
    }

    pub(super) fn settle_discovery_until(&mut self, deadline: Option<Instant>) {
        if self.is_cancelled() {
            self.scanning = false;
            return;
        }
        let should_stop = self.scanning
            || (self.is_mtk_bus_running_until(deadline)
                && self.query_discovering_default(false, deadline));
        if should_stop && !self.is_cancelled() {
            let _ = self.dbus_call_bounded(
                ADAPTER_PATH,
                "org.bluez.Adapter1.StopDiscovery",
                &[],
                1_500,
                deadline,
            );
        }
        self.scanning = false;
    }

    pub(super) fn set_adapter_bool(&self, prop: &str, val: bool) {
        let prop_arg = format!("string:{}", prop);
        let val_arg = format!("variant:boolean:{}", if val { "true" } else { "false" });
        if let Err(e) = dbus_call(
            ADAPTER_PATH,
            "org.freedesktop.DBus.Properties.Set",
            &["string:org.bluez.Adapter1", &prop_arg, &val_arg],
        ) {
            eprintln!("[bt-mtk] Adapter1.Set({}={}) failed: {}", prop, val, e);
        }
    }

    pub(super) fn resolve_managed_devices(&mut self, dbus_output: &str) -> Vec<BtDeviceRow> {
        let mut devices = parse_managed_objects(dbus_output);
        let mut bt_config_names: Option<HashMap<String, String>> = None;
        for d in &mut devices {
            let key = d.mac.trim().to_ascii_uppercase();
            if !d.has_mac_like_name() && !d.name.trim().is_empty() {
                self.known_names.insert(key, d.name.clone());
            } else if let Some(cached) = self.known_names.get(&key) {
                d.name = cached.clone();
            } else {
                let config_names = bt_config_names
                    .get_or_insert_with(|| load_bt_config_names(&self.bt_config_path));
                if let Some(config_name) = config_names.get(&key) {
                    d.name = config_name.clone();
                }
            }
        }
        devices.retain(|d| d.paired || d.connected || d.is_hid_candidate || !d.has_mac_like_name());
        sort_managed_devices(&mut devices);
        devices
    }

    pub(super) fn query_devices(&mut self) -> Vec<BtDeviceRow> {
        self.query_devices_until(None)
    }

    pub(super) fn query_devices_until(&mut self, deadline: Option<Instant>) -> Vec<BtDeviceRow> {
        if !self.powered || self.is_cancelled() {
            return Vec::new();
        }
        match self.dbus_call_bounded(
            "/",
            "org.freedesktop.DBus.ObjectManager.GetManagedObjects",
            &[],
            2_500,
            deadline,
        ) {
            Ok(out) => self.resolve_managed_devices(&out),
            Err(_) => Vec::new(),
        }
    }

    pub(super) fn refresh_status_inner(&mut self) -> BtStatusSnapshot {
        self.powered = self.query_powered();
        if !self.powered {
            self.scanning = false;
            self.devices.clear();
            self.agent_registered = false;
        } else {
            self.was_activated = true;
            self.log_introspection_once();
            if self.scanning && !self.query_discovering_default(true, None) {
                // Bluedroid inquiry ends by itself after ~10-12s; keep it alive while scanning.
                let _ = dbus_call(ADAPTER_PATH, "org.bluez.Adapter1.StartDiscovery", &[]);
            }
            self.devices = self.query_devices();
        }
        BtStatusSnapshot {
            powered: self.powered,
            scanning: self.scanning,
            status_text: self.status_text.clone(),
            pairing_prompt: None,
            connecting_mac: None,
            devices: self.devices.clone(),
            was_activated: self.was_activated,
        }
    }

    pub(super) fn set_powered_off_until(
        &mut self,
        deadline: Option<Instant>,
    ) -> Result<(), String> {
        self.scanning = false;
        let daemon_stop_required = {
            let mut ops = MtkPowerOffOps {
                backend: self,
                deadline,
            };
            run_power_off_sequence(&mut ops)
        };
        if daemon_stop_required && !self.is_cancelled() {
            let enough_budget = match deadline {
                None => true,
                Some(end) => {
                    end.saturating_duration_since(Instant::now()) >= Duration::from_millis(500)
                }
            };
            if enough_budget {
                log_wmt_diagnostics("power-off failure");
                let _ = stop_mtk_processes(Path::new("/proc"), &MTK_PROCESSES, deadline);
            }
        }
        self.agent_registered = false;
        self.powered = false;
        self.status_text = "Bluetooth OFF".to_string();
        Ok(())
    }

    pub(super) fn set_powered_inner(&mut self, enabled: bool) -> Result<(), String> {
        if enabled {
            if !Path::new(MTK_STATE_DIR).is_dir() {
                return Err(
                    "Bluedroid 未初期化（先に Kobo 本体の設定で Bluetooth を一度オンにしてください）"
                        .to_string(),
                );
            }
            let already_powered = self.query_powered();
            if self.is_cancelled() {
                return Err("キャンセルされました".to_string());
            }
            if !already_powered {
                let _wifi_off_guard = ensure_wmt_loaded(&mut self.status_text)?;
                let mut recovery = MtkPowerOnRecovery { backend: self };
                run_power_on_with_recovery(&mut recovery).map_err(|e| e.to_user_message())?;
            }
            self.was_activated = true;
            self.set_adapter_bool("Pairable", true);
            // [HARDWARE] Classic BR/EDR HID keyboards fail to reconnect while Discoverable=false.
            self.set_adapter_bool("Discoverable", true);
            self.powered = true;
            self.log_introspection_once();
            self.ensure_agent();
            self.status_text = if self.agent_registered {
                "Bluetooth ON（Wi-Fi 省電力オフ）".to_string()
            } else {
                format!(
                    "Bluetooth ON（ペアリング用エージェント未登録: {}）",
                    self.agent_error.as_deref().unwrap_or("不明")
                )
            };
        } else {
            return self.set_powered_off_until(None);
        }
        Ok(())
    }

    pub(super) fn set_scanning_inner(&mut self, enabled: bool) -> Result<(), String> {
        if enabled {
            if !self.powered {
                self.set_powered_inner(true)?;
            }
            self.ensure_agent();
            self.set_adapter_bool("Pairable", true);
            self.set_adapter_bool("Discoverable", true);
            dbus_call(ADAPTER_PATH, "org.bluez.Adapter1.StartDiscovery", &[])
                .map_err(|e| e.to_user_message())?;
            self.scanning = true;
            self.status_text = "周辺キーボードを検索中（検出可能）...".to_string();
        } else {
            let _ = dbus_call(ADAPTER_PATH, "org.bluez.Adapter1.StopDiscovery", &[]);
            self.scanning = false;
            self.status_text = "スキャン停止".to_string();
        }
        Ok(())
    }

    pub(super) fn on_wake_health_check_inner(&mut self) -> WakeHealthReport {
        // Force re-registration after suspend: mtkbtd/btservice may have reset or dropped
        // our agent registration while the SoC was suspended.
        self.agent_registered = false;
        let powered = is_wmt_ready() && self.query_powered();
        self.powered = powered;
        if !powered {
            self.scanning = false;
            self.devices.clear();
            eprintln!("[bt-wake] powered=false any_connected=false agent_re_registered=false");
            return WakeHealthReport {
                powered: false,
                any_connected: false,
                agent_re_registered: false,
            };
        }
        self.was_activated = true;
        self.ensure_agent();
        self.devices = self.query_devices();
        let any_connected = self.devices.iter().any(|d| d.connected);
        if !any_connected {
            self.set_adapter_bool("Pairable", true);
            self.set_adapter_bool("Discoverable", true);
        }
        eprintln!(
            "[bt-wake] powered=true any_connected={} agent_re_registered={}",
            any_connected, self.agent_registered
        );
        WakeHealthReport {
            powered: true,
            any_connected,
            agent_re_registered: self.agent_registered,
        }
    }
}

trait PowerOffOps {
    fn is_cancelled(&mut self) -> bool;
    fn is_bus_running(&mut self) -> bool;
    fn unregister_agent(&mut self);
    fn query_powered_state(&mut self) -> Result<bool, DbusError>;
    fn disable_discoverable_and_discovery(&mut self);
    fn set_powered_false(&mut self) -> Result<(), DbusError>;
    fn call_bluedroid_off(&mut self) -> Result<(), DbusError>;
}

fn run_power_off_sequence<O: PowerOffOps>(ops: &mut O) -> bool {
    if ops.is_cancelled() || !ops.is_bus_running() {
        return false;
    }
    match ops.query_powered_state() {
        Ok(false) => {
            eprintln!("[bt-mtk] Adapter already Powered=false; skipping redundant power-off calls");
            return false;
        }
        Err(DbusError::Cancelled) => return false,
        Err(e) => {
            eprintln!(
                "[bt-mtk] Adapter1.Get(Powered) failed during power-off: {}; escalating daemon stop",
                e
            );
            return true;
        }
        Ok(true) => {}
    }
    if ops.is_cancelled() {
        return false;
    }
    ops.unregister_agent();
    if !ops.is_cancelled() {
        ops.disable_discoverable_and_discovery();
    }
    let mut daemon_stop_required = false;
    if !ops.is_cancelled() {
        if let Err(e) = ops.set_powered_false() {
            if !matches!(e, DbusError::Cancelled) {
                daemon_stop_required = true;
                eprintln!("[bt-mtk] Adapter1.Set(Powered=false) failed: {}", e);
            }
        }
    }
    if !ops.is_cancelled() {
        if let Err(e) = ops.call_bluedroid_off() {
            if !matches!(e, DbusError::Cancelled) {
                daemon_stop_required = true;
                eprintln!("[bt-mtk] BluedroidManager1.Off failed: {}", e);
            }
        }
    }
    daemon_stop_required
}

struct MtkPowerOffOps<'a> {
    backend: &'a mut MtkBluedroidBackend,
    deadline: Option<Instant>,
}

impl PowerOffOps for MtkPowerOffOps<'_> {
    fn is_cancelled(&mut self) -> bool {
        self.backend.is_cancelled()
    }

    fn is_bus_running(&mut self) -> bool {
        self.backend.is_mtk_bus_running_until(self.deadline)
    }

    fn unregister_agent(&mut self) {
        if self.backend.agent_registered && remaining_budget_ms(self.deadline, 1_500).is_some() {
            if let Some(agent) = self.backend.agent.as_ref() {
                agent.unregister(MTK_DBUS_DEST);
            }
        }
    }

    fn query_powered_state(&mut self) -> Result<bool, DbusError> {
        self.backend.query_powered_state_until(self.deadline)
    }

    fn disable_discoverable_and_discovery(&mut self) {
        let _ = self.backend.dbus_call_bounded(
            ADAPTER_PATH,
            "org.freedesktop.DBus.Properties.Set",
            &[
                "string:org.bluez.Adapter1",
                "string:Discoverable",
                "variant:boolean:false",
            ],
            1_000,
            self.deadline,
        );
        if !self.backend.is_cancelled() {
            let _ = self.backend.dbus_call_bounded(
                ADAPTER_PATH,
                "org.bluez.Adapter1.StopDiscovery",
                &[],
                1_000,
                self.deadline,
            );
        }
    }

    fn set_powered_false(&mut self) -> Result<(), DbusError> {
        self.backend
            .dbus_call_bounded(
                ADAPTER_PATH,
                "org.freedesktop.DBus.Properties.Set",
                &[
                    "string:org.bluez.Adapter1",
                    "string:Powered",
                    "variant:boolean:false",
                ],
                POWER_OFF_CALL_TIMEOUT_MS,
                self.deadline,
            )
            .map(|_| ())
    }

    fn call_bluedroid_off(&mut self) -> Result<(), DbusError> {
        self.backend
            .dbus_call_bounded(
                "/",
                "com.kobo.bluetooth.BluedroidManager1.Off",
                &[],
                POWER_OFF_CALL_TIMEOUT_MS,
                self.deadline,
            )
            .map(|_| ())
    }
}

#[cfg(test)]
mod tests;
