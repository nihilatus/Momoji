# Kobo Clara BW Hardware & OS Ground-Truth Spec

> **Status:** Verified on Kobo Clara BW `N365`, FW `4.46.23852`. Raw
> evidence is archived in [`logs/`](logs/README.md), whose index maps each
> capture to the SSOT section it supports; this file keeps only the distilled
> facts and decisions below. On-device acceptance is a separate maintainer
> gate: [acceptance matrix](kobo-clara-bw-acceptance-matrix.md) (procedure,
> not spec); host verification does not substitute for it.

> **Rule for AI Agents:** Treat this file as read-only empirical ground truth.
> Do not override these paths, D-Bus behaviors, or kernel limitations with
> generic Linux/BlueZ assumptions.

---

## 1. Platform, OS & Filesystem

- **Kernel / Firmware:** `Linux 4.9.77 #1 SMP PREEMPT armv7l`,
  Kobo Firmware `4.46.23852`.
- **Kernel API ceiling:** 4.9 predates `statx`, `clone3`, `openat2`, and
  `io_uring` — do not rely on post-4.9 syscalls/APIs; they compile on the
  host but fail on device.
- **SoC / CPU:** **STRICTLY 1 CORE (no true parallelism)** — MediaTek MT8110,
  32-bit ARMv7 (Cortex-A53, NEON/VFPv4). `SMP` in `uname -a` is a build flag
  only.
- **Memory:** ~304 MiB available idle, **no swap**.
- **Mounts & constraints:**
  - `/mnt/onboard` (`/dev/mmcblk0p12`): `vfat` (FAT32), ~12.5 GB — no per-file
    POSIX permission bits; the driver synthesizes modes from mount options
    (`fmask=0022,dmask=0022`, appears `0755`; no `noexec`). Do not rely on
    per-file `+x`/shebang: launch scripts explicitly via `/bin/sh <path>`,
    strictly Unix `LF` endings. **No directory `fsync()`** (`sync_all()` on a
    directory fd returns `EINVAL`/`EOPNOTSUPP`).
  - `/tmp`: `tmpfs`, ~219 MB — temporary files, runtime logs, staging.
  - `/var/lib` and `/var/log`: `tmpfs`, **16 KB each — DO NOT write state or
    logs here**.
  - `/dev`: `tmpfs` mounted **over** `devtmpfs`, so visible nodes depend on
    userspace `/sbin/udevd -d` rather than the kernel; nodes can still be
    missing or stale after hotplug/suspend-resume (see §3).

*Evidence: [platform](logs/2026-12-20_ssh-native-system_platform.md),
[WMT/PMIC review](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md).*

---

## 2. Bluetooth Architecture (MTK Bluedroid over System D-Bus)

### Kernel & daemon stack

- **No kernel Bluetooth:** `# CONFIG_BT is not set` — no Linux BlueZ stack,
  no `hci` kernel sockets.
- **Modules:** out-of-tree MTK combo drivers (`wmt_drv`, `wmt_cdev_bt`,
  `wmt_chrdev_wifi`, `wlan_drv_gen4m`); Wi-Fi and BT toggle independently
  inside WMT.
- **Virtual HID:** `CONFIG_UHID=y` (`/dev/uhid`), `CONFIG_HID_GENERIC=y`.
- **Headless daemons (survive killing `nickel`):** `/bin/dbus-daemon --system`,
  `/usr/bin/wmt_launcher -p /lib/firmware`, kernel threads `[mtk_wmtd]` /
  `[mtk_wmtd_worker]`, `/usr/local/Kobo/mtkbtd-launcher.sh` (one-shot
  foreground; tree is PID 1 → `sh` → `mtkbtd` → `btservice`), and
  `/usr/bin/btservice` (child of `mtkbtd`, not a sibling).
- **Nickel Bluetooth Off does not terminate the BT daemons:** within one boot,
  toggling Bluetooth off→on→off left `wmt_launcher`, `mtkbtd-launcher.sh`,
  `mtkbtd`, and `btservice` PIDs unchanged, and Classic pairing spawned no new
  process. `btservice` threads follow adapter state (11 off → 18
  on/discovering → 19 connected → 11 off); `mtkbtd` stays at 3. Nickel turns
  discovery on with power (`Discovering=true` immediately at `Powered=true`;
  no Powered-only steady state captured). In 3-second steady windows
  `btservice` `utime+stime` delta is 0 (connected idle +1); bursts appear only
  in transition windows. Tick values are recorded unconverted (Hz unobtained
  on device).
