//! Pairing agent (`org.bluez.Agent1` + `com.kobo.bluetooth.BroadcastAgent1`) for the
//! Kobo MTK `com.kobo.mtk.bluedroid` system D-Bus stack.
//!
//! Why this exists:
//! `start_momoji.sh` terminates `nickel` (which normally owns `com.kobo.bluetooth.Agent`).
//! Without an active pairing agent, `Device1.Pair` cannot complete SSP numeric comparison or
//! PIN/passkey prompts and Bluedroid fails pairing.
//!
//! This agent:
//! * claims `com.kobo.bluetooth.Agent` and exports `/com/kobo/bluetooth/Agent` (plus `/com/momoji/agent`);
//! * registers with capability `"DisplayYesNo"` (the only capability MTK Bluedroid accepts) via
//!   both `org.bluez.AgentManager1` and `com.kobo.bluetooth.BroadcastAgentManager1`;
//! * listens for `BroadcastAgentManager1` `RequestConfirmation` / `DisplayPinCode` signals, renders
//!   the 6-digit code or PIN on the E-Ink screen, and emits `BroadcastAgent1` confirmation signals;
//! * auto-authorizes the HID service.

use crate::bluetooth::PairingSink;
use std::fs::File;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use zbus::blocking::{connection, Connection, Proxy};
use zbus::interface;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath};

pub const AGENT_PATH: &str = "/com/momoji/agent";
pub const KOBO_AGENT_PATH: &str = "/com/kobo/bluetooth/Agent";
/// Kobo MTK Bluedroid only accepts `"DisplayYesNo"`.
const AGENT_CAPABILITIES: &[&str] = &["DisplayYesNo"];
const STALE_AGENT_PATHS: &[&str] = &[
    AGENT_PATH,
    "/com/kobo/bluetooth/Agent",
    "/com/kobo/bluetooth/agent",
    "/org/bluez/agent",
    "/com/kobo/agent",
    "/kobo/agent",
    "/agent",
    "/",
];

struct MomojiAgent {
    sink: PairingSink,
}

fn short_dev(device: &OwnedObjectPath) -> String {
    let s = device.as_str();
    s.rsplit('/')
        .next()
        .map(|tail| tail.trim_start_matches("dev_").replace('_', ":"))
        .unwrap_or_else(|| s.to_string())
}

fn random_six_digits() -> u32 {
    let mut buf = [0u8; 4];
    let from_urandom = File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .is_ok();
    let n = if from_urandom {
        u32::from_le_bytes(buf)
    } else {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos() ^ (d.as_secs() as u32))
            .unwrap_or(123_456)
    };
    n % 1_000_000
}

#[interface(name = "org.bluez.Agent1")]
impl MomojiAgent {
    fn release(&self) {
        eprintln!("[bt-agent] Release()");
        self.sink.clear();
    }

    /// Legacy (pre-SSP) keyboards: Kobo picks a PIN, user types it on the keyboard + Enter.
    fn request_pin_code(&self, device: OwnedObjectPath) -> String {
        let pin = format!("{:06}", random_six_digits());
        eprintln!("[bt-agent] RequestPinCode({}) -> {}", device.as_str(), pin);
        self.sink
            .show(format!("キーボードで {} を入力して Enter", pin));
        pin
    }

    fn display_pin_code(&self, device: OwnedObjectPath, pincode: String) {
        eprintln!(
            "[bt-agent] DisplayPinCode({}, {})",
            device.as_str(),
            pincode
        );
        self.sink
            .show(format!("キーボードで {} を入力して Enter", pincode));
    }

    fn request_passkey(&self, device: OwnedObjectPath) -> u32 {
        let pk = random_six_digits();
        eprintln!(
            "[bt-agent] RequestPasskey({}) -> {:06}",
            device.as_str(),
            pk
        );
        self.sink
            .show(format!("キーボードで {:06} を入力して Enter", pk));
        pk
    }

    /// SSP passkey entry: Kobo displays, the keyboard types.
    fn display_passkey(&self, device: OwnedObjectPath, passkey: u32, entered: u16) {
        eprintln!(
            "[bt-agent] DisplayPasskey({}, {:06}, entered={})",
            device.as_str(),
            passkey,
            entered
        );
        self.sink.show(format!(
            "キーボードで {:06} を入力して Enter（{}桁入力済）",
            passkey, entered
        ));
    }

