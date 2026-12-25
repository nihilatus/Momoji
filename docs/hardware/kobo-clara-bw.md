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
- **Memory:** 438 MiB total (~307–322 MiB available with Nickel/sshd; ~353–364 MiB available after stopping Nickel with Momoji running), **no swap**.
- **Mounts & constraints:**
  - `/mnt/onboard` (`/dev/mmcblk0p12`): `vfat` (FAT32), ~12.5 GB — no per-file
    POSIX permission bits; the driver synthesizes modes from mount options
    (`fmask=0022,dmask=0022`, appears `0755`; no `noexec`). Do not rely on
    per-file `+x`/shebang: launch scripts explicitly via `/bin/sh <path>`,
    strictly Unix `LF` endings. **No directory `fsync()`** (`sync_all()` on a
    directory fd returns `EINVAL`/`EOPNOTSUPP`).
  - `/tmp`: `tmpfs`, ~219 MiB — temporary files, runtime logs, staging.
  - `/var/lib` and `/var/log`: `tmpfs`, **16 KB each**; `/var/run`: `tmpfs`,
    **128 KB** (~100 KB free) — **DO NOT write state or logs here**.
  - `/dev`: `tmpfs` mounted **over** `devtmpfs`, so visible nodes depend on
    userspace `/sbin/udevd -d` rather than the kernel; nodes can still be
    missing or stale after hotplug/suspend-resume (see §3).
- **`pstore` unavailable:** `# CONFIG_PSTORE is not set` — `/sys/fs/pstore`
  does not exist and no `ramoops` is configured; post-reboot kernel crash
  forensics via `pstore` is not available.
- **BusyBox / live log tools (`v1.31.1.kobo`):** `dmesg` supports only `-c`,
  `-n`, `-s`, `-r` (no `-w`); `/dev/kmsg` exists (`crw-rw---- root:root 1, 11`)
  for blocking live reads without clearing the ring buffer, and `tail`
  supports `-f`, `-F`, and `-s`.
- **Kernel vs libc timezone mismatch:** `kernel_tz_minuteswest=0` while
  `/etc/localtime` symlinks to `/etc/zoneinfo/...` (`probe-hw` reports
  `kernel_tz_mismatch`). FAT32/kernel timestamps use UTC while libc localtime
  uses `/etc/localtime`.
- **Stock Wi-Fi stack & AP-mode limit:** FullMAC `wlan_drv_gen4m.ko`
  (`/drivers/mt8113t-ntx/mt66xx/`, platform `mt8113t-ntx`) uses
  `CONFIG_CFG80211=y` only (`CONFIG_MAC80211`, `CONFIG_HOSTAP`, and
  `CONFIG_CFG80211_WEXT` are unset; `iw` is absent). Although the driver
  declares `AP` capability (untested at runtime), stock userspace lacks
  `hostapd`, `udhcpd`/`dnsmasq`, and `iptables`, and stock
  `/bin/wpa_supplicant` contains `"AP mode support not included in the build"`
  (`CONFIG_AP` appears compiled out) — Wi-Fi AP mode is not usable on stock
  userspace.

*Evidence: [platform](logs/2026-12-20_ssh-native-system_platform.md),
[WMT/PMIC review](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md),
[pstore config](logs/2026-12-21_root-shell_pstore-config.md),
[probe-hw](logs/2026-12-21_probe-hw_display-frontlight-battery-input.md),
[Wi-Fi AP check](logs/2026-12-21_root-shell_wifi-ap-mode-check.md),
[BusyBox dmesg/kmsg/tail](logs/2026-12-21_root-shell_busybox-dmesg-kmsg-tail.md),
[crash-repro sleep cycles](logs/2026-12-21_debug-momoji_crash-repro-sleep-cycle.md).*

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
- **Nickel Bluetooth Off does not terminate the BT daemons:** toggling
  Bluetooth leaves `wmt_launcher`, `mtkbtd-launcher.sh`, `mtkbtd`, and
  `btservice` PIDs running, and Classic pairing spawns no new process.
  `btservice` is idle at rest (threads: 11 off → 18 on/discovering → 19
  connected → 11 off; `mtkbtd` stays at 3). Nickel enables discovery with
  power (`Discovering=true` immediately at `Powered=true`).
