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
//! * listens for `BroadcastAgentManager1` `RequestConfirmation` / `DisplayPinCode` /
//!   `DisplayPasskey` / `Cancel` signals, drives structured prompts in the E-Ink UI, and emits
//!   `BroadcastAgent1` signals only after user confirmation or after the E-Ink prompt finishes
//!   rendering;
//! * auto-authorizes the HID service.

mod broadcast;
mod coordinator;
mod dbus_iface;
mod prompt;
mod registration;

use crate::bluetooth::PairingSink;
use broadcast::spawn_broadcast_reply_thread;
use coordinator::{BroadcastReply, PairingCoordinator};
use dbus_iface::{MomojiAgent, MomojiBroadcastAgent};
#[cfg(test)]
use registration::AgentRegisterOps;
use registration::{
    is_zbus_timeout_error, register_agent_with_ops, unregister_agent_paths, MtkAgentRegisterOps,
    UnregisterCallResult,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;
use zbus::blocking::{connection, Connection};
use zbus::zvariant::ObjectPath;

pub const AGENT_PATH: &str = "/com/momoji/agent";
pub const KOBO_AGENT_PATH: &str = "/com/kobo/bluetooth/Agent";
/// Kobo MTK Bluedroid only accepts `"DisplayYesNo"`.
const AGENT_CAPABILITIES: &[&str] = &["DisplayYesNo"];
const AGENT_CONFIRM_TIMEOUT: Duration = Duration::from_secs(60);
/// [DEFAULT] Bounds blocking `zbus` control calls on the pairing-agent connection so a wedged
/// `mtkbtd` cannot bypass suspend/power-off deadlines behind D-Bus's 25 s default timeout.
const AGENT_METHOD_TIMEOUT: Duration = Duration::from_millis(1_500);
const DEFAULT_DISPLAY_PIN_FALLBACK_DELAY: Duration = Duration::from_millis(1_500);
const UNREGISTER_IFACES: &[&str] = &[
    "com.kobo.bluetooth.BroadcastAgentManager1",
    "org.bluez.AgentManager1",
];
const STALE_UNREGISTER_IFACES: &[&str] = &[
    "org.bluez.AgentManager1",
    "com.kobo.bluetooth.BroadcastAgentManager1",
];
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

/// Keeps the private D-Bus connection (and therefore the exported agent object) alive.
pub struct PairingAgent {
    conn: Connection,
    sink: PairingSink,
    coord: Arc<PairingCoordinator>,
    broadcast_stop: Arc<AtomicBool>,
    broadcast_started: Arc<AtomicBool>,
    broadcast_introspected: AtomicBool,
}

impl Drop for PairingAgent {
    fn drop(&mut self) {
        self.broadcast_stop.store(true, Ordering::SeqCst);
        self.sink.clear_responder();
    }
}

impl PairingAgent {
    /// Opens a dedicated system-bus connection and exports both pairing-agent interfaces.
    pub fn start(sink: PairingSink) -> Result<Self, String> {
        let (reply_tx, reply_rx) = mpsc::channel::<BroadcastReply>();
        let coord = PairingCoordinator::new(sink.clone(), reply_tx);
        let coord_for_ui = Arc::clone(&coord);
        sink.set_responder(Arc::new(move |action| {
            coord_for_ui.handle_ui_action(action);
        }));

        let conn_res = connection::Builder::system()
            .map_err(|e| format!("system bus: {}", e))
            .map(|b| b.method_timeout(AGENT_METHOD_TIMEOUT))
            .and_then(|b| {
                b.serve_at(
                    KOBO_AGENT_PATH,
                    MomojiAgent {
                        coord: Arc::clone(&coord),
                    },
                )
                .map_err(|e| format!("serve_at: {}", e))
            })
            .and_then(|b| {
                b.serve_at(KOBO_AGENT_PATH, MomojiBroadcastAgent)
                    .map_err(|e| format!("serve_at BroadcastAgent1: {}", e))
            })
            .and_then(|b| {
                b.serve_at(
                    AGENT_PATH,
                    MomojiAgent {
                        coord: Arc::clone(&coord),
                    },
                )
                .map_err(|e| format!("serve_at: {}", e))
            })
            .and_then(|b| b.build().map_err(|e| format!("D-Bus connect: {}", e)));

        let conn = match conn_res {
            Ok(c) => c,
            Err(e) => {
                sink.clear_responder();
                return Err(e);
            }
        };

        spawn_broadcast_reply_thread(conn.clone(), reply_rx);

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
            coord,
            broadcast_stop: Arc::new(AtomicBool::new(false)),
            broadcast_started: Arc::new(AtomicBool::new(false)),
            broadcast_introspected: AtomicBool::new(false),
        })
    }

    pub fn register(&self, dest: &str) -> Result<&'static str, String> {
        let path = ObjectPath::try_from(KOBO_AGENT_PATH).map_err(|e| e.to_string())?;
        let mut ops = MtkAgentRegisterOps {
            agent: self,
            dest,
            path,
        };
        let cap = register_agent_with_ops(&mut ops)?;
        eprintln!(
            "[bt-agent] Registered {} (capability=\"{}\") via {}/org/bluez",
            KOBO_AGENT_PATH, cap, dest
        );
        Ok(cap)
    }

    pub fn unregister(&self, dest: &str) {
        let _ = unregister_agent_paths(&[KOBO_AGENT_PATH], UNREGISTER_IFACES, |p, iface| {
            let Ok(path) = ObjectPath::try_from(p) else {
                return UnregisterCallResult::Ok;
            };
            match self.conn.call_method(
                Some(dest),
                "/org/bluez",
                Some(iface),
                "UnregisterAgent",
                &path,
            ) {
                Ok(_) => UnregisterCallResult::Ok,
                Err(e) => {
                    let timed_out = is_zbus_timeout_error(&e);
                    if timed_out {
                        eprintln!(
                            "[bt-agent] UnregisterAgent({}, {}) timed out; aborting remaining unregister calls",
                            p, iface
                        );
                    }
                    UnregisterCallResult::Error { timed_out }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests;