    /// SSP numeric comparison (e.g. Android HID keyboard emulator). Auto-accepted on the Kobo
    /// side; the user confirms on the phone after checking the number matches.
    fn request_confirmation(&self, device: OwnedObjectPath, passkey: u32) {
        eprintln!(
            "[bt-agent] RequestConfirmation({}, {:06}) -> accept",
            device.as_str(),
            passkey
        );
        self.sink.show(format!(
            "確認コード {:06}：スマホ側で同じ番号なら「ペア設定」をタップ",
            passkey
        ));
    }

    fn request_authorization(&self, device: OwnedObjectPath) {
        eprintln!(
            "[bt-agent] RequestAuthorization({}) -> accept",
            device.as_str()
        );
        self.sink
            .show(format!("ペアリング承認中 ({})...", short_dev(&device)));
    }

    fn authorize_service(&self, device: OwnedObjectPath, uuid: String) {
        eprintln!(
            "[bt-agent] AuthorizeService({}, {}) -> accept",
            device.as_str(),
            uuid
        );
    }

    fn cancel(&self) {
        eprintln!("[bt-agent] Cancel()");
        self.sink.clear();
    }
}

struct MomojiBroadcastAgent;

#[interface(name = "com.kobo.bluetooth.BroadcastAgent1")]
impl MomojiBroadcastAgent {
    #[zbus(signal)]
    async fn request_confirmed(
        emitter: &SignalEmitter<'_>,
        device: OwnedObjectPath,
        accepted: bool,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn displayed_pin_code(
        emitter: &SignalEmitter<'_>,
        device: OwnedObjectPath,
        accepted: bool,
    ) -> zbus::Result<()>;
}

/// Keeps the private D-Bus connection (and therefore the exported agent object) alive.
pub struct PairingAgent {
    conn: Connection,
    sink: PairingSink,
    broadcast_stop: Arc<AtomicBool>,
    broadcast_started: Arc<AtomicBool>,
    broadcast_introspected: AtomicBool,
}

impl Drop for PairingAgent {
    fn drop(&mut self) {
        self.broadcast_stop.store(true, Ordering::SeqCst);
    }
}

impl PairingAgent {
    /// Opens a dedicated system-bus connection and exports both pairing-agent interfaces.
    pub fn start(sink: PairingSink) -> Result<Self, String> {
        let conn = connection::Builder::system()
            .map_err(|e| format!("system bus: {}", e))?
            .serve_at(KOBO_AGENT_PATH, MomojiAgent { sink: sink.clone() })
            .map_err(|e| format!("serve_at: {}", e))?
            .serve_at(KOBO_AGENT_PATH, MomojiBroadcastAgent)
            .map_err(|e| format!("serve_at BroadcastAgent1: {}", e))?
            .serve_at(AGENT_PATH, MomojiAgent { sink: sink.clone() })
            .map_err(|e| format!("serve_at: {}", e))?
            .build()
            .map_err(|e| format!("D-Bus connect: {}", e))?;
        match conn.request_name("com.kobo.bluetooth.Agent") {
            Ok(()) => eprintln!("[bt-agent] Acquired D-Bus name com.kobo.bluetooth.Agent"),
            Err(e) => eprintln!(
                "[bt-agent] Could not acquire com.kobo.bluetooth.Agent (non-fatal): {}",
                e
            ),
        }
        eprintln!(
            "[bt-agent] Exported {} and {} on {}",
            KOBO_AGENT_PATH,
            AGENT_PATH,
            conn.unique_name()
                .map(|n| n.to_string())
                .unwrap_or_else(|| "?".to_string())
        );
        Ok(Self {
            conn,
            sink,
            broadcast_stop: Arc::new(AtomicBool::new(false)),
            broadcast_started: Arc::new(AtomicBool::new(false)),
            broadcast_introspected: AtomicBool::new(false),
        })
    }