- **Launcher & D-Bus activation:** `mtkbtd-launcher.sh` is a two-line
  foreground wrapper with no loop or watchdog. The system service
  `com.kobo.mtk.bluedroid` (`Exec=/usr/local/Kobo/mtkbtd-launcher.sh`,
  `User=root`) activates the same script, and `mtkbtd` (not `btservice`) owns
  the bus name; killing `mtkbtd` also ends the launcher `sh`. Note:
  `/usr/share/dbus-1/system-services/org.bluez.service` exists on rootfs as an
  unused decoy (`# CONFIG_BT is not set`).
- **Config & state:** `/etc/bluetooth/` (`bt_stack.conf`, `bt_did.conf`,
  `main.conf`); persistent Bluedroid state in `/data/misc/bluedroid`
  (`bt_config.conf`, `bt_config.bak`; created on first Bluetooth enable).
  `main.conf` sets `Name=Kobo`, `InitVolume=false`, and `[Policy]`
  `ReconnectAttempts=10`, `ReconnectUUIDs=00001124-...,0000110b-...`,
  `ReconnectIntervals=1,2,4,8,16,32,64`. `bt_stack.conf` ships with
  `BtSnoopLogOutput=false`, `BtStackLog2File=false`, and
  `mt66xx_fwlog_level=0`, whose configured output paths target the 16 KB
  `/var/log` tmpfs — never enable them on device.
- **Cold-boot WMT:** if neither Wi-Fi nor Bluetooth has been enabled since
  boot, `/dev/stpbt` does not exist. Bring-up follows Nickel's `MTK.cpp`
  sequence (`insmod wmt_drv.ko`, `wmt_loader`, `wmt_launcher`, WMT handshake,
  brief `/dev/wmtWifi` write `1` then `0` so Wi-Fi stays off); the executable
  sequence and its guards live in `bluetooth/mtk/radio.rs`.
- **[HARDWARE] Activation, power-off & connect timings:** cold D-Bus
  activation via `BluedroidManager1.On()` took ~3.15 s (`rc=0`) and left
  `Adapter1.Powered = false`, so `Adapter1.Set(Powered=true)` is still required
  afterward. Calling `Adapter1.Set(Powered=false)` or `BluedroidManager1.Off()`
  when `Powered` is already `false` can time out with `NoReply`. Daemon-side
  `Device1.Connect()` failure timeouts were measured at ~15.23 s
  (`org.bluez.Error.Failed: connection timeout`) and ~5.98 s
  (`connection failed`).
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
| `/org/bluez/hci0` | `org.bluez.Adapter1` | `StartDiscovery()`, `StopDiscovery()`, `SetDiscoveryFilter(a{sv})`, `GetDiscoveryFilters()`, `RemoveDevice(o)`; props incl. `Address`, `Name`, `Alias` (rw), `Powered` (rw), `Discoverable`/`Pairable` (rw), `Discovering` |
| `/org/bluez/hci0/dev_XX_…` | `org.bluez.Device1` | `Connect()`, `Disconnect()`, `Pair()`, `CancelPairing()`, `DisconnectProfile(s)`; `ConnectProfile(s)` is declared but unsupported at runtime. Props incl. `Address`, `Name`, `Alias` (rw), `Class`, `Paired`, `Trusted` (rw), `Connected`, `UUIDs`, `RSSI`, `ServicesResolved`, `LegacyPairing` |

No `ProfileManager1` on `/org/bluez` and no `GattManager1` /
`LEAdvertisingManager1` on `/org/bluez/hci0` are declared; `Media1` is
declared there but unused by Momoji. Full introspection transcripts are in
the evidence logs.

Both transports were verified on-device with a typing keyboard — BLE HID
(`WriterDeck KB`, HOGP) and Classic BR/EDR HID (`MOBO K2TF83J`). Only Classic
connected snapshots are archived in `logs/`; decision-relevant divergences
are distilled below.

### Critical D-Bus pitfalls

Code-side handling for these pitfalls lives in
[`momoji/src/bluetooth/AGENTS.md`](../../momoji/src/bluetooth/AGENTS.md);
this list records the device behavior each rule depends on.

1. **Adapter mislabeled & GATT child paths:** `GetManagedObjects()` returns
   `/org/bluez/hci0` keyed as `org.bluez.Device1`, and remote devices may
   carry nested GATT subpaths. Real device paths match `/org/bluez/hci0/dev_`
   with no subsequent `/`.
