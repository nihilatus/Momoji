# Kobo Clara BW Hardware & OS Ground-Truth Spec

> **Status:** Verified **specifically** on Kobo Clara BW `N365`, FW `4.46.23852` (2026-12-13, including live connected BLE HID keyboard dump and 36-point LM3630A frontlight/warmth matrix; 2026-12-19, Classic Bluetooth BR/EDR HID keyboard connected and typing; 2026-12-20 and 2026-12-21 read-only SSH re-verification covering platform/CPU/mounts, full D-Bus introspection, `org.bluez.AgentManager1` capability probe, WMT/BT daemons, PMIC and USB OTG `extcon` ([evidence](logs/2026-12-20_ssh-native-system_platform.md)) ([evidence](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md)); 2026-12-21 Session A read-only SSH re-verification (kernel config, power supply, suspend, backlight, input sysfs) and complete `--probe-hw` capture ([evidence](logs/2026-12-21_ssh-kernelconfig-power-input-review.md)) ([evidence](logs/2026-12-21_probe-hw_display-frontlight-battery-input.md)); 2026-12-21 Session B Classic HID connected snapshot (D-Bus + input/hidraw sysfs + dmesg) ([evidence](logs/2026-12-21_ssh-classic-hid-keyboard_connected-snapshot.md))).

> **Rule for AI Agents:** Treat this file as read-only empirical ground truth. Do not override these paths, D-Bus behaviors, or kernel limitations with generic Linux/BlueZ assumptions.

---

## 1. Platform, OS & Filesystem

