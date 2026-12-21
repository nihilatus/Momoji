# 2026-12-21 `--probe-hw` Display / Frontlight / Battery / Input Snapshot

> Context: Raw `.adds/momoji/probe.log` from running `momoji --probe-hw` on device, archived 2026-12-21.
> Device/FW: Firmware not printed in output; default test device (Kobo Clara BW N365, FW 4.46.23852) documented in [README](README.md).
> Scope: Display (`native-hwtcon`, fbdev `finfo`/`vinfo`/channels), LM3630A frontlight, battery, input devices (`event1`/`event2`), and `[probe-time]`.
> Authority: [Hardware SSOT](../kobo-clara-bw.md); this file keeps raw evidence only.

## Raw output

Verbatim output, LF line endings.

```text
[probe] Display screen: 1072x1448
[probe][display] backend=native-hwtcon
[probe][fbdev] finfo id="hwtcon" smem_len=6243328 type=0 visual=2 line_length=4288
[probe][fbdev] vinfo xres=1072 yres=1448 xres_virtual=1072 yres_virtual=1448 xoffset=0 yoffset=0 bits_per_pixel=32 grayscale=0 rotate=3
[probe][fbdev] channel red=(0,8,0) green=(8,8,0) blue=(16,8,0) transp=(24,8,0)
Frontlight: LM3630A dual channel; led=/sys/class/backlight/lm3630a_led/brightness (max 100), leda=/sys/class/backlight/lm3630a_leda/brightness (max 255), ledb=/sys/class/backlight/lm3630a_ledb/brightness (max 255); raw=Some((49, 182, 173)); brightness=49%, warmth=42%
BAT: /sys/class/power_supply/bd71827_bat/capacity (91%, chg=false)
/dev/input/event1 (cyttsp5_mt) T=1 P=1 K=0 uhid=0 x=0..1447 y=0..1071 sw=1 mx=1
/dev/input/event2 (bd71828-pwrkey) T=0 P=1 K=0 uhid=0
[probe-time] epoch_secs=1797815342 epoch_nanos=561710692 libc_offset_secs=28800 libc_wall=2026-12-21T09:09:02 kernel_tz_minuteswest=0 kernel_offset_secs=0 tz_env=<unset> etc_localtime=symlink->/etc/zoneinfo/Asia/Taipei diagnosis=kernel_tz_mismatch
```

## Cross-check notes

- Display: `1072x1448`, 32 bpp, `rotate=3`, and channel offsets match SSOT §4.
- Frontlight: `brightness=49%`, `warmth=42%` mapped to `raw=Some((49, 182, 173))` (`led`/`leda`/`ledb`), matching Session A (A5).
- Battery: `91%, chg=false` matches Session A round 1 (`capacity=91`, `status=Discharging`).
- Input: `event1` (`cyttsp5_mt`, `x=0..1447`, `y=0..1071`, `sw=1 mx=1`, `P=1`) and `event2` (`bd71828-pwrkey`); see [SSOT §3](../kobo-clara-bw.md#3-input--evdev--virtual-input-nodes). `event0` (`gpio-keys`) is not printed by `--probe-hw`; see [Session A](2026-12-21_ssh-kernelconfig-power-input-review.md) A6.
- Time layout: `[probe-time]` reports `diagnosis=kernel_tz_mismatch` (`libc_offset_secs=28800`, `kernel_tz_minuteswest=0`, `etc_localtime` -> `/etc/zoneinfo/Asia/Taipei`, `tz_env` unset); see SSOT §1.