2. **`UUIDs` is transport/state-dependent; `ConnectProfile` unsupported:**
   BLE HID kept `UUIDs=[]` (no `00001812`) while typing; Classic HID gained
   `00001124` (HIDP) only after SDP, and its null `00000000-…` service entry
   appears as the sentinel `DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF` (`UUIDs`
   can still be transiently `[]`). `00001124` / `Icon == "input-keyboard"` /
   `(Class & 0x1F00) == 0x0500` are optional hints only (`Class == 0` and
   `0x1F00` also occur). `RSSI` is a raw, uncalibrated hint (observed
   non-negative); never assume negative or calibrated values.
3. **`ServicesResolved` is transport/state-dependent:** `false` throughout
   BLE HOGP typing; `true` on Classic only after SDP, transiently `false` on
   first Classic pairing.
4. **Empty remote names, `bt_config.conf` & BLE RPA switching:** observed
   remote `Device1.Alias` values are empty (local `Adapter1.Alias` is
   unaffected). Classic `Device1.Name` is state-dependent: empty during
   initial discovery before pairing, populated to the remote name immediately
   after `Pair()` / `Connect()`, still non-empty right after `Connect()` OK,
   and empty in some later connected snapshots (clearing occurs later, not
   synchronously during `Pair()` or initial `Connect()`). BLE devices may
   switch RPA → Identity Address after pairing.
   `/data/misc/bluedroid/bt_config.conf` persists `Name` under
   `[lowercase_mac]` alongside sensitive `LinkKey` / `LE_LOCAL_KEY_*` entries.
5. **`Trusted` gates `Pair()`, not `Connect()` on bonded devices:**
   `[HARDWARE]` calling `Device1.Pair()` with `Device1.Trusted = false` fails
   immediately (~0.04 s) with `org.bluez.Error.InvalidArguments: device must
   be trusted before pairing`. By contrast, bonded Classic devices
   auto-connect and accept manual `Connect()` with `Device1.Trusted = false`,
   and toggling `Trusted` mid-session does not drop HID. `Trusted` is not
   stored in `bt_config.conf`'s `[lowercase_mac]` section (Nickel-paired bonds
   read `true` post-reboot; Momoji-paired read `false`), while both persist
   identical 22-key Classic-only sections with `LinkKeyType = 4`,
   `PinLength = 0`, and D-Bus `LegacyPairing = false`.
6. **Pairing Agent ownership & capability limits:** `com.kobo.bluetooth.Agent`
   is owned by `nickel` normally — never call it synchronously from a
   NickelMenu `cmd_output` script (D-Bus deadlock). When `nickel` is
   terminated the foreground app must claim it, export `/com/kobo/bluetooth/Agent`
   (capital `A`) implementing `org.bluez.Agent1` +
   `com.kobo.bluetooth.BroadcastAgent1`, and register via both managers on
   `/org/bluez`. Capability hard limit: `AgentManager1.RegisterAgent` accepts
   **only `"DisplayYesNo"`** (all other standard capabilities fail with
   `org.bluez.Error.InvalidArguments`; `BroadcastAgentManager1.RegisterAgent`
   was not probed), and `UnregisterAgent` succeeds even for never-registered
   paths. Broadcast handshake: the manager emits only `RequestConfirmation` /
   `DisplayPinCode`; pairing completes when the agent replies with
   `RequestConfirmed(o,b)` / `DisplayedPinCode(o,b)` on `BroadcastAgent1`.
7. **[HARDWARE] Classic HID `uhid` `uniq` may be a reversed BD_ADDR:** the
   Classic keyboard's sysfs `uniq` was the 6-byte reversal of its D-Bus
   `Address`, with no `phys`.
8. **[HARDWARE] Classic first pairing vs direct `Connect()`:** after `Pair()`
   returns OK, a Classic link can lack a HID node both when `Connected=true`
   with `ServicesResolved=false` / `UUIDs=[]` (immediate `Connect()` returns
   `AlreadyConnected`) **and** when `Connected=false` after `Pair()`,
   `Connect()` returns `OK`, and `ServicesResolved=true` with
   `UUIDs=[00001124]` is already populated. By contrast, calling
   `Device1.Connect()` directly on an unpaired Classic HID keyboard
   (`Class = 9536` / `0x2540`, `Icon = "input-keyboard"`) atomically paired,
   resolved SDP, wrote `HidDescriptor`, and created `/dev/uhid` (`event3`) in
   ~1.47 s. `/dev/input/eventN` creation is asynchronous after `Connect()`
   returns `OK` (initially possibly `dev_exists=0`).