- **Kernel / Firmware:** `Linux 4.9.77 #1 SMP PREEMPT armv7l` (Kobo Firmware `4.46.23852`) ([evidence](logs/2026-12-20_ssh-native-system_platform.md))
- **SoC / CPU:** **STRICTLY 1 CORE (No true parallelism)** — MediaTek MT8110 (DT compatible `mediatek,mt8110`, `mediatek,mt8512`; board/driver family `mt8113t` ([evidence](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md), as `/drivers/mt8113t-ntx/mt66xx/wmt_drv.ko`), ARMv7 (`v7l`, Cortex-A53 `0x41`/`0xd03` r0p4 32-bit, NEON, VFPv4, hardware `aes`/`sha1`/`sha2`/`crc32`). `SMP` in `uname -a` is a build flag only ([evidence](logs/2026-12-20_ssh-native-system_platform.md)).


- **Memory:** `MemTotal` ~438 MiB (`448,932 kB`), `MemAvailable` ~304–307 MiB idle (314,136 kB in 2026-12-20 SSH snapshot), **no swap**
- **Mounts & Constraints:**
  - `/` (`/dev/root`): `ext4`, ~976 MB (`rw,noatime,nodiratime`)
  - `/mnt/onboard` (`/dev/mmcblk0p12`): `vfat` (FAT32), ~12.5 GB — **no per-file POSIX permission bits**; the vfat driver synthesizes modes from the mount options (`fmask=0022,dmask=0022` — files/directories appear `0755`; no `noexec`), so do not rely on per-file `+x`/shebang: launch shell scripts explicitly via `/bin/sh <path>`, with strictly Unix `LF` line endings; **does not support directory `fsync()`** (`sync_all()` on a directory fd returns `EINVAL` / `EOPNOTSUPP`, i.e., Rust `ErrorKind::InvalidInput` / `Unsupported`)
  - `/tmp`: `tmpfs`, ~219 MB (safe for temporary files / runtime logs / staging before copy+`sync`)
  - `/var/lib`: `tmpfs`, **16 KB** — DO NOT write state here
  - `/var/log`: `tmpfs`, **16 KB** — DO NOT write logs here
  - `/var/run`: `tmpfs`, 128 KB
  - `/sys/kernel/debug`: `debugfs` mounted
  - `/dev`: `tmpfs` mounted **over** `devtmpfs` — kernel `devtmpfs` auto-nodes are shadowed by the `tmpfs` overlay, so visible `/dev` nodes depend on the userspace `/sbin/udevd -d` (`/proc/sys/kernel/hotplug` is empty, i.e. netlink uevent mode) rather than kernel `devtmpfs`; in practice nodes can still be missing or stale after hotplug/suspend-resume (root cause of missing/stale `/dev/input/eventN` nodes across hotplug/suspend; see §3) ([evidence](logs/2026-12-20_ssh-native-system_platform.md)) ([evidence](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md)).

- **Native SSH:** `/usr/sbin/sshd` is started at boot by `/etc/init.d/ssh` if `/mnt/onboard/.kobo/ssh-enabled` exists (independent of `nickel`) ([evidence](logs/2026-12-20_ssh-native-system_platform.md)).

---

## 2. Bluetooth Architecture (MTK Bluedroid over System D-Bus)

### Kernel & Daemon Stack
- **Kernel Config:** `# CONFIG_BT is not set` (no Linux BlueZ kernel stack / no `hci` kernel sockets) ([evidence](logs/2026-12-21_ssh-kernelconfig-power-input-review.md)).
- **Modules:** Out-of-tree MTK combo drivers (`wmt_drv`, `wmt_cdev_bt`, `wmt_chrdev_wifi`, `wlan_drv_gen4m`). Wi-Fi (`w:2`) and BT (`b:2`) toggle independently inside WMT.
- **Virtual HID:** `CONFIG_UHID=y` (`/dev/uhid`), `CONFIG_HID_GENERIC=y` ([evidence](logs/2026-12-21_ssh-kernelconfig-power-input-review.md)).
- **Headless Daemons (survive killing `nickel`):**
  - `/bin/dbus-daemon --system`
  - `/usr/bin/wmt_launcher -p /lib/firmware`
  - kernel threads `[mtk_wmtd]` / `[mtk_wmtd_worker]` (run alongside the daemons listed here)
  - `/usr/local/Kobo/mtkbtd-launcher.sh` -> runs `LD_LIBRARY_PATH=/usr/local/Kobo /usr/local/Kobo/mtkbtd -skipFontLoad -platform kobo:noscreen --debug`
  - `/usr/bin/btservice` ([evidence](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md))
- **Config & state directories:** `/etc/bluetooth/` (`bt_stack.conf`, `bt_did.conf`, `main.conf`); persistent Bluedroid state lives in `/data/misc/bluedroid` (observed contents: `bt_config.conf` and `bt_config.bak`; created on first Bluetooth enable in native Kobo settings) ([evidence](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md)).
- **Cold-boot WMT initialization:** If neither Wi-Fi nor Bluetooth has been enabled since boot, `/dev/stpbt` does not exist. Bringing up WMT follows Nickel's `MTK.cpp` sequence: `insmod` `/drivers/mt8113t-ntx/mt66xx/wmt_drv.ko`, run `/usr/bin/wmt_loader` and `/usr/bin/wmt_launcher -p /lib/firmware`, perform the `/proc/driver/wmt_dbg` handshake and briefly write `1` to `/dev/wmtWifi` to wake connsys, then write `0` back to `/dev/wmtWifi` so Wi-Fi stays off ([evidence](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md)).
- **Stale daemon quirk (`mtkbtd` / `btservice`):** If `mtkbtd` crashes while `btservice` remains running, `BluedroidManager1.On()` and `Adapter1.Powered = true` can both return success while `Adapter1.Powered` stays `false`. Stopping both `mtkbtd` and `btservice` lets D-Bus activation launch a clean instance.

### System D-Bus API
- **Bus:** System Bus (`DBUS_BUS_SYSTEM`)
- **Destination:** `com.kobo.mtk.bluedroid` (NOT `org.bluez`)

| Object Path | Interface | Methods / Signals / Key Properties |
| :--- | :--- | :--- |
| `/` | `com.kobo.bluetooth.BluedroidManager1` | Methods: `On()`, `Off()`; Prop: `LimitedInquiry` (`b`, rw) ([evidence](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md)) |
| `/` | `org.freedesktop.DBus.ObjectManager` | Method: `GetManagedObjects()`; Signals: `InterfacesAdded`, `InterfacesRemoved` ([evidence](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md)) |
| `/org/bluez` | `org.bluez.AgentManager1` | Methods: `RegisterAgent(o, s)`, `UnregisterAgent(o)`, `RequestDefaultAgent(o)` *(no `ProfileManager1` declared on `/org/bluez`)* ([evidence](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md)) |
| `/org/bluez` | `com.kobo.bluetooth.BroadcastAgentManager1` | Methods: `RegisterAgent(o, s)`, `UnregisterAgent(o)`; Signals: `DisplayPinCode(o, s)`, `RequestConfirmation(o, u)` *(no `DisplayPasskey` or `Cancel` signal declared)* ([evidence](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md)) |
| `/org/bluez/hci0` | `org.bluez.Adapter1` | Methods: `StartDiscovery()`, `StopDiscovery()`, `SetDiscoveryFilter(a{sv})`, `GetDiscoveryFilters()`, `RemoveDevice(o)`; Props: `Address`, `AddressType`, `Name`, `Alias` (rw), `Class`, `Powered` (rw), `Discoverable` (rw), `DiscoverableTimeout` (rw), `Pairable` (rw), `PairableTimeout` (rw), `Discovering`, `UUIDs`, `Modalias` ([evidence](logs/2026-12-20_kobo-bluetooth-cli-log-cleaned.md)) |
| `/org/bluez/hci0` | `org.bluez.Media1` | Methods: `RegisterEndpoint(o, a{sv})`, `UnregisterEndpoint(o)`, `RegisterPlayer(o, a{sv})`, `UnregisterPlayer(o)`, `RegisterApplication(o, a{sv})`, `UnregisterApplication(o)` *(only non-standard interfaces on `/org/bluez/hci0` are `Adapter1`/`Media1`; no `GattManager1`/`LEAdvertisingManager1` declared)* ([evidence](logs/2026-12-20_ssh-bluetooth-dbus-introspection.md)) |
| `/org/bluez/hci0/dev_XX_XX_XX_XX_XX_XX` | `org.bluez.Device1` | Methods: `Connect()`, `Disconnect()`, `ConnectProfile(s)` *(declared in introspection, unsupported at runtime)*, `DisconnectProfile(s)`, `Pair()`, `CancelPairing()`; Props: `Address`, `Name`, `Alias` (rw), `Class`, `Appearance`, `Icon`, `Paired`, `Trusted` (rw), `Blocked` (rw), `LegacyPairing`, `RSSI`, `Connected`, `UUIDs`, `Modalias`, `Adapter`, `ServicesResolved` (connected Classic HID keyboard node `dev_D1_XX_XX_XX_XX_72` exposes only `org.bluez.Device1` plus standard D-Bus interfaces; no `MediaControl1` declared — not generalized to A2DP audio devices) ([evidence](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md)) |

### Verified Connected Keyboard Snapshots (Empirical Reference)
Measured via `GetManagedObjects()` while each keyboard was paired and connected. BLE typing was verified on 2026-12-13; Classic typing was verified separately on 2026-12-19. The Classic D-Bus/config snapshots are preserved in [this log](logs/2026-12-20_kobo-bluetooth-cli-log-cleaned.md).

| Property | BLE HID (HOGP) — `WriterDeck KB` | Classic BR/EDR HID — `MOBO K2TF83J` |
| :--- | :--- | :--- |
| Object path | `/org/bluez/hci0/dev_5A_XX_XX_XX_XX_D8` | `/org/bluez/hci0/dev_D1_XX_XX_XX_XX_72` |
| `bt_config.conf` `DevType` / `Name` | BLE (`WriterDeck KB`) | `DevType = 1` (BR/EDR), `Name = MOBO K2TF83J` |
| D-Bus `Name` | `"WriterDeck KB"` | `""` *(EMPTY on D-Bus despite `bt_config.conf` having it)* |
| D-Bus `Alias` | `""` | `""` |
| `Class` | `1280` (`0x0500`, Peripheral / Uncategorized) | `9536` (`0x2540`, Limited Disc. + Peripheral + Keyboard) |
| `Appearance` | `0` | `0` |
| `Icon` | `""` | `"input-keyboard"` |
| `Paired` / `Trusted` / `Connected` | `true` / `true` / `true` | `true` / `true` / `true` |
| `ServicesResolved` | `false` *(observed while typing)* | `true` *(observed after SDP completed)* |
| `UUIDs` | `[]` *(observed while typing)* | `["00001124-0000-1000-8000-00805f9b34fb", "DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF"]` |
| `RSSI` | `-50` | `-15` / `-1` |

*(Note: Classic on-device `bt_config.conf` showed `LinkKeyType = 4` (maintainer-confirmed; omitted from the archived log during redaction) and `PinLength = 0`; D-Bus showed `LegacyPairing = false`. These values are consistent with unauthenticated P-192 SSP, including Just Works, but the archived transcript does not capture the association-model exchange. `Service = 00001124-... 00000000-...`; the corresponding null service entry appears on D-Bus as `"DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF"`.)*

RSSI values are raw, unreliable hints: do not assume that they are negative or calibrated. Nearby unpaired devices in the archived log include a raw `RSSI = 17` and `Class = 7936` (`0x1F00`) (their transport is not recorded in that log); the maintainer separately verified BLE devices with `Class = 0x1F00` before this log was archived ([evidence](logs/2026-12-20_kobo-bluetooth-cli-log-cleaned.md)). A later connected Classic snapshot on 2026-12-21 likewise reported raw `RSSI = 0` ([evidence](logs/2026-12-21_ssh-classic-hid-keyboard_connected-snapshot.md)).

### Critical D-Bus Pitfalls (Mandatory Mitigations)
1. **Adapter mislabeled in `GetManagedObjects` & GATT child paths:**  
   `GetManagedObjects()` returns `/org/bluez/hci0` with interface key `"org.bluez.Device1"` (even though introspecting `/org/bluez/hci0` directly exposes `org.bluez.Adapter1`), and remote devices may also carry nested GATT object paths (e.g., `.../service0001`).  
   **Fix:** Always filter remote devices strictly by object path prefix `/org/bluez/hci0/dev_` **with no subsequent `/`**. Never treat `/org/bluez/hci0` or GATT subpaths as connectable devices.
2. **`UUIDs` is transport- and state-dependent & `ConnectProfile` declared in introspection but unsupported at runtime:**
   - **BLE HID (HOGP):** On `WriterDeck KB`, `Device1.UUIDs` remained `[]` without `00001812` even while typing.
   - **Classic BR/EDR HID:** On `MOBO K2TF83J`, SDP completion populated `00001124-0000-1000-8000-00805f9b34fb`; the corresponding null `00000000-...` service entry appeared as the bogus sentinel `"DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF"`. `UUIDs` may still be `[]` transiently before SDP completes.
   - `Device1.ConnectProfile(uuid)` is declared in introspection but unsupported at runtime.
   **Fix:** Never *require* `UUIDs` to contain `00001812`/`00001124` (use `00001124` / `Icon == "input-keyboard"` only as optional hints, and ignore `DEADBEEF-...`). Identify candidates via `Paired == true` and connect via `Device1.Connect()`. Use `(class & 0x1F00) == 0x0500` only as a positive hint, never as a hard reject: `Class == 0` and `Class == 0x1F00` also occur (observed on nearby devices in the archived log and on maintainer-verified BLE devices).
3. **`ServicesResolved` is transport- and state-dependent:**
   On `WriterDeck KB` BLE HOGP it remained `false` while typing; on `MOBO K2TF83J` Classic HID it became `true` after SDP, while Classic first pairing can leave it `false` transiently.
   **Fix:** Never block unified reconnection state machines or `evdev` scanning on `ServicesResolved == true`. Treat `Connected == true` plus a live corresponding `uhid`/`evdev` keyboard node (`/dev/input/event3+`) as the universal operational readiness signal.
4. **Remote `Device1.Alias` can be empty, Classic `Device1.Name` can stay empty despite persisted config, and BLE RPA address switching:**
   The observed remote `Device1.Alias` values were empty; this does not apply to local `Adapter1.Alias`, which can contain Kobo's own non-empty adapter name. In both captured paired/connected snapshots of `MOBO K2TF83J`, `mtkbtd` exposed `Device1.Name = ""` even though `/data/misc/bluedroid/bt_config.conf` persisted `Name = MOBO K2TF83J`. The transcript does not establish whether `Pair()` clears `Name` or whether it is never backfilled, nor Nickel's exact UI data path; it strongly explains Nickel's observed raw-MAC fallback. BLE devices may also switch from an RPA to an Identity Address post-pair.
   **Fix:** Resolve display labels in order: non-empty D-Bus `Alias` -> non-empty D-Bus `Name` -> app cached known `Name` -> **read-only fallback lookup of `Name` under the exact case-insensitive MAC-matching `[lowercase_mac]` section in `/data/misc/bluedroid/bt_config.conf`** -> `Address`. Tolerate missing or malformed config and treat the fallback name as potentially stale; never log or expose `LinkKey` / `LE_LOCAL_KEY_*` values. Reconcile post-pair MAC changes against newly paired devices without guessing RPA/identity mappings from unrelated config sections.
5. **`Trusted = true` required before `Pair()` / `Connect()`:**  
   MTK Bluedroid requires `Device1.Trusted` to be set to `true` **before** invoking `Device1.Pair()` or `Device1.Connect()`.
6. **Pairing Agent ownership, path & capability hard limits:**  
   `com.kobo.bluetooth.Agent` is owned by `nickel` during normal operation.
   - Never call it synchronously from a NickelMenu `cmd_output` script (blocks `nickel` main thread -> D-Bus deadlock).
   - When `nickel` is terminated, the foreground app must claim `com.kobo.bluetooth.Agent`, export object path **`/com/kobo/bluetooth/Agent`** (capital `A`) implementing both `org.bluez.Agent1` and `com.kobo.bluetooth.BroadcastAgent1`, and register via `/org/bluez` (`org.bluez.AgentManager1` and `com.kobo.bluetooth.BroadcastAgentManager1`).
   - **`RegisterAgent` capability hard limit:** MTK Bluedroid **only accepts `"DisplayYesNo"`** via `org.bluez.AgentManager1.RegisterAgent` (the five-capability `dbus-send` probe covered `org.bluez.AgentManager1.RegisterAgent`/`UnregisterAgent` only; `BroadcastAgentManager1.RegisterAgent` was not probed with the five capabilities). All other standard BlueZ capabilities (`DisplayOnly`, `KeyboardOnly`, `NoInputNoOutput`, `KeyboardDisplay`) fail with `org.bluez.Error.InvalidArguments: capability not supported` (verified on-device via `dbus-send` ([evidence](logs/2026-12-20_ssh-bluetooth-agent-capabilities.md))); `org.bluez.AgentManager1.UnregisterAgent` returns success even when the object path was never registered.
   - **Broadcast Agent handshake:** During pairing, `BroadcastAgentManager1` declares and emits only `RequestConfirmation(o, u)` and `DisplayPinCode(o, s)` (no `DisplayPasskey` or `Cancel` signal) ([evidence](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md)), and waits for the corresponding `com.kobo.bluetooth.BroadcastAgent1` reply signal — `RequestConfirmed(o device, b accepted)` or `DisplayedPinCode(o device, b accepted)` — to wake Bluedroid and complete pairing.
7. **[HARDWARE] Classic BT HID `uhid` `uniq` can be a reversed BD_ADDR:** Measured on Kobo Clara BW with Classic BT HID keyboard `MOBO K2TF83J` (`Class=9536 = 0x2540`): D-Bus reported `Address="D1:XX:XX:XX:XX:72"`, while its kernel `uhid` sysfs node reported `uniq="72:XX:XX:XX:XX:D1"` (6-byte reversal / Little-Endian BD_ADDR) and no `phys` value. ([evidence](logs/2026-12-21_ssh-classic-hid-keyboard_connected-snapshot.md))
   **Fix:** `keyboard_match.rs` must accept either forward or reversed BD_ADDR identity. Reversed matching stays fail-closed when another connected device owns that reversed value as its forward MAC; conflicting per-node identity fields remain invalid.
8. **[HARDWARE] Classic BT HID first pairing can leave a transient ACL without HID:** Measured on Kobo Clara BW with `MOBO K2TF83J` (`Class=0x2540`): after `Device1.Pair()` returned OK, Bluedroid briefly kept or immediately entered `Connected=true` while `ServicesResolved=false` and `UUIDs=[]` for background SDP. An immediate `Device1.Connect()` returned `AlreadyConnected` but created no HID `/dev/uhid` node.
   **Fix:** Preserve the initial live-HID wait so background SDP can finish. If no corresponding keyboard appears, no other live `uhid` keyboard is present, and the operation was not cancelled, issue `Device1.Disconnect()`, wait for `Connected=false`, then retry `Device1.Connect()` at most once. Never substitute a wait for `ServicesResolved == true`.

---

## 3. Input / `evdev` & Virtual Input Nodes

- **Available directories:** `/dev/input/event*` and `/dev/input/by-path/`.  
  **`/dev/input/by-id` does NOT exist.** ([evidence](logs/2026-12-21_ssh-kernelconfig-power-input-review.md))
- **Fixed built-in input devices:**
  - `/dev/input/event0` (`gpio-keys`, `platform-ntx_event0-event`): Sleep cover / Hall sensor
  - `/dev/input/event1` (`cyttsp5_mt`, `platform-2-0024-event`): Capacitive touchscreen
  - `/dev/input/event2` (`bd71828-pwrkey`, `platform-bd71828-pwrkey.6.auto-event`): Power button ([evidence](logs/2026-12-21_probe-hw_display-frontlight-battery-input.md)) ([evidence](logs/2026-12-21_ssh-kernelconfig-power-input-review.md))
- **External Bluetooth HID keyboards (verified via `dmesg`):**
  - Created dynamically by Bluedroid via `/dev/uhid` and bound to `hid-generic` (`BUS_BLUETOOTH` = `0x0005`):
    - `input: WriterDeck KB as /devices/virtual/misc/uhid/0005:1D6B:0101.0001/input/input3`
    - `hid-generic 0005:1D6B:0101.0001: input,hidraw0: BLUETOOTH HID v1.11 Keyboard [WriterDeck KB]`
  - Appears at `/dev/input/event3+` (and dynamically spawns `/dev/hidraw0`). ([evidence](logs/2026-12-21_ssh-classic-hid-keyboard_connected-snapshot.md))
  - Detect dynamically by `EV_KEY` keyboard capabilities (not hardcoded event numbers or `by-id`), and handle node teardown/recreation across disconnects and sleep/wake cycles.
  - **Missing or stale `/dev/input/eventN` nodes:** After hotplug or sleep/wake, `/dev/input/eventN` may be missing from `/dev/input/` or retain a stale char-device `st_rdev` (major:minor) that no longer matches `/sys/class/input/eventN/dev`. Verify `st_rdev` against sysfs and recreate the node via `mknod` when missing or mismatched. Root cause: the active `/dev` is a `tmpfs` mounted over `devtmpfs`, so kernel `devtmpfs` does not create/refresh nodes at the visible paths; although userspace runs `/sbin/udevd -d` (`/proc/sys/kernel/hotplug` is empty), nodes can still be missing or have a mismatched `st_rdev` after hotplug or suspend-resume, so comparing against `/sys/class/input/eventN/dev` and recreating via `mknod` when needed remains mandatory (see §1) ([evidence](logs/2026-12-20_ssh-native-system_platform.md)) ([evidence](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md)).
- **Virtual input devices:** `/dev/uhid` and `/dev/uinput` are present (`0660 root:root`). `/dev/hidraw*` only appears while a HID device is attached. ([evidence](logs/2026-12-21_ssh-kernelconfig-power-input-review.md))

---

## 4. Display, Frontlight, Power & Suspend

- **Framebuffer:** `/sys/class/graphics/fb0` -> `14000000.hwtcon` (MediaTek hardware e-ink TCON) ([evidence](logs/2026-12-21_probe-hw_display-frontlight-battery-input.md)).
  Physical-device probe (Kobo Clara BW, ARMv7 32-bit):
  - `finfo`: `id="hwtcon"`, `smem_len=6243328`, `type=0`, `visual=2`, `line_length=4288`.
  - `vinfo`: `xres=1072`, `yres=1448`, virtual resolution `1072x1448`, offsets `(0,0)`,
    `bits_per_pixel=32`, `grayscale=0`, `rotate=3`.
  - Pixel channels are 32-bit RGBA in framebuffer bitfield order:
    `red=(0,8,0)`, `green=(8,8,0)`, `blue=(16,8,0)`, `transp=(24,8,0)`.
  - MTK `hwtcon` UAPI: `hwtcon_rect` is 16 bytes with fields
    `top@0`, `left@4`, `width@8`, `height@12`; `hwtcon_update_marker_data` is 8 bytes
    (`update_marker@0`, `collision_test@4`); `hwtcon_update_data` is 36 bytes
    (`update_region@0`, `waveform_mode@16`, `update_mode@20`, `update_marker@24`,
    `flags@28`, `dither_mode@32`).
  - Relevant ioctls: `FBIOGET_VSCREENINFO=0x4600`, `FBIOGET_FSCREENINFO=0x4602`,
    `HWTCON_SEND_UPDATE=0x4024462e`,
    `HWTCON_WAIT_FOR_UPDATE_SUBMISSION=0x40044637`,
    `HWTCON_WAIT_FOR_UPDATE_COMPLETE=0xc008462f`.
    Waveforms: `DU=1`, `GC16=2`, `GL16=3`, `GLR16=4`, `A2=6`, `AUTO=0x101`;
    update modes are partial `0` and full `1`. Passthrough updates use `flags=0`,
    `dither_mode=0`.
- **Frontlight & Warmth (direct sysfs control, independent of `nickel`):**
  - `/sys/class/backlight/lm3630a_led/brightness` (`0..100`) — verified master frontlight level (matches native UI `0..100%` slider) and master off gate (`0` turns off frontlight).
  - `/sys/class/backlight/lm3630a_leda/brightness` (`0..255`) — **cool/white LED channel** (active alone at native warmth `0`; observed native max `251` at 100% brightness).
  - `/sys/class/backlight/lm3630a_ledb/brightness` (`0..255`) — **warm/amber LED channel** (active alone at native warmth `10`; observed native max `254` at 100% brightness).
  - Ignore `/sys/class/backlight/mxc_msp430.0/brightness` and `leds/lcd-backlight`; they stay at `0` on this board ([evidence](logs/2026-12-21_ssh-kernelconfig-power-input-review.md)).
  - **Verified Warmth Architecture (no single `color` sysfs node):** Warmth is controlled by dual-channel mixing of `lm3630a_leda` (cool white) and `lm3630a_ledb` (warm amber), not a standalone `color` attribute.
  - **Mandatory Current Safety Guardrail (NEVER drive both channels to `255`):** LM3630A uses an **exponential current curve** ($k \approx 36.0$ steps per $e$-fold, ~25 steps per halving). Native `nickel` keeps total LED current near the 100% single-channel budget; at 100% brightness and 50/50 warmth (step 5/10), native writes `leda = 226`, `ledb = 228`. The firmware caps `leda` at `251` and `ledb` at `254`; the computed combined relative current must stay `<= 1.08`.
  - **Brightness baselines:** Pure-white (`A0`) / pure-warm (`B0`) anchors are `(48,54)` at 1%, `(130,131)` at 10%, `(178,180)` at 30%, `(202,205)` at 50%, `(221,224)` at 70%, and `(251,254)` at 100%. For values between anchors, interpolate each channel baseline linearly against `ln(brightness_pct)`; e.g. 11% gives `A0 ≈ 134.16`, rounded to the empirically verified master-write result `134`.
  - **Empirical Mixing Formula:** Given pure-white baseline `A0` and pure-warm baseline `B0` for a target brightness level, and normalized warmth `t` in `[0.0, 1.0]` (`0.0` = coolest white, `1.0` = warmest amber):
    - `leda = 0` if `t == 1.0`, else `round(A0 + 36.0 * ln(1.0 - t))` (clamped to `0..A0`)
    - `ledb = 0` if `t == 0.0`, else `round(B0 + 36.0 * ln(t))` (clamped to `0..B0`)
  - **Empirical Native Reference Matrix (`lm3630a_led` vs. `leda` / `ledb` across native warmth steps `0..10`):**

    | `lm3630a_led` (%) | Warmth `0` (White) | Warmth `1` | Warmth `3` | Warmth `5` (50/50) | Warmth `7` | Warmth `10` (Amber) |
    | :--- | :---: | :---: | :---: | :---: | :---: | :---: |
    | **1%** | `48` / `0` | `44` / `1` | `31` / `1` | `12` / `19` | `2` / `38` | `0` / `54` |
    | **10%** | `130` / `0` | `126` / `47` | `117` / `90` | `106` / `108` | `87` / `119` | `0` / `131` |
    | **30%** | `178` / `0` | `175` / `106` | `170` / `143` | `159` / `160` | `142` / `172` | `0` / `180` |
    | **50%** | `202` / `0` | `198` / `128` | `189` / `165` | `177` / `179` | `164` / `192` | `0` / `205` |
    | **70%** | `221` / `0` | `218` / `146` | `209` / `180` | `196` / `198` | `177` / `211` | `0` / `224` |
    | **100%** | `251` / `0` | `247` / `173` | `238` / `210` | `226` / `228` | `208` / `241` | `0` / `254` |
  - **Power-Off Register Retention Quirk:** Setting `lm3630a_led = 0` cuts the frontlight but `lm3630a_leda` / `lm3630a_ledb` retain their previous raw values (observed both `led=0, a=177, b=153` and `led=0, a=0, b=131`). Always turn off in this order: `leda=0` -> `ledb=0` -> `led=0`.
  - **Verified Direct-Write Ordering (`fl_probe.log`, on-device):**
    1. Writing a nonzero `lm3630a_led/brightness` overwrites `leda` with the corresponding pure-white value and sets `ledb=0` (`led=10 -> a=130,b=0`; writing `led=11` after setting `a=106,b=108` produces `a=134,b=0`).
    2. Writing nonzero `leda` or `ledb` alone lights the display even while `led=0` (observed `led=0,a=0,b=131` produced visible warm light).
    3. Writing `led=0` switches the light off but does not clear channel registers. Therefore, for a changed nonzero master level, write `led` first and immediately restore the intended `leda` then `ledb`; when changing warmth without changing brightness, write only the channels to avoid a white flash. At 0% brightness, warmth changes update software state only and must not write nonzero channel values.
  - **Post-Suspend I2C PM Resume Delay:** After waking from `/sys/power/state`, the MTK I2C LED driver needs ~150 ms to finish PM resume. Writing frontlight registers too early can read back mismatched values; wait ~150 ms before restoring and verify/retry once on readback mismatch.
- **Battery & AC Supply:**
  - Battery: `/sys/class/power_supply/bd71827_bat/` (`status`, `capacity`, `voltage_now`, `current_now`, `online`) ([evidence](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md)) ([evidence](logs/2026-12-21_ssh-kernelconfig-power-input-review.md)). Observed 2026-12-21: discharging `status=Discharging`, `capacity=91`, `voltage_now=4061900` µV, `current_now=-73094` µA; charging `status=Charging`, `voltage_now=4116000` µV, `current_now=383136` µA — the `current_now` sign flips with charge direction.
  - Mains/USB: `/sys/class/power_supply/bd71827_ac/` (`online`, `voltage_now`; no `present`/`status`/`capacity`/`current_now` nodes) ([evidence](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md)) ([evidence](logs/2026-12-21_ssh-kernelconfig-power-input-review.md)) — both `bd71827_bat` and `bd71827_ac` sit under the `bd71827` PMIC at `i2c-1/1-004b`. Observed 2026-12-21: unplugged `online=0`, `voltage_now=10000` µV; plugged `online=2`, `voltage_now=4795000` µV.
- **Suspend:**
  - `/sys/power/state` supports: `freeze`, `mem` ([evidence](logs/2026-12-21_ssh-kernelconfig-power-input-review.md))
  - `/sys/power/mem_sleep` does **not** exist on this kernel. ([evidence](logs/2026-12-21_ssh-kernelconfig-power-input-review.md))

---

## 5. USB OTG / Wired Keyboard — Explicitly Unsupported (Non-Goal)

- **Observed kernel/DT state:** Although `CONFIG_USB_HID=y`, `CONFIG_USB_XHCI_HCD=y`, `CONFIG_USB_XHCI_MTK=y`, `CONFIG_USB_MTU3_DUAL_ROLE=y`, and DT `usb@11211000` (`dr_mode = "otg"`, `compatible = "mediatek,mtu3"`) exist ([evidence](logs/2026-12-21_ssh-kernelconfig-power-input-review.md)):
  - `/proc/device-tree/extcon_iddig` (`linux,extcon-usb-gpio`) defines **no `id-gpio` or `vbus-gpio`**, so `extcon0` stays permanently `USB_HOST=0` (observed `extcon0` state: `USB=0`, `USB_HOST=0`) ([evidence](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md)).
  - No USB Type-C role controller exists (`/sys/class/typec` absent ([evidence](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md)), `max20342` absent).
  - `CONFIG_USB_MTU3_DEBUG` is disabled; no debugfs/sysfs software role-switch knob exists. ([evidence](logs/2026-12-21_ssh-kernelconfig-power-input-review.md))
- **Engineering decision:** Do not spend effort on USB OTG host mode or wired USB keyboards on stock kernel/DTB. All keyboard support targets Bluetooth HID (`com.kobo.mtk.bluedroid` + `uhid` + `evdev`).

---

## 6. Runtime & Integration Guardrails

- **NickelMenu `cmd_output` timeout:** Value is in **milliseconds** (max ~9500 ms) and blocks `nickel`'s UI thread while running. Use `cmd_spawn` for long-running launchers like `momoji`. Momoji's launch chain uses `cmd_output` only for the short, read-only `--check-assets` preflight and the immediately-returning failure-help command, then `chain_success :cmd_spawn` for the actual launcher. Preflight must not call Nickel-owned D-Bus agents, open fbdev, change Wi-Fi, stop Nickel, write user data, or enter the rebooting launcher trap; failure therefore leaves the native system running.
- **Tmpfs & FAT32 write hygiene:** Never write logs or state to `/var/log` or `/var/lib` (both are 16 KB `tmpfs`; see §1). Keep runtime temporary files and active logs under `/tmp` (~219 MB `tmpfs`). For persistent writes on `/mnt/onboard` (`vfat`), write to a `.tmp` file, call `fsync()` on the file, `rename()` over the target, tolerate `EINVAL` / `EOPNOTSUPP` if syncing the parent directory (FAT32 does not support directory `fsync()`), and run `sync` before exiting or entering USB mass storage mode to prevent host/device cache desync.
