# 2026-12-22 Wakeup Sources and GPIO Mapping Check

> Context: Read-only root-shell check over SSH to enumerate enabled `power/wakeup` sources and active GPIO lines on Kobo Clara BW.
> Device/FW: Kobo Clara BW N365, FW 4.46.23852 (firmware not printed in output).
> Scope: `/sys/power/wake_lock`, all `enabled` `power/wakeup` nodes under `/sys/devices/` and `/sys/class/`, `2-0024` I2C device name (`cyttsp5_i2c_adapter`), and `/sys/kernel/debug/gpio`.
> Authority: [Hardware SSOT](../kobo-clara-bw.md); this file keeps raw evidence only.
> Cleaning: Verbatim output; no MACs, keys, or private data.

## Raw transcript

```text
[root@kobo ~]# cat /sys/power/wake_lock

[root@kobo ~]# grep -rn "enabled" /sys/devices/ /sys/class/ 2>/dev/null | grep "power/wakeup"
/sys/devices/platform/gpio-keys/power/wakeup:1:enabled
/sys/devices/platform/1001e000.i2c/i2c-2/2-0024/power/wakeup:1:enabled
/sys/devices/platform/11211000.usb/power/wakeup:1:enabled
/sys/devices/platform/10019000.i2c/i2c-1/1-004b/bd71828-pwrkey.6.auto/power/wakeup:1:enabled
/sys/devices/platform/10019000.i2c/i2c-1/1-004b/bd70528-rtc.5.auto/power/wakeup:1:enabled
/sys/devices/platform/10019000.i2c/i2c-1/1-004b/bd71827-power.4.auto/power_supply/bd71827_ac/power/wakeup:1:enabled
/sys/devices/platform/10019000.i2c/i2c-1/1-004b/bd71827-power.4.auto/power_supply/bd71827_bat/power/wakeup:1:enabled
/sys/devices/platform/10019000.i2c/i2c-1/1-004b/bd71827-power.4.auto/power/wakeup:1:enabled
[root@kobo ~]# cat /sys/devices/platform/1001e000.i2c/i2c-2/2-0024/name
cyttsp5_i2c_adapter
[root@kobo ~]# cat /sys/kernel/debug/gpio
gpiochip1: GPIOs 393-395, parent: i2c/1-004b, bd71828-gpio, can sleep:
 gpio-393 (DVFS0               )
 gpio-394 (EPDEN               )
 gpio-395 (DVFS1               )

gpiochip0: GPIOs 396-511, parent: platform/1000b000.pinctrl, 1000b000.pinctrl:
 gpio-396 (                    |?                   ) out hi
 gpio-409 (                    |epdc-pmic-pwrall    ) out hi
 gpio-410 (                    |?                   ) out hi
 gpio-412 (                    |lm3630a_bl_hwen     ) out hi
 gpio-416 (                    |?                   ) in  hi IRQ
 gpio-423 (                    |vbus                ) out hi
 gpio-426 (                    |Hall                ) in  hi IRQ
 gpio-430 (                    |epdc-powerup        ) out lo
 gpio-432 (                    |epdc-pwrstat        ) in  lo
 gpio-434 (                    |epdc-vcom           ) out lo
 gpio-452 (                    |consys 3v3_en       ) out hi
 gpio-453 (                    |consys 1v8_en       ) out hi
 gpio-455 (                    |rohm,dvs-vsel       ) out lo
 gpio-456 (                    |rohm,dvs-vsel       ) out lo
 gpio-496 (                    |xon                 ) out lo
[root@kobo ~]#
```

## Summary

- `/sys/power/wake_lock` is empty at idle.
- Enabled `power/wakeup` sources: `gpio-keys` (Hall cover sensor `gpio-426`), `2-0024` (`cyttsp5_i2c_adapter`), `11211000.usb`, `bd71828-pwrkey`, `bd70528-rtc`, `bd71827_ac`, `bd71827_bat`, and parent `bd71827-power`.
- **No Bluetooth / MTK WMT / `stpbt` / `consys` wakeup source** is enabled or registered (`gpio-452 consys 3v3_en` and `gpio-453 consys 1v8_en` are output power-enable pins only, not wake IRQs).
- Notable GPIO lines in `/sys/kernel/debug/gpio`: `gpio-426` (`Hall`, `in hi IRQ`), `gpio-412` (`lm3630a_bl_hwen`), `gpio-409/430/432/434` (`epdc-*`), `gpio-496` (`xon`), `gpio-423` (`vbus`), `gpio-452/453` (`consys` rails), `gpio-393..395` (`bd71828-gpio` `DVFS0`/`EPDEN`/`DVFS1`).