9. **[HARDWARE] `Adapter1.Discoverable = false` blocks incoming Classic HID
   reconnections:** after cold power-on (`Powered = true`),
   `Adapter1.Discoverable` defaults to `false` (`DiscoverableTimeout = 180`
   s). While `Discoverable = false`, a bonded Classic BR/EDR HID keyboard
   (`MOBO K2TF83J`) fails to reconnect on keyboard power-cycle/wake, and host
   `Device1.Connect()` fails with `connection timeout` (~15.23 s) even after
   restarting `mtkbtd`/`btservice`. Setting `Adapter1.Discoverable = true`
   immediately enables peripheral-initiated reconnection (`event3` created,
   `Connected = true`, typing works) even with Wi-Fi off and without
   `StartDiscovery`. `mtkbtd` actively enforces `DiscoverableTimeout`
   (setting `5` s flipped `Discoverable` back to `false` within 7 s).
   Unlike standard BlueZ, **`DiscoverableTimeout = 0` is NOT infinite** — it
   expires `Discoverable = true` immediately back to `false` (never set `0`
   expecting infinite discoverability). Setting `DiscoverableTimeout = 3600`
   was accepted without clamping and kept `Discoverable = true` at +3 s
   (full 3600 s expiry was not waited out).
10. **[HARDWARE] Leaving MTK Bluedroid `Powered = true` across kernel `mem`
    suspend wedges post-wake Bluetooth:** entering `mem` suspend while
    `/dev/stpbt` remains open (`Powered = true`, `Discoverable = false`,
    `Disconnect()` only) leaves post-resume RF/reconnection unresponsive
    (`Device1.Connect()` times out in ~14.5–14.8 s and peripheral-initiated
    Classic HID reconnect fails) even though D-Bus still reports
    `Powered = true`, `Discoverable = true`, and `Pairable = true`; subsequent
    suspend attempts can also fail soft-sleep retries with `EPERM`. Powering
    Bluetooth off before suspend (`unregister_agent` → `Set(Powered=false)` →
    `BluedroidManager1.Off()`, triggering `BT_close: WMT turn off BT OK!` in
    ~32–41 ms with no `NoReply` or daemon restart) and powering it back on upon
    wake (`BluedroidManager1.On` ~0.08 s, `BT_open` ~58 ms,
    `Discoverable = true`) keeps repeated `mem` suspend cycles and ~1.3 s
    Classic HID reconnection working cleanly.

*Evidence: [CLI log](logs/2026-12-20_kobo-bluetooth-cli-log-cleaned.md),
[agent capabilities](logs/2026-12-20_ssh-bluetooth-agent-capabilities.md),
[D-Bus introspection](logs/2026-12-20_ssh-bluetooth-dbus-introspection.md),
[full interface review](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md),
[Classic snapshot](logs/2026-12-21_ssh-classic-hid-keyboard_connected-snapshot.md),
[kernel config](logs/2026-12-21_ssh-kernelconfig-power-input-review.md),
[daemon lifecycle across power toggle](logs/2026-12-21_root-shell_btservice-daemon-lifecycle-across-power-toggle.md),
[launcher process tree & activation](logs/2026-12-21_root-shell_mtkbtd-launcher-process-tree-and-dbus-activation.md),
[bond storage A/B & Trusted reconnect](logs/2026-12-21_root-shell_bt-bond-storage-ab-and-trusted-reconnect-test.md),
[cold on, direct connect & Discoverable reconnect](logs/2026-12-22_root-shell_bt-cold-on-direct-connect-and-discoverable-reconnect.md),
[BT suspend power-off A/B](logs/2026-12-22_debug-momoji_bt-suspend-power-off-ab.md).*

---

## 3. Input / `evdev` & Virtual Input Nodes

- `/dev/input/event*` and `/dev/input/by-path/` exist; **`/dev/input/by-id`
  does NOT exist**.
- Fixed built-in devices: `event0` (`gpio-keys`, sleep cover/Hall sensor;
  **`EV_SW=0`, no `SW_LID`** — exposes only `EV_KEY` bit 35 and `EV_MSC`
  `MSC_RAW`, so standard `SW_LID` listeners will not work), `event1`
  (`cyttsp5_mt`, capacitive touchscreen, `ABS_X 0..1447` / `ABS_Y 0..1071` —
  **axes swapped and X mirrored** (`sw=1, mx=1`), auto-calibrated in
  `input/discovery.rs`; also advertises **`KEY_POWER` (`0x74`)**, so
  power-key discovery must not misclassify the touchscreen), `event2`
  (`bd71828-pwrkey`, power button).