- **Launcher & D-Bus activation converge on one entry point:**
  `mtkbtd-launcher.sh` is two lines with no loop, watchdog, or respawn; the
  system service `com.kobo.mtk.bluedroid`
  (`Exec=/usr/local/Kobo/mtkbtd-launcher.sh`, `User=root`) activates the same
  script, and `mtkbtd` (not `btservice`) owns the bus name. Killing `mtkbtd`
  therefore also ends the launcher `sh`; no script-level respawn races
  `stop_mtk_processes`. Whether `mtkbtd` internally respawns `btservice` was
  not tested.
- **Config & state:** `/etc/bluetooth/` (`bt_stack.conf`, `bt_did.conf`,
  `main.conf`); persistent Bluedroid state in `/data/misc/bluedroid`
  (`bt_config.conf`, `bt_config.bak`; created on first Bluetooth enable).
- **Cold-boot WMT:** if neither Wi-Fi nor Bluetooth has been enabled since
  boot, `/dev/stpbt` does not exist. Bring-up follows Nickel's `MTK.cpp`
  sequence (`insmod wmt_drv.ko`, `wmt_loader`, `wmt_launcher`, WMT handshake,
  brief `/dev/wmtWifi` write `1` then `0` so Wi-Fi stays off); the executable
  sequence and its guards live in `bluetooth/mtk/radio.rs`.
- **Stale daemon quirk:** if `mtkbtd` crashes while `btservice` remains
  (orphaned to PID 1, since `btservice` is `mtkbtd`'s child and does not own
  the bus name), `BluedroidManager1.On()` and `Adapter1.Powered = true` can
  return success while `Powered` stays `false`. Stopping both daemons lets
  D-Bus activation launch a clean instance.

### System D-Bus API (used subset)

Bus: system bus. Destination: `com.kobo.mtk.bluedroid` (NOT `org.bluez`).

| Object path | Interface | Methods / signals / key properties |
| :--- | :--- | :--- |
| `/` | `com.kobo.bluetooth.BluedroidManager1` | `On()`, `Off()`; prop `LimitedInquiry` (rw) |
| `/` | `org.freedesktop.DBus.ObjectManager` | `GetManagedObjects()`; signals `InterfacesAdded`/`InterfacesRemoved` |
| `/org/bluez` | `org.bluez.AgentManager1` | `RegisterAgent(o,s)`, `UnregisterAgent(o)`, `RequestDefaultAgent(o)` |
| `/org/bluez` | `com.kobo.bluetooth.BroadcastAgentManager1` | `RegisterAgent(o,s)`, `UnregisterAgent(o)`; signals `DisplayPinCode(o,s)`, `RequestConfirmation(o,u)` — no `DisplayPasskey`/`Cancel` |
| `/org/bluez/hci0` | `org.bluez.Adapter1` | `StartDiscovery()`, `StopDiscovery()`, `SetDiscoveryFilter(a{sv})`, `GetDiscoveryFilters()`, `RemoveDevice(o)`; props incl. `Address`, `Name`/`Alias` (rw), `Powered` (rw), `Discoverable`/`Pairable` (rw), `Discovering` |
| `/org/bluez/hci0/dev_XX_…` | `org.bluez.Device1` | `Connect()`, `Disconnect()`, `Pair()`, `CancelPairing()`, `DisconnectProfile(s)`; `ConnectProfile(s)` is declared but unsupported at runtime. Props incl. `Address`, `Name`, `Alias` (rw), `Class`, `Paired`, `Trusted` (rw), `Connected`, `UUIDs`, `RSSI`, `ServicesResolved`, `LegacyPairing` |

No `ProfileManager1` on `/org/bluez` and no `GattManager1` /
`LEAdvertisingManager1` on `/org/bluez/hci0` are declared; `Media1` is
declared there but unused by Momoji. Full introspection transcripts are in
the evidence logs.

Both transports were verified with a typing keyboard — BLE HID (`WriterDeck
KB`, HOGP) and Classic BR/EDR HID (`MOBO K2TF83J`). Full connected snapshots
are archived in the [CLI log](logs/2026-12-20_kobo-bluetooth-cli-log-cleaned.md)
and the [Classic snapshot](logs/2026-12-21_ssh-classic-hid-keyboard_connected-snapshot.md);
only the decision-relevant divergences are distilled below.

