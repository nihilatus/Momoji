use super::{
    PairingAgent, AGENT_CAPABILITIES, KOBO_AGENT_PATH, STALE_AGENT_PATHS, STALE_UNREGISTER_IFACES,
};
use zbus::zvariant::ObjectPath;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UnregisterCallResult {
    Ok,
    Error { timed_out: bool },
}

pub(super) fn is_zbus_timeout_error(err: &zbus::Error) -> bool {
    match err {
        zbus::Error::InputOutput(io_err) => io_err.kind() == std::io::ErrorKind::TimedOut,
        zbus::Error::FDO(fdo_err) => matches!(
            fdo_err.as_ref(),
            zbus::fdo::Error::NoReply(_)
                | zbus::fdo::Error::Timeout(_)
                | zbus::fdo::Error::TimedOut(_)
        ),
        zbus::Error::MethodError(name, ..) => {
            let name = name.as_str();
            name.ends_with(".NoReply") || name.ends_with(".Timeout") || name.ends_with(".TimedOut")
        }
        _ => false,
    }
}

pub(super) fn unregister_agent_paths<'a, F>(
    paths: &[&'a str],
    ifaces: &[&'a str],
    mut call: F,
) -> bool
where
    F: FnMut(&'a str, &'a str) -> UnregisterCallResult,
{
    for &path in paths {
        for &iface in ifaces {
            if matches!(
                call(path, iface),
                UnregisterCallResult::Error { timed_out: true }
            ) {
                return false;
            }
        }
    }
    true
}

pub(super) trait AgentRegisterOps {
    fn register_agent_manager(&mut self, cap: &str) -> Result<(), String>;
    fn unregister_stale(&mut self);
    fn request_default_agent(&mut self) -> Result<(), String>;
    fn register_broadcast_agent(&mut self, cap: &str) -> bool;
}

pub(super) fn register_agent_with_ops<O: AgentRegisterOps>(
    ops: &mut O,
) -> Result<&'static str, String> {
    let mut last_err = String::new();
    for &cap in AGENT_CAPABILITIES {
        let final_res = match ops.register_agent_manager(cap) {
            Ok(()) => Ok(()),
            Err(msg) => {
                eprintln!("[bt-agent] RegisterAgent ({}) first try -> {}", cap, msg);
                if msg.contains("AlreadyExists") {
                    ops.unregister_stale();
                    ops.register_agent_manager(cap)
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
        if let Err(e) = ops.request_default_agent() {
            eprintln!("[bt-agent] RequestDefaultAgent failed: {}", e);
        }
        let _ = ops.register_broadcast_agent(cap);
        return Ok(cap);
    }
    if ops.register_broadcast_agent(AGENT_CAPABILITIES[0]) {
        eprintln!(
            "[bt-agent] Registered {} (capability=\"{}\") via BroadcastAgentManager1",
            KOBO_AGENT_PATH, AGENT_CAPABILITIES[0]
        );
        Ok(AGENT_CAPABILITIES[0])
    } else {
        Err(last_err)
    }
}

pub(super) struct MtkAgentRegisterOps<'a> {
    pub(super) agent: &'a PairingAgent,
    pub(super) dest: &'a str,
    pub(super) path: ObjectPath<'a>,
}

impl AgentRegisterOps for MtkAgentRegisterOps<'_> {
    fn register_agent_manager(&mut self, cap: &str) -> Result<(), String> {
        self.agent
            .conn
            .call_method(
                Some(self.dest),
                "/org/bluez",
                Some("org.bluez.AgentManager1"),
                "RegisterAgent",
                &(self.path.clone(), cap),
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn unregister_stale(&mut self) {
        self.agent.try_unregister_stale(self.dest);
    }

    fn request_default_agent(&mut self) -> Result<(), String> {
        self.agent
            .conn
            .call_method(
                Some(self.dest),
                "/org/bluez",
                Some("org.bluez.AgentManager1"),
                "RequestDefaultAgent",
                &self.path,
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn register_broadcast_agent(&mut self, cap: &str) -> bool {
        self.agent
            .register_broadcast_agent(self.dest, &self.path, cap)
    }
}

impl PairingAgent {
    pub(super) fn try_unregister_stale(&self, dest: &str) {
        let _ = unregister_agent_paths(STALE_AGENT_PATHS, STALE_UNREGISTER_IFACES, |p, iface| {
            let Ok(obj) = ObjectPath::try_from(p) else {
                return UnregisterCallResult::Ok;
            };
            match self.conn.call_method(
                Some(dest),
                "/org/bluez",
                Some(iface),
                "UnregisterAgent",
                &obj,
            ) {
                Ok(_) => {
                    eprintln!("[bt-agent] Cleared stale agent {} via {}", p, iface);
                    UnregisterCallResult::Ok
                }
                Err(e) => {
                    let timed_out = is_zbus_timeout_error(&e);
                    let msg = e.to_string();
                    if !msg.contains("DoesNotExist") && !msg.contains("NotFound") {
                        eprintln!("[bt-agent] UnregisterAgent({}, {}) -> {}", p, iface, msg);
                    }
                    if timed_out {
                        eprintln!(
                            "[bt-agent] Aborting stale-agent cleanup after timeout on {} ({})",
                            iface, p
                        );
                    }
                    UnregisterCallResult::Error { timed_out }
                }
            }
        });
    }
}