    /// One-shot compact introspection of `com.kobo.bluetooth.BroadcastAgentManager1` on `/org/bluez`.
    /// Returns the detected input argument count of `RegisterAgent` if found.
    fn inspect_broadcast_agent_manager(&self, dest: &str) -> Option<usize> {
        let reply = match self.conn.call_method(
            Some(dest),
            "/org/bluez",
            Some("org.freedesktop.DBus.Introspectable"),
            "Introspect",
            &(),
        ) {
            Ok(r) => r,
            Err(e) => {
                if !self.broadcast_introspected.swap(true, Ordering::SeqCst) {
                    eprintln!("[bt-agent] Introspect /org/bluez failed: {}", e);
                }
                return None;
            }
        };
        let xml = match reply.body().deserialize::<String>() {
            Ok(s) => s,
            Err(_) => return None,
        };

        let mut in_broadcast_iface = false;
        let mut in_agent_manager_iface = false;
        let mut in_register = false;
        let mut reg_in_args: usize = 0;
        let mut found_register = false;
        let mut broadcast_summary: Vec<&str> = Vec::new();
        let mut agent_manager_summary: Vec<&str> = Vec::new();

        for raw in xml.lines() {
            let line = raw.trim();
            if line.starts_with("<interface name=") {
                in_broadcast_iface = line.contains("com.kobo.bluetooth.BroadcastAgentManager1");
                in_agent_manager_iface = line.contains("org.bluez.AgentManager1");
                continue;
            }
            if line.starts_with("</interface>") {
                in_broadcast_iface = false;
                in_agent_manager_iface = false;
                continue;
            }
            if line.starts_with("<method ")
                || line.starts_with("<signal ")
                || line.starts_with("<arg ")
            {
                if in_broadcast_iface {
                    broadcast_summary.push(line);
                }
                if in_agent_manager_iface {
                    agent_manager_summary.push(line);
                }
            }
            if in_broadcast_iface && line.contains("<method name=\"RegisterAgent\"") {
                in_register = true;
                found_register = true;
            } else if in_broadcast_iface && in_register && line.starts_with("</method>") {
                in_register = false;
            } else if in_broadcast_iface
                && in_register
                && line.starts_with("<arg ")
                && !line.contains("direction=\"out\"")
            {
                reg_in_args += 1;
            }
        }

        if !self.broadcast_introspected.swap(true, Ordering::SeqCst) {
            if broadcast_summary.is_empty() {
                eprintln!("[bt-agent] BroadcastAgentManager1 introspect: (not present)");
            } else {
                eprintln!(
                    "[bt-agent] BroadcastAgentManager1 introspect: {}",
                    broadcast_summary.join(" ")
                );
            }
            if agent_manager_summary.is_empty() {
                eprintln!("[bt-agent] AgentManager1 introspect: (not present)");
            } else {
                eprintln!(
                    "[bt-agent] AgentManager1 introspect: {}",
                    agent_manager_summary.join(" ")
                );
            }
        }

        if found_register {
            Some(reg_in_args)
        } else {
            None
        }
    }

    fn register_broadcast_agent(&self, dest: &str, path: &ObjectPath<'_>, cap: &str) -> bool {
        let reg_args = self.inspect_broadcast_agent_manager(dest);
        let res = match reg_args {
            Some(1) => self
                .conn
                .call_method(
                    Some(dest),
                    "/org/bluez",
                    Some("com.kobo.bluetooth.BroadcastAgentManager1"),
                    "RegisterAgent",
                    path,
                )
                .map(|_| "(o)")
                .map_err(|e| e.to_string()),
            _ => match self.conn.call_method(
                Some(dest),
                "/org/bluez",
                Some("com.kobo.bluetooth.BroadcastAgentManager1"),
                "RegisterAgent",
                &(path.clone(), cap),
            ) {
                Ok(_) => Ok("(os)"),
                Err(e) => {
                    let msg = e.to_string();
                    if msg.contains("InvalidArgs") || msg.contains("signature") {
                        self.conn
                            .call_method(
                                Some(dest),
                                "/org/bluez",
                                Some("com.kobo.bluetooth.BroadcastAgentManager1"),
                                "RegisterAgent",
                                path,
                            )
                            .map(|_| "(o)")
                            .map_err(|e2| e2.to_string())
                    } else {
                        Err(msg)
                    }
                }
            },
        };
        let registered = match res {
            Ok(sig) => {
                eprintln!(
                    "[bt-agent] BroadcastAgentManager1.RegisterAgent {} -> OK",
                    sig
                );
                true
            }
            Err(e) if e.contains("AlreadyExists") => {
                eprintln!(
                    "[bt-agent] BroadcastAgentManager1.RegisterAgent -> shared slot (AlreadyExists)"
                );
                true
            }
            Err(e) => {
                eprintln!("[bt-agent] BroadcastAgentManager1.RegisterAgent -> {}", e);
                false
            }
        };
        self.start_broadcast_listener(dest);
        registered
    }

