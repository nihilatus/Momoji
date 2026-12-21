# 2026-12-21 `--probe-hw` 顯示／前光／電池／輸入裝置快照

> 情境：實機執行 `momoji --probe-hw`，取回 `.adds/momoji/probe.log` 原始輸出，於 2026-12-21 封存。
> 裝置／韌體：原始檔未直接印出韌體版號；本資料夾其餘紀錄的預設機型／韌體（Kobo Clara BW N365, FW 4.46.23852）見 [本資料夾 README](README.md)。
> 範圍：顯示（`native-hwtcon` backend、fbdev `finfo`／`vinfo`／channel）、LM3630A 前光、電池、輸入裝置（`event1`／`event2`）、時間配置（`[probe-time]`）。
> 事實權威為[硬體 SSOT](../kobo-clara-bw.md)；本檔只保存原始證據，不重複定義事實。

## 原始輸出

原文照錄、未改寫；僅以 Markdown 純文字區塊包覆，行尾維持 LF。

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

## 對照備註

- 顯示：`1072x1448`、32 bpp、`rotate=3`、channel 位移與 SSOT §4 的 framebuffer 幾何一致。
- 前光：`brightness=49%`、`warmth=42%` 對應 `raw=Some((49, 182, 173))`（`led`／`leda`／`ledb`）；混合公式見 [SSOT §4](../kobo-clara-bw.md#4-display-frontlight-power--suspend)。同次 Session A SSH 覆核（A5 段落）的三暫存器讀值亦為 `49`／`182`／`173`，兩份證據一致。
- 電池：`91%, chg=false` 與 Session A SSH 覆核 round 1 的 `capacity=91`、`status=Discharging` 為同一狀態。
- 輸入：`event1` 為 `cyttsp5_mt` 觸控（絕對座標，`x=0..1447`、`y=0..1071`，恰為面板 1448×1072 的原生範圍），`event2` 為 `bd71828-pwrkey` 電源鍵；節點語意見 [SSOT §3](../kobo-clara-bw.md#3-input--evdev--virtual-input-nodes)。`event0`（`gpio-keys`）不在 `--probe-hw` 輸出中，其 sysfs 證據見 [Session A SSH 紀錄](2026-12-21_ssh-kernelconfig-power-input-review.md) 的 A6 段落。
- 時間配置：`[probe-time]` 段落的 `diagnosis=kernel_tz_mismatch`——libc 時區偏移為 `+28800` 秒（UTC+8）、kernel 時區偏移為 `0`，`etc_localtime` 指向 `/etc/zoneinfo/Asia/Taipei`、`tz_env` 未設定；本段僅保存原始時間布局快照，不在此定義事實。