### Critical D-Bus pitfalls

Code-side handling for these pitfalls lives in
[`momoji/src/bluetooth/AGENTS.md`](../../momoji/src/bluetooth/AGENTS.md);
this list records the device behavior each rule depends on.

1. **Adapter mislabeled & GATT child paths:** `GetManagedObjects()` returns
   `/org/bluez/hci0` keyed as `org.bluez.Device1`, and remote devices may
   carry nested GATT subpaths. Filter devices strictly by path prefix
   `/org/bluez/hci0/dev_` with no subsequent `/`.
2. **`UUIDs` is transport/state-dependent; `ConnectProfile` unsupported:**
   BLE HID kept `UUIDs=[]` (no `00001812`) while typing; Classic HID gained
   `00001124` (HIDP) only after SDP, and its null `00000000-…` service entry
   appears as the sentinel `DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF` (`UUIDs`
   can still be transiently `[]`). Never require a HID UUID; `00001124` /
   `Icon == "input-keyboard"` / `(Class & 0x1F00) == 0x0500` are optional
   hints only, never hard rejects (`Class == 0` and `0x1F00` also occur).
   Connect via `Device1.Connect()` on `Paired == true` candidates.
   `RSSI` is a raw, uncalibrated hint (observed non-negative); never assume
   negative or calibrated values.
3. **`ServicesResolved` is transport/state-dependent:** `false` throughout
   BLE HOGP typing; `true` on Classic only after SDP, transiently `false` on
   first Classic pairing. Never wait on it; readiness is `Connected == true`
   plus a live corresponding `uhid`/`evdev` node.
4. **Empty remote names & BLE RPA switching:** observed remote
   `Device1.Alias` values are empty (local `Adapter1.Alias` is unaffected),
   and Classic `Device1.Name` is state-dependent: empty in the archived
   connected snapshot, but backfilled from `bt_config.conf` in disconnected
   post-boot snapshots — what clears it (`Pair()` vs connect) is not
   established. Nickel's stored-device list shows the persisted name while
   its available-device list shows the raw MAC. BLE
   devices may switch RPA → Identity Address after pairing. Display-label
   resolution (incl. the read-only `bt_config.conf` fallback under the exact
   case-insensitive `[lowercase_mac]` section; never log key material) is
   fixed in the bluetooth module guidelines. The archived Classic sample
   also persisted `LinkKeyType = 4` and `PinLength = 0` there
   (maintainer-confirmed on device; redacted from the archived log), with
   D-Bus `LegacyPairing = false`; the association model was not captured
   and must not be generalized.
5. **`Trusted` is not a `Connect()` gate for bonded devices:** a
   Momoji-paired Classic keyboard manual-connected from Nickel and typed
   with `Device1.Trusted = false` (read `false` before UI disconnect and
   after reconnect), auto-connected on boot with `Trusted = false`, and kept
   typing when `Trusted` was toggled mid-session. `Trusted` persistence
   differs by pairing creator (Nickel-paired bond reads `true` after reboot;
   Momoji-paired bond reads `false`; no Trusted field exists in the bond
   section), but does not gate Connect. Whether setting it before initial
   `Pair()` matters was not isolated — Momoji keeps the pre-Pair Set
   (harmless). An earlier one-off report that a Momoji-paired keyboard failed
   a Nickel connect attempt did not reproduce (bond storage identical to a
   Nickel-paired bond: Classic-only fields, `LinkKeyType = 4`,
   `PinLength = 0`); treat it as non-reproducible unless captured with the
   D-Bus error.
6. **Pairing Agent ownership & capability limits:** `com.kobo.bluetooth.Agent`
   is owned by `nickel` normally — never call it synchronously from a
   NickelMenu `cmd_output` script (D-Bus deadlock). When `nickel` is
   terminated the foreground app must claim it, export `/com/kobo/bluetooth/Agent`
   (capital `A`) implementing `org.bluez.Agent1` +
   `com.kobo.bluetooth.BroadcastAgent1`, and register via both managers on
   `/org/bluez`. Capability hard limit: `AgentManager1.RegisterAgent` accepts
   **only `"DisplayYesNo"`** (all other standard capabilities fail with
   `org.bluez.Error.InvalidArguments`; the five-capability probe covered
   `AgentManager1` only — `BroadcastAgentManager1.RegisterAgent` was not
   probed), and `UnregisterAgent` succeeds even for never-registered paths.
   Broadcast handshake: the manager emits only `RequestConfirmation` /
   `DisplayPinCode`; pairing completes when the agent replies with
   `RequestConfirmed(o,b)` / `DisplayedPinCode(o,b)` on `BroadcastAgent1`.