    fn start_broadcast_listener(&self, dest: &str) {
        if self.broadcast_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let conn = self.conn.clone();
        let sink = self.sink.clone();
        let stop = Arc::clone(&self.broadcast_stop);
        let started = Arc::clone(&self.broadcast_started);
        let dest_owned = dest.to_string();
        thread::spawn(move || {
            struct ClearOnExit(Arc<AtomicBool>);
            impl Drop for ClearOnExit {
                fn drop(&mut self) {
                    self.0.store(false, Ordering::SeqCst);
                }
            }
            let _guard = ClearOnExit(started);

            let proxy = match Proxy::new(
                &conn,
                dest_owned.as_str(),
                "/org/bluez",
                "com.kobo.bluetooth.BroadcastAgentManager1",
            ) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("[bt-agent] BroadcastAgentManager1 proxy failed: {}", e);
                    return;
                }
            };
            let signals = match proxy.receive_all_signals() {
                Ok(s) => s,
                Err(e) => {
                    eprintln!(
                        "[bt-agent] BroadcastAgentManager1 receive_all_signals failed: {}",
                        e
                    );
                    return;
                }
            };
            eprintln!("[bt-agent] Listening for BroadcastAgentManager1 signals on /org/bluez");
            for msg in signals {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let member = msg.header().member().map(|m| m.as_str().to_string());
                match member.as_deref() {
                    Some("RequestConfirmation") => {
                        if let Ok((device, passkey)) =
                            msg.body().deserialize::<(OwnedObjectPath, u32)>()
                        {
                            eprintln!(
                                "[bt-agent] Broadcast RequestConfirmation({}, {:06})",
                                device.as_str(),
                                passkey
                            );
                            sink.show(format!(
                                "確認コード {:06}：スマホ側で同じ番号なら「ペア設定」をタップ",
                                passkey
                            ));
                            thread::sleep(Duration::from_millis(200));
                            let result = emit_broadcast_confirmation(&conn, &device, true);
                            match result {
                                Ok(()) => eprintln!(
                                    "[bt-agent] Emitted BroadcastAgent1.RequestConfirmed({}, true) -> OK",
                                    device.as_str()
                                ),
                                Err(e) => eprintln!(
                                    "[bt-agent] Emitted BroadcastAgent1.RequestConfirmed({}, true) -> {}",
                                    device.as_str(),
                                    e
                                ),
                            }
                        } else {
                            eprintln!("[bt-agent] Broadcast RequestConfirmation (unparsed body)");
                        }
                    }
                    Some("DisplayPinCode") => {
                        if let Ok((device, pincode)) =
                            msg.body().deserialize::<(OwnedObjectPath, String)>()
                        {
                            eprintln!(
                                "[bt-agent] Broadcast DisplayPinCode({}, {})",
                                device.as_str(),
                                pincode
                            );
                            sink.show(format!("キーボードで {} を入力して Enter", pincode));
                            thread::sleep(Duration::from_millis(200));
                            let result = emit_broadcast_pin_displayed(&conn, &device, true);
                            match result {
                                Ok(()) => eprintln!(
                                    "[bt-agent] Emitted BroadcastAgent1.DisplayedPinCode({}, true) -> OK",
                                    device.as_str()
                                ),
                                Err(e) => eprintln!(
                                    "[bt-agent] Emitted BroadcastAgent1.DisplayedPinCode({}, true) -> {}",
                                    device.as_str(),
                                    e
                                ),
                            }
                        } else {
                            eprintln!("[bt-agent] Broadcast DisplayPinCode (unparsed body)");
                        }
                    }
                    Some(other) => {
                        eprintln!("[bt-agent] Broadcast signal: {}", other);
                    }
                    None => {}
                }
            }
        });
    }

    fn try_unregister_stale(&self, dest: &str) {
        for &p in STALE_AGENT_PATHS {
            let Ok(obj) = ObjectPath::try_from(p) else {
                continue;
            };
            for iface in [
                "org.bluez.AgentManager1",
                "com.kobo.bluetooth.BroadcastAgentManager1",
            ] {
                match self.conn.call_method(
                    Some(dest),
                    "/org/bluez",
                    Some(iface),
                    "UnregisterAgent",
                    &obj,
                ) {
                    Ok(_) => eprintln!("[bt-agent] Cleared stale agent {} via {}", p, iface),
                    Err(e) => {
                        let msg = e.to_string();
                        if !msg.contains("DoesNotExist") && !msg.contains("NotFound") {
                            eprintln!("[bt-agent] UnregisterAgent({}, {}) -> {}", p, iface, msg);
                        }
                    }
                }
            }
        }
    }

    pub fn register(&self, dest: &str) -> Result<&'static str, String> {
        let path = ObjectPath::try_from(KOBO_AGENT_PATH).map_err(|e| e.to_string())?;
        let mut broadcast_registered =
            self.register_broadcast_agent(dest, &path, AGENT_CAPABILITIES[0]);
        let mut last_err = String::new();
        for &cap in AGENT_CAPABILITIES {
            let first_err = match self.conn.call_method(
                Some(dest),
                "/org/bluez",
                Some("org.bluez.AgentManager1"),
                "RegisterAgent",
                &(path.clone(), cap),
            ) {
                Ok(_) => None,
                Err(e) => Some(e.to_string()),
            };
            let final_res = match first_err {
                None => Ok(()),
                Some(msg) => {
                    eprintln!("[bt-agent] RegisterAgent ({}) first try -> {}", cap, msg);
                    if msg.contains("AlreadyExists") {
                        self.try_unregister_stale(dest);
                        broadcast_registered = false;
                        self.conn
                            .call_method(
                                Some(dest),
                                "/org/bluez",
                                Some("org.bluez.AgentManager1"),
                                "RegisterAgent",
                                &(path.clone(), cap),
                            )
                            .map(|_| ())
                            .map_err(|e| e.to_string())
                    } else {
                        Err(msg)
                    }
                }
            };
            match final_res {
                Ok(()) => {
                    eprintln!("[bt-agent] AgentManager1.RegisterAgent ({}) -> OK", cap);
                }
                Err(msg) => {
                    eprintln!(
                        "[bt-agent] AgentManager1.RegisterAgent ({}) failed: {}",
                        cap, msg
                    );
                    last_err = msg;
                    continue;
                }
            }
            if let Err(e) = self.conn.call_method(
                Some(dest),
                "/org/bluez",
                Some("org.bluez.AgentManager1"),
                "RequestDefaultAgent",
                &path,
            ) {
                eprintln!("[bt-agent] RequestDefaultAgent failed: {}", e);
            }
            if !broadcast_registered {
                self.register_broadcast_agent(dest, &path, cap);
            }
            eprintln!(
                "[bt-agent] Registered {} (capability=\"{}\") via {}/org/bluez",
                KOBO_AGENT_PATH, cap, dest
            );
            return Ok(cap);
        }
        if broadcast_registered {
            eprintln!(
                "[bt-agent] Registered {} (capability=\"{}\") via BroadcastAgentManager1",
                KOBO_AGENT_PATH, AGENT_CAPABILITIES[0]
            );
            Ok(AGENT_CAPABILITIES[0])
        } else {
            Err(last_err)
        }
    }

    pub fn unregister(&self, dest: &str) {
        for agent_path in [KOBO_AGENT_PATH, AGENT_PATH] {
            if let Ok(path) = ObjectPath::try_from(agent_path) {
                let _ = self.conn.call_method(
                    Some(dest),
                    "/org/bluez",
                    Some("com.kobo.bluetooth.BroadcastAgentManager1"),
                    "UnregisterAgent",
                    &path,
                );
                let _ = self.conn.call_method(
                    Some(dest),
                    "/org/bluez",
                    Some("org.bluez.AgentManager1"),
                    "UnregisterAgent",
                    &path,
                );
            }
        }
    }
}

