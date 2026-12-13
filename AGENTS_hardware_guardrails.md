## Target Hardware Guardrails (Kobo Clara BW)

Before modifying Bluetooth, input (`evdev`), frontlight, battery, suspend, or storage code, read `docs/hardware/kobo-clara-bw.md`.

Hard invariants (empirically verified on physical device; do NOT assume standard desktop Linux/BlueZ):
1. **No kernel BlueZ stack**: `CONFIG_BT` is disabled. Never use raw HCI sockets or the `org.bluez` bus name; talk to `com.kobo.mtk.bluedroid` on the **system** D-Bus.
2. **Kobo D-Bus bug (`hci0` mislabeled)**: `GetManagedObjects` reports `/org/bluez/hci0` under interface `"org.bluez.Device1"`. Always filter remote devices strictly by object path prefix `/org/bluez/hci0/dev_`.
3. **Never trust `UUIDs`, `ServicesResolved`, or `Alias` on `Device1`**: Even while a BLE HID keyboard is connected and actively typing, MTK Bluedroid leaves `UUIDs = []`, `ServicesResolved = false`, `Appearance = 0`, and `Alias = ""`. Never filter keyboards by HID UUIDs or wait for `ServicesResolved == true`; treat `Connected == true` + a live `evdev` node (`event3+`) as ready, and display `Alias -> Name -> Address`.
4. **No `/dev/input/by-id`**: Only `/dev/input/by-path` exists. External keyboards appear dynamically via `/dev/uhid` (`hid-generic`, bus `0x0005`) as `/dev/input/event3+`.
5. **Tiny tmpfs on `/var/*`**: `/var/log` and `/var/lib` are **16 KB** tmpfs. Never write logs or persistent state there; use `/tmp` (219 MB) for scratch and `/mnt/onboard` for persistent files.
6. **No USB OTG host on stock kernel**: `extcon_iddig` has no GPIO wired and `CONFIG_USB_MTU3_DEBUG` is off. Do NOT implement wired USB OTG keyboard hacks or host-mode switching.
7. **FAT32 & USB mass storage safety**: `/mnt/onboard` is `vfat` (no exec bits; launch scripts via `/bin/sh`, Unix `LF` only). Always write atomically and `sync`; never leave open FDs on `/mnt/onboard` across USB gadget handoff.
8. **LM3630A dual-channel frontlight invariants**: On Clara BW, use `lm3630a_led`, `lm3630a_leda`, and `lm3630a_ledb` together; mix channels from the verified brightness anchors in `docs/hardware/kobo-clara-bw.md` and enforce `leda <= 251`, `ledb <= 254`, and relative total current `<= 1.08` (never write both channels as `255`). Never auto-select `mxc_msp430.0` or a nonexistent `color` node. For any nonzero target brightness that changes the master value, write `led` first, then `leda`, then `ledb`; at 0% brightness, a warmth-only change must not write either channel. To switch off or suspend, clear `leda`, then `ledb`, then `led`.