7. **[HARDWARE] Classic HID `uhid` `uniq` may be a reversed BD_ADDR:** the
   Classic keyboard's sysfs `uniq` was the 6-byte reversal of its D-Bus
   `Address`, with no `phys`. Matching must accept forward or reversed
   identity, fail-closed when another device owns the reversed value.
8. **[HARDWARE] Classic first pairing can leave a transient ACL without HID:**
   after `Pair()` returns OK, `Connected=true` with `ServicesResolved=false`
   and `UUIDs=[]` while SDP runs in the background; an immediate `Connect()`
   returns `AlreadyConnected` but creates no HID node. Preserve the live-HID
   wait; if no keyboard appears (and no other live `uhid` keyboard exists,
   operation not cancelled), `Disconnect()`, wait for `Connected=false`,
   then retry `Connect()` at most once.

*Evidence: [CLI log](logs/2026-12-20_kobo-bluetooth-cli-log-cleaned.md),
[agent capabilities](logs/2026-12-20_ssh-bluetooth-agent-capabilities.md),
[D-Bus introspection](logs/2026-12-20_ssh-bluetooth-dbus-introspection.md),
[full interface review](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md),
[Classic snapshot](logs/2026-12-21_ssh-classic-hid-keyboard_connected-snapshot.md),
[kernel config](logs/2026-12-21_ssh-kernelconfig-power-input-review.md),
[daemon lifecycle across power toggle](logs/2026-12-21_root-shell_btservice-daemon-lifecycle-across-power-toggle.md),
[launcher process tree & activation](logs/2026-12-21_root-shell_mtkbtd-launcher-process-tree-and-dbus-activation.md),
[bond storage A/B & Trusted reconnect](logs/2026-12-21_root-shell_bt-bond-storage-ab-and-trusted-reconnect-test.md).*

---

## 3. Input / `evdev` & Virtual Input Nodes

- `/dev/input/event*` and `/dev/input/by-path/` exist; **`/dev/input/by-id`
  does NOT exist**.
- Fixed built-in devices: `event0` (`gpio-keys`, sleep cover/Hall sensor),
  `event1` (`cyttsp5_mt`, capacitive touchscreen, `ABS_X 0..1447` /
  `ABS_Y 0..1071` — axes swapped vs the 1072×1448 panel, auto-calibrated
  in `input/discovery.rs`), `event2` (`bd71828-pwrkey`, power button).
- Bluetooth HID keyboards are created via `/dev/uhid`, bound to `hid-generic`
  (`BUS_BLUETOOTH = 0x0005`), appearing dynamically at `/dev/input/event3+`
  (with a transient `/dev/hidraw*`). Detect by `EV_KEY` keyboard
  capabilities — never hardcoded event numbers or `by-id` — and handle
  teardown/recreation across disconnects and sleep/wake.
- **Missing/stale nodes:** after hotplug or suspend-resume an `eventN` node
  may be missing or keep a stale `st_rdev` that disagrees with
  `/sys/class/input/eventN/dev`. Comparing against sysfs and recreating via
  `mknod` when missing/mismatched is mandatory (root cause: §1 `/dev`).
- `/dev/uhid` and `/dev/uinput` are present (`0660 root:root`);
  `/dev/hidraw*` appears only while a HID device is attached.

*Evidence: [kernel config](logs/2026-12-21_ssh-kernelconfig-power-input-review.md),
[probe-hw](logs/2026-12-21_probe-hw_display-frontlight-battery-input.md),
[Classic snapshot](logs/2026-12-21_ssh-classic-hid-keyboard_connected-snapshot.md).*

---

## 4. Display, Frontlight, Power & Suspend

