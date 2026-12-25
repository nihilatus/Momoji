use super::coordinator::BroadcastReply;
use super::{PairingAgent, KOBO_AGENT_PATH};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{ObjectPath, OwnedObjectPath};

pub(super) fn spawn_broadcast_reply_thread(
    reply_conn: Connection,
    reply_rx: mpsc::Receiver<BroadcastReply>,
) {
    thread::spawn(move || {
        for reply in reply_rx {
            match reply {
                BroadcastReply::RequestConfirmed { device, accepted } => {
                    match emit_broadcast_confirmation(&reply_conn, &device, accepted) {
                        Ok(()) => eprintln!(
                            "[bt-agent] Emitted BroadcastAgent1.RequestConfirmed({}, {}) -> OK",
                            device.as_str(),
                            accepted
                        ),
                        Err(e) => eprintln!(
                            "[bt-agent] Emitted BroadcastAgent1.RequestConfirmed({}, {}) -> {}",
                            device.as_str(),
                            accepted,
                            e
                        ),
                    }
                }
                BroadcastReply::DisplayedPinCode { device, accepted } => {
                    match emit_broadcast_pin_displayed(&reply_conn, &device, accepted) {
                        Ok(()) => eprintln!(
                            "[bt-agent] Emitted BroadcastAgent1.DisplayedPinCode({}, {}) -> OK",
                            device.as_str(),
                            accepted
                        ),
                        Err(e) => eprintln!(
                            "[bt-agent] Emitted BroadcastAgent1.DisplayedPinCode({}, {}) -> {}",
                            device.as_str(),
                            accepted,
                            e
                        ),
                    }
                }
            }
        }
    });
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

impl PairingAgent {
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

    pub(super) fn register_broadcast_agent(
        &self,
        dest: &str,
        path: &ObjectPath<'_>,
        cap: &str,
    ) -> bool {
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
        let coord = Arc::clone(&self.coord);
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
                            let code = format!("{:06}", passkey);
                            eprintln!(
                                "[bt-agent] Broadcast RequestConfirmation({}, {})",
                                device.as_str(),
                                code
                            );
                            coord.on_broadcast_request_confirmation(device, code);
                        } else if let Ok((device, code)) =
                            msg.body().deserialize::<(OwnedObjectPath, String)>()
                        {
                            eprintln!(
                                "[bt-agent] Broadcast RequestConfirmation({}, {})",
                                device.as_str(),
                                code
                            );
                            coord.on_broadcast_request_confirmation(device, code);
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
                            coord.on_broadcast_display_pin(device, pincode, None);
                        } else if let Ok((device, pincode_num)) =
                            msg.body().deserialize::<(OwnedObjectPath, u32)>()
                        {
                            let pincode = format!("{:06}", pincode_num);
                            eprintln!(
                                "[bt-agent] Broadcast DisplayPinCode({}, {})",
                                device.as_str(),
                                pincode
                            );
                            coord.on_broadcast_display_pin(device, pincode, None);
                        } else {
                            eprintln!("[bt-agent] Broadcast DisplayPinCode (unparsed body)");
                        }
                    }
                    Some("DisplayPasskey") => {
                        if let Ok((device, passkey, entered)) =
                            msg.body().deserialize::<(OwnedObjectPath, u32, u16)>()
                        {
                            let code = format!("{:06}", passkey);
                            eprintln!(
                                "[bt-agent] Broadcast DisplayPasskey({}, {}, entered={})",
                                device.as_str(),
                                code,
                                entered
                            );
                            coord.on_broadcast_display_pin(device, code, Some(entered));
                        } else if let Ok((device, passkey)) =
                            msg.body().deserialize::<(OwnedObjectPath, u32)>()
                        {
                            let code = format!("{:06}", passkey);
                            eprintln!(
                                "[bt-agent] Broadcast DisplayPasskey({}, {})",
                                device.as_str(),
                                code
                            );
                            coord.on_broadcast_display_pin(device, code, None);
                        } else {
                            eprintln!("[bt-agent] Broadcast DisplayPasskey (unparsed body)");
                        }
                    }
                    Some("Cancel") => {
                        eprintln!("[bt-agent] Broadcast Cancel");
                        sink.clear();
                    }
                    Some(other) => {
                        eprintln!("[bt-agent] Broadcast signal: {}", other);
                    }
                    None => {}
                }
            }
        });
    }
}
