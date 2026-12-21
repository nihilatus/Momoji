# AGENTS.md — `momoji/src/bluetooth` Bluetooth Module Guidelines

> Before modifying this directory, **you MUST read [`docs/hardware/kobo-clara-bw.md` §2](../../../docs/hardware/kobo-clara-bw.md#2-bluetooth-architecture-mtk-bluedroid-over-system-d-bus)**. This module targets Kobo MTK Bluedroid (no kernel BlueZ); never apply standard desktop BlueZ assumptions.

## 1. Intentional Dual-Track D-Bus Design (Do Not Unify)

- `agent.rs`: Uses pure-Rust `zbus` to persistently export the Pairing Agent and listen for / emit D-Bus signals.
- `mtk/`: Control commands intentionally invoke the external `dbus-send` subprocess via `mtk/dbus_cli.rs` so hung MTK Bluedroid calls can be hard-timed-out and cooperatively canceled with `child.kill()`. **Strictly forbid rewriting `mtk/` control calls into blocking `zbus` calls that cannot be forcibly interrupted mid-flight.**

## 2. MTK Bluedroid Guardrails

- **No raw HCI or `org.bluez`**: Always communicate with `com.kobo.mtk.bluedroid` over the **system** D-Bus.
- **Typed internal errors only**: Drive `mtk/` control flow with typed errors, never UI copy or truncated strings; variants merging multiple hardware failure causes must retain the untruncated raw `stderr` for `eprintln!` (`Display`) diagnostics, converting via `to_user_message()` only at outward boundaries.
- **Cold-start WMT & Wi-Fi-off protection**: When `/dev/stpbt` is missing, `mtk/radio.rs` loads WMT and completes the measured handshake. Scan live `/proc` entries before spawning `wmt_launcher`; never spawn a duplicate, and fail closed without touching `/dev/wmtWifi` when duplicates exist. `WifiOffGuard` is created only after `write 1` succeeds and writes `0` on drop; warm starts and failed `write 1` paths must never write `0`. Recover stale/spinning daemons after non-cancelled power-on D-Bus errors or `Powered == false`, and escalate failed `BluedroidManager1.Off` with bounded `SIGTERM` -> `SIGKILL` cleanup.
- **Strict `GetManagedObjects` filtering**: When filtering remote devices, strictly require object paths to start with `/org/bluez/hci0/dev_` **with no subsequent `/`** (excluding `/org/bluez/hci0` mislabeled under `Device1` and GATT child paths).
- **Never rely on unreliable properties or unsupported methods**:
  - Never filter HID keyboards by `Device1.UUIDs`, never wait for `ServicesResolved == true`, never rely on `Appearance` or `Alias`, and never call unsupported `ConnectProfile` (device behavior: [SSOT §2](../../../docs/hardware/kobo-clara-bw.md#2-bluetooth-architecture-mtk-bluedroid-over-system-d-bus)).
  - **Set `Device1.Trusted = true` before `Pair()`/`Connect()` in the connect flow** (kept because whether pre-`Pair()` Set matters was not isolated), and connect via `Device1.Connect()` on `Paired == true` candidates. Do not treat `Trusted` as a hard gate for reconnecting an already-bonded device ([SSOT §2](../../../docs/hardware/kobo-clara-bw.md#2-bluetooth-architecture-mtk-bluedroid-over-system-d-bus)).
  - Handle empty remote `Device1.Name` (clearing trigger — `Pair()` vs connect — is not established) and BLE RPA switching to an Identity Address (new MAC). Display-name resolution order is fixed: non-empty remote `Device1.Alias` -> non-empty `Device1.Name` -> cached known `Name` (`known_names`) -> **read-only exact case-insensitive MAC-matching `Name` fallback from the `[lowercase_mac]` section of `/data/misc/bluedroid/bt_config.conf` (planned; not yet implemented in code)** -> `Address`. Tolerate missing, malformed, or stale config data; never log or expose `LinkKey` / `LE_LOCAL_KEY_*` values. (Local `Adapter1.Alias` is Kobo's own adapter name, not a remote-device label.)
- **Single true readiness condition**: `Connected == true` **plus** a live corresponding `uhid`/`evdev` keyboard node (this module has a one-way dependency on `input/`; never introduce a reverse dependency).
- **Reversed `uhid` identity**: Classic BT HID sysfs `uniq` may be a reversed BD_ADDR ([SSOT §2](../../../docs/hardware/kobo-clara-bw.md#2-bluetooth-architecture-mtk-bluedroid-over-system-d-bus)); accept forward or reversed identity, fail-closed when another device owns the reversed value.
- **First Classic pairing ACL retry**: when background SDP leaves a transient ACL without HID ([SSOT §2](../../../docs/hardware/kobo-clara-bw.md#2-bluetooth-architecture-mtk-bluedroid-over-system-d-bus)), preserve the initial live-HID wait; if no corresponding keyboard appears, no other live `uhid` keyboard is present, and the operation was not cancelled, issue `Device1.Disconnect()`, wait for `Connected=false`, then retry `Connect()` at most once — never substitute a wait for `ServicesResolved == true`.
- **No dependency on `ui/`**: This module must not depend on `ui/` (`ui/` one-way consumes domain types from `bluetooth/` such as `BtDeviceRow` and `PairingPrompt`).

## 3. Pairing Agent & Thread Boundaries

- **Takeover & export path**: While Nickel is terminated, Momoji owns `com.kobo.bluetooth.Agent` at object path **`/com/kobo/bluetooth/Agent`** (capital `A` required), exporting both `org.bluez.Agent1` and `com.kobo.bluetooth.BroadcastAgent1` (on `RequestConfirmation` / `DisplayPinCode` from `BroadcastAgentManager1` — the only signals it emits; there is no `DisplayPasskey`/`Cancel` — reply with `RequestConfirmed(o,b)` / `DisplayedPinCode(o,b)` on `BroadcastAgent1` after UI confirmation/rendering to resume Bluedroid).
- **Hard capability restriction**: `RegisterAgent` accepts **only `"DisplayYesNo"`** on hardware (details: [SSOT §2](../../../docs/hardware/kobo-clara-bw.md#2-bluetooth-architecture-mtk-bluedroid-over-system-d-bus)).
- **No Nickel deadlocks**: Never invoke the Nickel-owned Agent from synchronous NickelMenu `cmd_output` scripts.
- **Non-blocking main thread**: Isolate all slow D-Bus calls and bounded reconnection state machines in background workers (`service.rs` / `reconnect.rs`), communicating with the main thread over `mpsc`.