- **Framebuffer:** `/sys/class/graphics/fb0` → `14000000.hwtcon` (MTK e-ink
  TCON). `finfo`: `id="hwtcon"`, `smem_len=6243328`, `type=0`, `visual=2`,
  `line_length=4288`. `vinfo`: `xres=1072`, `yres=1448` (virtual = physical,
  offsets `(0,0)`), `bits_per_pixel=32`, `grayscale=0`, `rotate=3`. Pixel
  channels are 32-bit RGBA in framebuffer bitfield order: `red=(0,8,0)`,
  `green=(8,8,0)`, `blue=(16,8,0)`, `transp=(24,8,0)`.
- **MTK `hwtcon` UAPI:** `hwtcon_rect` 16 bytes (`top@0`, `left@4`, `width@8`,
  `height@12`); `hwtcon_update_marker_data` 8 bytes (`update_marker@0`,
  `collision_test@4`); `hwtcon_update_data` 36 bytes (`update_region@0`,
  `waveform_mode@16`, `update_mode@20`, `update_marker@24`, `flags@28`,
  `dither_mode@32`). Ioctls: `FBIOGET_VSCREENINFO=0x4600`,
  `FBIOGET_FSCREENINFO=0x4602`, `HWTCON_SEND_UPDATE=0x4024462e`,
  `HWTCON_WAIT_FOR_UPDATE_SUBMISSION=0x40044637`,
  `HWTCON_WAIT_FOR_UPDATE_COMPLETE=0xc008462f`. Waveforms: `DU=1`, `GC16=2`,
  `GL16=3`, `GLR16=4`, `A2=6`, `AUTO=0x101`; update modes partial `0`, full
  `1`. Passthrough updates use `flags=0`, `dither_mode=0`.
- **Frontlight sysfs (direct control, independent of `nickel`):**
  - `lm3630a_led/brightness` (`0..100`) — master level, matches the native
    0–100% slider; `0` gates the light off.
  - `lm3630a_leda/brightness` (`0..255`) — cool-white channel (alone at
    warmth 0; native max `251`).
  - `lm3630a_ledb/brightness` (`0..255`) — warm-amber channel (alone at
    warmth 10; native max `254`).
  - Ignore `mxc_msp430.0/brightness` and `leds/lcd-backlight` (stay `0`).
  - Warmth is dual-channel mixing of `leda`/`ledb`; there is **no single
    `color` sysfs node**.
- **Current safety guardrail (NEVER drive both channels to `255`):** LM3630A
  current is exponential ($k \approx 36.0$ steps per $e$-fold). Firmware caps
  `leda <= 251`, `ledb <= 254`; computed combined relative current must stay
  `<= 1.08` (native firmware keeps total near the 100% single-channel budget).
- **Baselines & mixing formula:** pure-white/pure-warm anchors `(A0,B0)` are
  `(48,54)` at 1%, `(130,131)` at 10%, `(178,180)` at 30%, `(202,205)` at
  50%, `(221,224)` at 70%, `(251,254)` at 100%; interpolate linearly against
  `ln(brightness_pct)`. With normalized warmth `t` (0 = coolest, 1 = warmest):
  `leda = 0` if `t == 1` else `round(A0 + 36.0 * ln(1 - t))` (clamped
  `0..A0`); `ledb = 0` if `t == 0` else `round(B0 + 36.0 * ln(t))` (clamped
  `0..B0`). The full 36-point native matrix is fixture data, not spec text:
  [`native_matrix.tsv`](../../tests/fixtures/hardware/lm3630a/native_matrix.tsv)
  (source: [manual recording](logs/2026-12-21_manual-recording_frontlight-brightness-warmth-matrix.md)).
- **Write ordering & retention:** writing `led=0` cuts the light but
  `leda`/`ledb` retain raw values (observed `(0,177,153)` and `(0,0,131)`);
  turn off as `leda=0 → ledb=0 → led=0`. Writing a nonzero `led` overwrites
  `leda` with the pure-white value and zeroes `ledb`; writing nonzero
  `leda`/`ledb` alone lights the panel even while `led=0`. Therefore: for a
  changed nonzero master level, write `led` first then immediately restore
  intended `leda`, `ledb`; for warmth-only changes write only the channels
  (avoids a white flash); at 0% brightness warmth changes update software
  state only, with no nonzero channel writes.
- **Post-suspend resume delay:** after waking from `/sys/power/state`, the
  MTK I2C LED driver needs ~150 ms to finish PM resume; wait ~150 ms before
  restoring frontlight and verify/retry once on readback mismatch.
