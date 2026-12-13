## Target Hardware Guardrails (Kobo Clara BW)

Before modifying Bluetooth, input (`evdev`), frontlight, battery, suspend, or storage code, read `docs/hardware/kobo-clara-bw.md`.

Hard invariants (measured on device, do NOT assume standard desktop Linux):

1. **No kernel BlueZ stack**: `CONFIG_BT` is disabled. Never use raw HCI sockets or standard `org.bluez` bus name; talk to `com.kobo.mtk.bluedroid` on the **system** D-Bus.
2. **Kobo D-Bus bug (`hci0` mislabeled)**: `GetManagedObjects` reports `/org/bluez/hci0` under interface `"org.bluez.Device1"`. Always filter remote devices strictly by object path prefix `/org/bluez/hci0/dev_`.
3. **No `/dev/input/by-id`**: Only `/dev/input/by-path` exists. External keyboards appear dynamically as `/dev/input/event3+` via `/dev/uhid`.
4. **Tiny tmpfs on `/var/*`**: `/var/log` and `/var/lib` are **16 KB** tmpfs. Never write logs or persistent state there; use `/tmp` (219 MB) for scratch and `/mnt/onboard` for persistent files.
5. **No USB OTG host on stock kernel**: `extcon_iddig` has no GPIO wired and `CONFIG_USB_MTU3_DEBUG` is off. Do NOT implement wired USB OTG keyboard hacks or host-mode switching.
6. **FAT32 & USB mass storage safety**: `/mnt/onboard` is `vfat` (no exec bits; run scripts via `/bin/sh`). Always write atomically and `sync`; never leave open FDs on `/mnt/onboard` across USB gadget handoff.