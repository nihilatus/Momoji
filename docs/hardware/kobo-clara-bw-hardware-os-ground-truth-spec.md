# Kobo Clara BW Hardware & OS Ground-Truth Spec

> **Status:** Verified on physical device (2026-12-13)\
> **Rule for AI Agents:** Treat this file as read-only empirical ground truth. Do not override these paths, D-Bus names, or kernel limitations with generic Linux/BlueZ assumptions.

---

## 1. Platform, OS & Filesystem

* **Kernel:** `Linux 4.9.77 #1 SMP PREEMPT armv7l`
* **SoC / CPU:** MediaTek MT8110 (`mt8113t` board family), ARMv7 (`v7l`, Cortex-A53 32-bit, NEON, VFPv4)
* **Memory:** `MemTotal` \~438 MiB (`448,932 kB`), `MemAvailable` \~304 MiB idle, **no swap**
* **Mounts & Constraints:**
  * `/` (`/dev/root`): `ext4`, \~976 MB (`rw,noatime,nodiratime`)
  * `/mnt/onboard` (`/dev/mmcblk0p12`): `vfat` (FAT32), \~12.5 GB — **no POSIX execute permissions** (launch shell scripts via `/bin/sh <path>`, strictly Unix `LF` line endings)
  * `/tmp`: `tmpfs`, \~219 MB (safe for temporary files / staging before copy+`sync`)
  * `/var/lib`: `tmpfs`, **16 KB** — DO NOT write state here
  * `/var/log`: `tmpfs`, **16 KB** — DO NOT write logs here
  * `/var/run`: `tmpfs`, 128 KB
  * `/sys/kernel/debug`: `debugfs` mounted
* **Native SSH:** `/usr/sbin/sshd` is started at boot by `/etc/init.d/ssh` if `/mnt/onboard/.kobo/ssh-enabled` exists (independent of `nickel`).

---

## 2. Bluetooth Architecture (MTK Bluedroid over System D-Bus)

### Kernel & Daemon Stack

* **Kernel Config:** `# CONFIG_BT is not set` (no Linux BlueZ kernel stack / no `hci` kernel sockets).
* **Modules:** Out-of-tree MTK combo drivers (`wmt_drv`, `wmt_cdev_bt`, `wmt_chrdev_wifi`, `wlan_drv_gen4m`). Wi-Fi (`w:2`) and BT (`b:2`) toggle independently inside WMT.
* **Virtual HID:** `CONFIG_UHID=y` (`/dev/uhid`), `CONFIG_HID_GENERIC=y`.
* **Headless Daemons (survive killing `nickel`):**
  * `/bin/dbus-daemon --system`
  * `/usr/bin/wmt_launcher -p /lib/firmware`
  * `/usr/local/Kobo/mtkbtd-launcher.sh` -> runs `LD_LIBRARY_PATH=/usr/local/Kobo /usr/local/Kobo/mtkbtd -skipFontLoad -platform kobo:noscreen --debug`
  * `/usr/bin/btservice`
* **Config directory:** `/etc/bluetooth/` (`bt_stack.conf`, `bt_did.conf`, `main.conf`).

### System D-Bus API

* **Bus:** System Bus (`DBUS_BUS_SYSTEM`)
* **Destination:** `com.kobo.mtk.bluedroid` (NOT `org.bluez`)

| Object Path | Interface | Methods / Signals / Key Properties |
| :--- | :--- | :--- |
| `/` | `com.kobo.bluetooth.BluedroidManager1` | Methods: `On()`, `Off()`; Prop: `LimitedInquiry` (`b`, rw) |
| `/` | `org.freedesktop.DBus.ObjectManager` | Method: `GetManagedObjects()`; Signals: `InterfacesAdded`, `InterfacesRemoved` |
| `/org/bluez` | `org.bluez.AgentManager1` | Methods: `RegisterAgent(o, s)`, `UnregisterAgent(o)`, `RequestDefaultAgent(o)` |
| `/org/bluez` | `com.kobo.bluetooth.BroadcastAgentManager1` | Methods: `RegisterAgent(o, s)`, `UnregisterAgent(o)`; Signals: `DisplayPinCode(o, s)`, `RequestConfirmation(o, u)` |
| `/org/bluez/hci0` | `org.bluez.Adapter1` | Methods: `StartDiscovery()`, `StopDiscovery()`, `SetDiscoveryFilter(a{sv})`, `GetDiscoveryFilters()`, `RemoveDevice(o)`; Props: `Address`, `Name`, `Alias` (rw), `Powered` (rw), `Discoverable` (rw), `Pairable` (rw), `Discovering` |
| `/org/bluez/hci0/dev_XX_XX_XX_XX_XX_XX` | `org.bluez.Device1` | Methods: `Connect()`, `Disconnect()`, `ConnectProfile(s)`, `DisconnectProfile(s)`, `Pair()`, `CancelPairing()`; Props: `Address`, `Name`, `Alias` (rw), `Class`, `Appearance`, `Paired`, `Trusted` (rw), `Blocked` (rw), `Connected`, `UUIDs`, `ServicesResolved`, `RSSI`, `Adapter` |