- Bluetooth HID keyboards are created via `/dev/uhid`, bound to `hid-generic`
  (`BUS_BLUETOOTH = 0x0005`), appearing dynamically at `/dev/input/event3+`
  (with a transient `/dev/hidraw*`). Detect by `EV_KEY` keyboard
  capabilities — never hardcoded event numbers or `by-id` — and handle
  teardown/recreation across disconnects and sleep/wake.
- **Sysfs `hidraw` vs `input` naming:** `/sys/class/hidraw/hidrawN/device/`
  has no `name` or `uniq` files (parse `uevent`'s `HID_NAME`/`HID_PHYS`/
  `HID_UNIQ`). `/sys/class/input/eventN/device/name` carries the keyboard name
  even while D-Bus `Device1.Name` is empty.
- **Missing/stale nodes:** after hotplug or suspend-resume an `eventN` node
  may be missing or keep a stale `st_rdev` that disagrees with
  `/sys/class/input/eventN/dev`. Comparing against sysfs and recreating via
  `mknod` when missing/mismatched is mandatory (root cause: §1 `/dev`).
- `/dev/uhid` and `/dev/uinput` are present (`0660 root:root`);
  `/dev/hidraw*` appears only while a HID device is attached.

*Evidence: [kernel config](logs/2026-12-21_ssh-kernelconfig-power-input-review.md),
[probe-hw](logs/2026-12-21_probe-hw_display-frontlight-battery-input.md),
[Classic snapshot](logs/2026-12-21_ssh-classic-hid-keyboard_connected-snapshot.md),
[crash-repro sleep cycles](logs/2026-12-21_debug-momoji_crash-repro-sleep-cycle.md).*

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
  `0..B0`). The 37-row native matrix fixture (36 rows from the archived manual
  recording plus 1 extra `11%/0` anchor) lives in
  [`native_matrix.tsv`](../../tests/fixtures/hardware/lm3630a/native_matrix.tsv).
- **Write ordering & retention:** writing `led=0` cuts the light but
  `leda`/`ledb` retain raw values (observed `(0,177,153)`, `(0,0,131)`, and
  `(0,0,254)` in the manual recording);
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
  (`status`, `capacity`, `voltage_now` in `µV`, `current_now` in `µA`,
  `online`); `current_now` is **negative when discharging** and **positive when
  charging**. AC at `/sys/class/power_supply/bd71827_ac/` exposes `online`,
  `voltage_now`, `type` (`Mains`), and `uevent` (no
  `present`/`status`/`capacity`/`current_now`); observed `online=0` unplugged,
  `online=2` plugged. Both sit under the `bd71827` PMIC at `i2c-1/1-004b`.
- **Suspend:** `/sys/power/state` supports `freeze`, `mem`;
  `/sys/power/mem_sleep` does **not** exist. The NTX vendor
  `/sys/power/state-extended` also exists (`-rw-r--r-- root:root`, reads
  `0` while awake, kernel `state_extended_store`/`state_extended_show`
  present); `suspend_to_ram` writes `1` before `mem` and `0` after
  resume/failure, following the Nickel/KOReader sequence. The cyttsp5
  touchscreen is a verified flag consumer — its resume logs
  `gSleep_Mode_Suspend:1` in two independent sleep cycles across two boots;
  other MT8110 consumers remain unverified. Initial `mem` attempts may fail
  with **`EBUSY`** (`active wakeup source: hwtcon_wakelock`) or **`EPERM`**
  (`hwtcon_fb_suspend xon off timer pending`) and succeed on the ~15 s
  soft-sleep retry. Do not write `1` outside an actual suspend cycle.
- **Power indicator LED (`/sys/class/leds/LED`):** reads `brightness=1` with
  `trigger=[none] ...` while awake, turns off when deep `mem` suspend engages,
  and visibly blinks 3× on each failed 3-attempt `suspend_to_ram` cycle (e.g.
  `EPERM`).
- **Wakeup sources & no Bluetooth wake:** enabled `power/wakeup` nodes are
  `gpio-keys` (`gpio-426` Hall sensor, `in hi IRQ`), `bd71828-pwrkey`,
  `bd70528-rtc`, `11211000.usb`, `bd71827_ac`, `bd71827_bat` (and parent
  `bd71827-power`), plus `cyttsp5_i2c_adapter` (`2-0024`, gated by
  `gSleep_Mode_Suspend:1` when `state-extended=1`). **No MTK WMT / Bluetooth
  wakeup source exists** (`consys 3v3_en` / `1v8_en` at
  `gpio-452`/`gpio-453` are output rails only), so waking from deep `mem`
  suspend via a Bluetooth keyboard is unsupported.