- **Battery & AC:** battery at `/sys/class/power_supply/bd71827_bat/`
  (`status`, `capacity`, `voltage_now`, `current_now`, `online`);
  `current_now` sign flips with charge direction. AC at
  `/sys/class/power_supply/bd71827_ac/` has only `online` and `voltage_now`
  (no `present`/`status`/`capacity`/`current_now`); observed `online=0`
  unplugged, `online=2` plugged. Both sit under the `bd71827` PMIC at
  `i2c-1/1-004b`.
- **Suspend:** `/sys/power/state` supports `freeze`, `mem`;
  `/sys/power/mem_sleep` does **not** exist. The NTX vendor
  `/sys/power/state-extended` also exists (`-rw-r--r-- root:root`, reads
  `0` while awake, kernel `state_extended_store`/`state_extended_show`
  present); `suspend_to_ram` writes `1` before `mem` and `0` after
  resume/failure, following the Nickel/KOReader sequence. The cyttsp5
  touchscreen is a verified flag consumer — its resume logs
  `gSleep_Mode_Suspend:1` in two independent sleep cycles across two
  boots ([crash-repro log](logs/2026-12-21_debug-momoji_crash-repro-sleep-cycle.md));
  other MT8110 consumers remain unverified. Initial `mem` attempts may
  fail `EPERM`/`EBUSY` while the hwtcon xon-off timer is pending and
  succeed on the ~15 s soft-sleep retry. Do not write `1` outside an
  actual suspend cycle.

*Evidence: [probe-hw](logs/2026-12-21_probe-hw_display-frontlight-battery-input.md),
[kernel config](logs/2026-12-21_ssh-kernelconfig-power-input-review.md),
[WMT/PMIC review](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md),
[state-extended check](logs/2026-12-21_root-shell_power-state-extended.md),
[crash-repro sleep cycles](logs/2026-12-21_debug-momoji_crash-repro-sleep-cycle.md).*

---

## 5. USB OTG / Wired Keyboard — Explicitly Unsupported (Non-Goal)

Despite `CONFIG_USB_HID`, XHCI/MTK host drivers, `CONFIG_USB_MTU3_DUAL_ROLE`,
and DT `usb@11211000` (`dr_mode = "otg"`):

- `/proc/device-tree/extcon_iddig` defines no `id-gpio`/`vbus-gpio`, so
  `extcon0` stays permanently `USB_HOST=0`.
- No Type-C role controller exists (`/sys/class/typec` absent, `max20342`
  absent) and `CONFIG_USB_MTU3_DEBUG` is disabled — no software role-switch
  knob.
- **Decision:** do not spend effort on USB OTG host mode or wired USB
  keyboards on the stock kernel/DTB. All keyboard support is Bluetooth HID
  (`com.kobo.mtk.bluedroid` + `uhid` + `evdev`).

USB RNDIS gadget mode (the opposite, device direction) is measured working
via Windows ping/SSH ([evidence](logs/2026-12-21_root-shell_usb-gadget-rndis-probe.md)) and is enabled on-device by the dev-only [`tools/rndis/usb_rndis.sh`](../../tools/rndis/usb_rndis.sh), which is not shipped in the release bundle.

*Evidence: [kernel config](logs/2026-12-21_ssh-kernelconfig-power-input-review.md),
[WMT/PMIC review](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md).*

---

## 6. Runtime & Integration Guardrails

Integration policy (launcher/preflight sequencing) is owned by
[`docs/developer-map.md`](../developer-map.md) §2.6 and the root `AGENTS.md`;
only the device/OS facts it depends on are restated here:

- **NickelMenu `cmd_output` timeout** is in **milliseconds** (max ~9500 ms)
  and blocks `nickel`'s UI thread while running; long-running launchers use
  `cmd_spawn`. Momoji's chain uses `cmd_output` only for the short,
  read-only `--check-assets` preflight and the immediately-returning
  failure-help command, then `chain_success :cmd_spawn` for the launcher.
- **Storage:** temporary files and live logs go to `/tmp`; persistent writes
  on `/mnt/onboard` (FAT32, §1) go through the atomic-write helpers in
  [`sys_util.rs`](../../momoji/src/sys_util.rs) (`.tmp` + file `fsync` +
  `rename`, tolerating directory-`fsync` errors), with `sync` before exit
  or USB mass-storage mode.