fn emit_broadcast_confirmation(
    conn: &Connection,
    device: &OwnedObjectPath,
    accepted: bool,
) -> zbus::Result<()> {
    conn.emit_signal(
        None::<&str>,
        KOBO_AGENT_PATH,
        "com.kobo.bluetooth.BroadcastAgent1",
        "RequestConfirmed",
        &(device, accepted),
    )
}

fn emit_broadcast_pin_displayed(
    conn: &Connection,
    device: &OwnedObjectPath,
    accepted: bool,
) -> zbus::Result<()> {
    conn.emit_signal(
        None::<&str>,
        KOBO_AGENT_PATH,
        "com.kobo.bluetooth.BroadcastAgent1",
        "DisplayedPinCode",
        &(device, accepted),
    )
}

#[cfg(test)]
mod tests {
    use super::{KOBO_AGENT_PATH, STALE_AGENT_PATHS};

    #[test]
    fn kobo_agent_path_uses_native_case_and_cleans_legacy_path() {
        assert_eq!(KOBO_AGENT_PATH, "/com/kobo/bluetooth/Agent");
        assert!(STALE_AGENT_PATHS.contains(&"/com/kobo/bluetooth/Agent"));
        assert!(STALE_AGENT_PATHS.contains(&"/com/kobo/bluetooth/agent"));
    }
}