- **Benign wake-time kernel noise:** every normal resume logs 3×
  `sy7636 0-0062` I2C reg4 write retries, ~2 s of
  `thermal thermal_zone0: failed to read out thermal zone (-1)` until
  `sy7636_get_temperature()` succeeds, and `lm3630a_bank_a_update_status`
  toggling `FL PWR/EN` even when brightness is `0`. Do not misdiagnose these
  as sleep or I2C bugs.

*Evidence: [probe-hw](logs/2026-12-21_probe-hw_display-frontlight-battery-input.md),
[manual recording](logs/2026-12-21_manual-recording_frontlight-brightness-warmth-matrix.md),
[kernel config](logs/2026-12-21_ssh-kernelconfig-power-input-review.md),
[WMT/PMIC review](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md),
[state-extended check](logs/2026-12-21_root-shell_power-state-extended.md),
[crash-repro sleep cycles](logs/2026-12-21_debug-momoji_crash-repro-sleep-cycle.md),
[wakeup sources & GPIO](logs/2026-12-22_root-shell_wakeup-sources-and-gpio.md),
[BT suspend power-off A/B](logs/2026-12-22_debug-momoji_bt-suspend-power-off-ab.md).*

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

- **Dev/debug-only USB RNDIS gadget (opposite, device direction):**
  - Enabled by [`tools/rndis/usb_rndis.sh`](../../tools/rndis/usb_rndis.sh)
    (not shipped in the release bundle; no USB HID keyboard is planned).
  - No loadable gadget `.ko` modules exist; `CONFIG_USB_CONFIGFS=y`,
    `CONFIG_USB_F_RNDIS=y`, `CONFIG_USB_CONFIGFS_RNDIS=y`, and
    `CONFIG_USB_CONFIGFS_MASS_STORAGE=y` are built in. **ECM/NCM/EEM/OBEX are
    not set** — do not attempt CDC-ECM/NCM gadgets or `modprobe g_ether`.
  - Single UDC `/sys/class/udc/11211000.usb` is shared with Kobo's stock
    mass-storage gadget (`/usr/local/Kobo/udev/usb` `mtk_usb()`, creating
    `/sys/kernel/config/usb_gadget/g1` backed by `/dev/mmcblk0p12` with
    `umount`/`dosfsck`/remount).
  - Maintainer verified Windows `ping`/SSH over `192.168.7.x` (the archived
    transcript did not capture the Kobo-side interface name or UDC binding).

*Evidence: [kernel config](logs/2026-12-21_ssh-kernelconfig-power-input-review.md),
[WMT/PMIC review](logs/2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md),
[USB gadget/RNDIS probe](logs/2026-12-21_root-shell_usb-gadget-rndis-probe.md).*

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
  [`sys_util/atomic.rs`](../../momoji/src/sys_util/atomic.rs) (`.tmp` + file `fsync` +
  `rename`, tolerating directory-`fsync` errors), with `sync` before exit
  or USB mass-storage mode.
- **`sickel` session-bus D-Bus activation:** although
  `/usr/local/Kobo/sickel-launcher.sh` is a single-line wrapper with no loop,
  `/usr/share/dbus-1/services/com.kobo.watchdog.Sickel.service`
  (`Exec=/usr/local/Kobo/sickel-launcher.sh`) is D-Bus-activated on the
  session bus (`/bin/dbus-daemon --session`; spawned `sickel-launcher` has
  `PPid: 1`). `libnickel.so.1.0.0` calls `SickelProxy::Ping()` and
  `ScopedSickelDisable`, so killing `sickel` before `nickel` exits allows
  `nickel` to re-activate a fresh `sickel` that calls `reboot(2)` ~80 s later
  (bypassing launcher `EXIT` traps). Stop `nickel`/`hindenburg`/`fickel`
  together with `sickel`/`sickel-launcher`, then allow a settle window and
  re-sweep/verify `sickel` and `sickel-launcher` are gone after `nickel` has
  exited.

*Evidence: [sickel D-Bus activation & reboot](logs/2026-12-22_root-shell_sickel-dbus-activation-and-reboot.md).*