### Critical D-Bus Pitfalls

1. **Firmware Bug — Adapter mislabeled in `GetManagedObjects`:**\
   `GetManagedObjects()` returns `/org/bluez/hci0` with interface key `"org.bluez.Device1"` (even though introspecting `/org/bluez/hci0` directly exposes `org.bluez.Adapter1`).\
   **Mandatory mitigation:** When enumerating remote Bluetooth devices from `GetManagedObjects` or `InterfacesAdded`, MUST filter by path prefix `/org/bluez/hci0/dev_`. Never treat `/org/bluez/hci0` as a connectable device.
2. **Pairing Agent ownership:**\
   `com.kobo.bluetooth.Agent` is owned by `nickel`.
   * Never call it synchronously from a NickelMenu `cmd_output` script (blocks `nickel` main thread -> D-Bus deadlock).
   * If `nickel` is killed, `momoji` must register its own D-Bus agent via `/org/bluez` (`org.bluez.AgentManager1` / `BroadcastAgentManager1`) to handle in-app pairing / PIN display.

---

## 3. Input / `evdev` & Virtual Input Nodes

* **Available directories:** `/dev/input/event*` and `/dev/input/by-path/`.\
  **`/dev/input/by-id` does NOT exist.**
* **Fixed built-in input devices:**
  * `/dev/input/event0` (`gpio-keys`, `platform-ntx_event0-event`): Sleep cover / Hall sensor
  * `/dev/input/event1` (`cyttsp5_mt`, `platform-2-0024-event`): Capacitive touchscreen
  * `/dev/input/event2` (`bd71828-pwrkey`, `platform-bd71828-pwrkey.6.auto-event`): Power button
* **External keyboards:** Created dynamically by Bluedroid via `/dev/uhid` starting at `/dev/input/event3+`. Detect by `EV_KEY` keyboard capabilities (not hardcoded event numbers or `by-id`).
* **Virtual input devices:** `/dev/uhid` and `/dev/uinput` are present (`0660 root:root`). `/dev/hidraw*` is not present by default.

---

## 4. Display, Frontlight, Power & Suspend

* **Framebuffer:** `/sys/class/graphics/fb0` -> `14000000.hwtcon` (MediaTek hardware e-ink TCON)
* **Frontlight & Warmth (direct sysfs control, independent of `nickel`):**
  * `/sys/class/backlight/lm3630a_led/brightness` (`0..100`) — master frontlight level
  * `/sys/class/backlight/lm3630a_leda/brightness` (`0..255`) — LED channel A (cool/warm pair)
  * `/sys/class/backlight/lm3630a_ledb/brightness` (`0..255`) — LED channel B (cool/warm pair)
  * *(Ignore `mxc_msp430.0` and `leds/lcd-backlight`; they stay at `0` on this board.)*
* **Battery & AC Supply:**
  * Battery: `/sys/class/power_supply/bd71827_bat/` (`status`, `capacity`, `voltage_now`, `current_now`, `online`)
  * Mains/USB: `/sys/class/power_supply/bd71827_ac/` (`online`, `voltage_now`)
* **Suspend:**
  * `/sys/power/state` supports: `freeze`, `mem`
  * `/sys/power/mem_sleep` does **not** exist on this kernel.

---

## 5. USB OTG / Wired Keyboard — Explicitly Unsupported (Non-Goal)

* **Observed kernel/DT state:** Although `CONFIG_USB_HID=y`, `CONFIG_USB_XHCI_HCD=y`, `CONFIG_USB_XHCI_MTK=y`, `CONFIG_USB_MTU3_DUAL_ROLE=y`, and DT `usb@11211000` (`dr_mode = "otg"`) exist:
  * `/proc/device-tree/extcon_iddig` (`linux,extcon-usb-gpio`) defines **no `id-gpio` or `vbus-gpio`**, so `extcon0` stays permanently `USB_HOST=0`.
  * No USB Type-C role controller exists (`/sys/class/typec` absent, `max20342` absent).
  * `CONFIG_USB_MTU3_DEBUG` is disabled; no debugfs/sysfs software role-switch knob exists.
* **Engineering decision:** Do not spend effort on USB OTG host mode or wired USB keyboards on stock kernel/DTB. All keyboard support targets Bluetooth HID (`com.kobo.mtk.bluedroid` + `uhid` + `evdev`).

---

## 6. Runtime & Integration Guardrails

* **NickelMenu `cmd_output` timeout:** Value is in **milliseconds** (max \~9500 ms) and blocks `nickel`'s UI thread while running. Use `cmd_spawn` for long-running launchers like `momoji`.
* **FAT32 write hygiene:** Write temporary outputs to `/tmp` or a temp file, `fsync`/rename, and `sync` before exiting or allowing USB mass storage mode to prevent host/device cache desync.