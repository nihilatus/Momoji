# 2026-12-21 Debug Black-Box Sleep-Cycle Capture (Two Runs)

> Context: Launched via NickelMenu `Momoji Debug` (`debug_momoji.sh`). Two full start -> power-key sleep -> wake -> exit cycles (12:50 and 12:58, separated by a reboot; script appends to `crash_repro.log`). Run 1 woke immediately after retry succeeded; Run 2 waited until frontlight turned off before waking.
> Device/FW: Kobo Clara BW N365, FW 4.46.23852 (default test device; firmware not printed in output).
> Scope: Momoji suspend/soft-sleep retry/wake sequence plus filtered `dmesg` (`DMESG FILTERED` / `DMESG TAIL 60`): `hwtcon_wakelock` (`EBUSY`) and `hwtcon_fb_suspend xon off timer pending` (`EPERM`), `PM: resume of devices complete` / `PM: suspend exit`, `cyttsp5` `gSleep_Mode_Suspend:1`, `sy7636` I2C reg4 wake retries, transient `thermal_zone0 (-1)`, and `lm3630a` FL PWR/EN toggles.
> Authority: [Hardware SSOT](../kobo-clara-bw.md); this file keeps raw evidence only.
> Cleaning: Verbatim output, LF line endings. No MACs, keys, keyboard names, or draft text (scanned); process names, touch coordinates, and kernel paths kept verbatim. `dmesg` sections are script-filtered (not full ring buffer), and kernel monotonic timestamps freeze during suspend.

## Raw output

```text
========================================
=== START Mon Dec 21 12:50:59 CST 2026 ===
--- UPTIME ---
 12:50:59 up  2:18,  0 users,  load average: 5.13, 5.08, 4.81
--- PSTORE (前次 Kernel Crash 痕跡) ---
(no pstore)
--- BACKLIGHT BEFORE ---
leda=174 ledb=174
--- MEM BEFORE ---
MemTotal:         448932 kB
MemFree:          212480 kB
MemAvailable:     329840 kB
Buffers:           35160 kB
Cached:           102288 kB
SwapTotal:             0 kB
SwapFree:              0 kB
--- PS BEFORE ---
   44 root      0:00 [watchdogd]
   94 root      0:00 [btif_rxd]
  359 root      0:00 /usr/local/Kobo/hindenburg
  360 root      0:54 /usr/local/Kobo/nickel -platform kobo -skipFontLoad
  921 root      0:00 {sickel-launcher} /bin/sh /usr/local/Kobo/sickel-launcher.sh
  922 root      0:00 /usr/local/Kobo/sickel -platform kobo:noscreen
 1003 root      0:00 [mtk_stp_btm]
 1079 root      0:00 {mtkbtd-launcher} /bin/sh /usr/local/Kobo/mtkbtd-launcher.sh
 1080 root      0:01 /usr/local/Kobo/mtkbtd -skipFontLoad -platform kobo:noscreen --debug
 1082 root      0:03 /usr/bin/btservice
 2974 root      0:00 /bin/sh /mnt/onboard/.adds/momoji/debug_momoji.sh
--- PS AFTER STOP ---
   44 root      0:00 [watchdogd]
   94 root      0:00 [btif_rxd]
 1003 root      0:00 [mtk_stp_btm]
 1079 root      0:00 {mtkbtd-launcher} /bin/sh /usr/local/Kobo/mtkbtd-launcher.sh
 1080 root      0:01 /usr/local/Kobo/mtkbtd -skipFontLoad -platform kobo:noscreen --debug
 1082 root      0:03 /usr/bin/btservice
 2974 root      0:00 /bin/sh /mnt/onboard/.adds/momoji/debug_momoji.sh
--- LAUNCHING: /mnt/onboard/.adds/momoji/momoji  ---
[momoji] Starting standalone Writer Deck (base=/mnt/onboard/.adds/momoji, screen=1072x1448)
[HB up=8301.33s pid=3029 rss=7284kB MemFree:251672 MemAvailable:369584 leda=174 ledb=174]
[input] Exclusive EVIOCGRAB acquired on /dev/input/event1 (cyttsp5_mt)
[input] Power key Exclusive EVIOCGRAB acquired on /dev/input/event1 (cyttsp5_mt)
[input] Touchscreen Exclusive EVIOCGRAB acquired on /dev/input/event1 (cyttsp5_mt)
[input] Exclusive EVIOCGRAB acquired on /dev/input/event2 (bd71828-pwrkey)
[input] Power key Exclusive EVIOCGRAB acquired on /dev/input/event2 (bd71828-pwrkey)
[font] Loaded NotoSerifJP-VF.ttf (13256 KB)
[font] Loaded NotoSansJP-VF.ttf (9365 KB)
[font] Loaded KleeOne-Regular.ttf (8519 KB)
[ime] mmap-loaded Mozc dictionary (2672 POS entries)
[input] Sysfs event0 appeared: name="gpio-keys" uhid=0 dev_exists=1 target=../../devices/platform/ntx_event0/input/input0/event0
[input] Sysfs event1 appeared: name="cyttsp5_mt" uhid=0 dev_exists=1 target=../../devices/platform/1001e000.i2c/i2c-2/2-0024/input/input1/event1
[input] Sysfs event2 appeared: name="bd71828-pwrkey" uhid=0 dev_exists=1 target=../../devices/platform/10019000.i2c/i2c-1/1-004b/bd71828-pwrkey.6.auto/input/input2/event2
[touch] native=(982,1412) logical=(982,1412) orient=0 ctx=Editor => MenuTrigger refresh=QualityGc16
[touch] native=(995,1402) logical=(995,1402) orient=0 ctx=OverlayMenu => Menu(CloseMenu) refresh=ForceFull
[input] Power key released on /dev/input/event2 (EVIOCGRAB)
[sleep] Entering Momoji sleep...
[hw] suspend_frontlight: saved b=45% (raw=Some(45)), w=48% (raw=None), channels=(Some(45), Some(174), Some(174))
[bt-suspend] prepare_suspend result=Acked (timeout=4000ms)
[sleep] /sys/power/state attempt 1 failed: Operation not permitted (os error 1)
[sleep] /sys/power/state attempt 2 failed: Operation not permitted (os error 1)
[sleep] /sys/power/state attempt 3 failed: Operation not permitted (os error 1)
[sleep] Kernel suspend-to-RAM unavailable (Operation not permitted (os error 1)), holding in soft sleep
[HB up=8316.39s pid=3029 rss=20428kB MemFree:235524 MemAvailable:361648 leda=0 ledb=0]
[sleep] Woke from kernel suspend-to-RAM (after soft-sleep retry)
[input] Power key released on /dev/input/event2 (EVIOCGRAB)
[hw] resume_frontlight: target=(b=45%, w=48%) -> actual=(b=45%, w=48%)
[wake] Post-wake keyboard probe: existing=None evdev_connected=false
[bt-wake] Scheduled OnWake (sleep_epoch=2, evdev=false, cancel_late_suspend=false)
[bt-wake] powered=false any_connected=false agent_re_registered=false
[bt-wake] health: powered=false any_connected=false agent_re_registered=false evdev=false
[touch] native=(999,1384) logical=(999,1384) orient=0 ctx=Editor => MenuTrigger refresh=QualityGc16
[touch] native=(808,1163) logical=(808,1163) orient=0 ctx=OverlayMenu => Menu(ArmExitConfirm) refresh=QualityGc16
[touch] native=(826,1151) logical=(826,1151) orient=0 ctx=OverlayMenu => Menu(ConfirmExit) refresh=None
[shutdown] Final persistence outcome: manuscript=Saved, configuration=Saved, ime_learning=Saved
[bt-suspend] prepare_suspend result=Acked (timeout=4000ms)
[bt-shutdown] suspend=Acked worker_exited=true
[momoji] Exit reason=ReturnToKobo, Bluetooth activated=false
[momoji] Returning to Kobo...  Rebooting cleanly...
[HB up=8331.56s pid=3029 rss=? MemFree:241624 MemAvailable:368200 leda=174 ledb=174]
=== EXIT code=0 Mon Dec 21 12:51:32 CST 2026 ===
--- UPTIME AFTER ---
 12:51:32 up  2:18,  0 users,  load average: 5.34, 5.13, 4.84
--- BACKLIGHT AFTER ---
leda=174 ledb=174
--- MEM AFTER ---
MemTotal:         448932 kB
MemFree:          241712 kB
MemAvailable:     368288 kB
Buffers:           35160 kB
Cached:           111492 kB
SwapTotal:             0 kB
SwapFree:              0 kB
--- PS AFTER EXIT ---
   44 root      0:00 [watchdogd]
   94 root      0:00 [btif_rxd]
 1003 root      0:00 [mtk_stp_btm]
 1079 root      0:00 {mtkbtd-launcher} /bin/sh /usr/local/Kobo/mtkbtd-launcher.sh
 1080 root      0:01 /usr/local/Kobo/mtkbtd -skipFontLoad -platform kobo:noscreen --debug
 1082 root      0:03 /usr/bin/btservice
 2974 root      0:00 /bin/sh /mnt/onboard/.adds/momoji/debug_momoji.sh
--- DMESG FILTERED ---
[ 2587.803513] .(0)[2936:hci_thread][MTK-BT] BT_open: STP is ready!
[ 2587.803521] .(0)[2936:hci_thread][BTFWLOG]bt_state_notify: g_bt_on 0, on_off 255
[ 2590.173934] .(0)[1093:bt_jni_workqueu][MTK-BT] BT_close: major 192 minor 0 (pid 1093)
[ 2590.173955] .(0)[1093:bt_jni_workqueu][BTFWLOG]bt_state_notify: g_bt_on 255, on_off 0
[ 2590.173962] .(0)[1093:bt_jni_workqueu][BTFWLOG]bt_state_notify: BT func off, no need to send hci cmd
[ 2590.173989] .(0)[1093:bt_jni_workqueu][HIF-SDIO][I]mtk_wcn_wmt_func_ctrl:wmt-exp: OPID(4) type(0) start
[ 2590.174204] .(0)[1093:bt_jni_workqueu][STP-PSM] [I]_stp_psm_do_wait: STP is waiting state for ACT, i=1, state = 3
[ 2590.209379] .(0)[1093:bt_jni_workqueu][STP-PSM] [I]_stp_psm_do_wait: +Total waits for ACT takes 35161 usec
[ 2590.210007] .(0)[1093:bt_jni_workqueu][HIF-SDIO][I]mtk_wcn_wmt_func_ctrl:OPID(4) type(0) ok
[ 2590.210024] .(0)[1093:bt_jni_workqueu][MTK-BT] BT_close: WMT turn off BT OK!
[ 2590.212580] -(0)[1087:linuxbt_msg_rec]mtk_axi_interrupt: 14 callbacks suppressed
[ 2590.212597] -(0)[1087:linuxbt_msg_rec][wlan] In HIF ISR.
[ 2596.405799] .(0)[2640:kworker/0:3][connlog] bt_fw emi ring is empty!!
[ 2608.807127] .(0)[3029:momoji]/home/william/bsp/github/MTKNetronix/BSP/src/kernel/linux/v4.9/drivers/video/backlight/lm3630a_bl.c(1730) lm3630a_update_status(0)
[ 2608.807146] .(0)[3029:momoji][_lm3630a_set_FL-1291] led A c=0,b=0, led B c=0,b=0
[ 2608.807151] .(0)[3029:momoji]_lm3630a_set_FL_1314():FL EN [OFF] 
[ 2608.807171] .(0)[3029:momoji]_lm3630a_set_FL_1317():FL PWR [OFF] 
[ 2610.024695] .(0)[3029:momoji]lm3630a_bank_a_update_status_375(): Hiber FL EN [OFF] 
[ 2610.024712] .(0)[3029:momoji]lm3630a_bank_a_update_status_379(): Hiber FL PWR[OFF] 
[ 2610.031844] .(0)[3029:momoji][HWTCON ERR]hwtcon_fb_suspend xon off timer pending ! @hwtcon_fb_suspend,2248
[ 2610.032925] .(0)[3029:momoji]PM: Device 14000000.hwtcon failed to suspend: error -1
[ 2610.044152] .(0)[3029:momoji]lm3630a_bank_a_update_status_446():FL PWR [ON] 
[ 2610.044186] .(0)[3029:momoji]lm3630a_bank_a_update_status_450():FL EN [ON] 
[ 2610.617571] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: phase: [map:ff87ffff] [maxlen:19] [final:6]
[ 2610.617600] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: Final pad delay: 6
[ 2610.630624] .(0)[3029:momoji]lm3630a_bank_a_update_status_375(): Hiber FL EN [OFF] 
[ 2610.630641] .(0)[3029:momoji]lm3630a_bank_a_update_status_379(): Hiber FL PWR[OFF] 
[ 2610.637685] .(0)[3029:momoji]lm3630a_bank_a_update_status_446():FL PWR [ON] 
[ 2610.637708] .(0)[3029:momoji]lm3630a_bank_a_update_status_450():FL EN [ON] 
[ 2611.118187] .(0)[142:mmcqd/0]PM: Syncing filesystems ... 
[ 2611.207531] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: phase: [map:ff87ffff] [maxlen:19] [final:6]
[ 2611.207565] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: Final pad delay: 6
[ 2611.220702] .(0)[3029:momoji]lm3630a_bank_a_update_status_375(): Hiber FL EN [OFF] 
[ 2611.220718] .(0)[3029:momoji]lm3630a_bank_a_update_status_379(): Hiber FL PWR[OFF] 
[ 2611.226905] .(0)[3029:momoji][HWTCON ERR]hwtcon_fb_suspend xon off timer pending ! @hwtcon_fb_suspend,2248
[ 2611.227987] .(0)[3029:momoji]PM: Device 14000000.hwtcon failed to suspend: error -1
[ 2611.232179] .(0)[3029:momoji]lm3630a_bank_a_update_status_446():FL PWR [ON] 
[ 2611.232198] .(0)[3029:momoji]lm3630a_bank_a_update_status_450():FL EN [ON] 
[ 2618.447619] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: phase: [map:ff87ffff] [maxlen:19] [final:6]
[ 2618.447642] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: Final pad delay: 6
[ 2626.431413] .(0)[3029:momoji]lm3630a_bank_a_update_status_375(): Hiber FL EN [OFF] 
[ 2626.431429] .(0)[3029:momoji]lm3630a_bank_a_update_status_379(): Hiber FL PWR[OFF] 
[ 2626.467152] .(0)[3029:momoji]lm3630a_bank_a_update_status_446():FL PWR [ON] 
[ 2626.467187] .(0)[3029:momoji]lm3630a_bank_a_update_status_450():FL EN [ON] 
[ 2627.620847] .(0)[3029:momoji]/home/william/bsp/github/MTKNetronix/BSP/src/kernel/linux/v4.9/drivers/video/backlight/lm3630a_bl.c(1730) lm3630a_update_status(45)
[ 2627.620870] .(0)[3029:momoji][_lm3630a_set_FL-1291] led A c=1,b=174, led B c=3,b=174
[ 2631.438488] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: phase: [map:ff87ffff] [maxlen:19] [final:6]
[ 2631.438516] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: Final pad delay: 6
[ 2632.344389] .(0)[3029:momoji]/home/william/bsp/github/MTKNetronix/BSP/src/kernel/linux/v4.9/drivers/video/backlight/lm3630a_bl.c(1730) lm3630a_update_status(45)
[ 2632.344409] .(0)[3029:momoji][_lm3630a_set_FL-1291] led A c=1,b=174, led B c=3,b=174
--- DMESG TAIL 60 ---
[ 2626.451757] .(0)[3029:momoji]gpio-keys gpio-keys: LINE = 414, state: 0,gpioval=0
[ 2626.451768] .(0)[3029:momoji]gpio-keys gpio-keys: skipped report the same irq=58,state=0
[ 2626.458410] .(0)[3029:momoji]of_get_named_gpiod_flags: parsed 'gpio_scl' property of node '/i2c@11007000[0]' - status (0)
[ 2626.458454] .(0)[3029:momoji]of_get_named_gpiod_flags: parsed 'gpio_sda' property of node '/i2c@11007000[0]' - status (0)
[ 2626.458514] .(0)[3029:momoji]sy7636 0-0062: Unable to write SY7636 reg4 via I2C after waked! retry ...
[ 2626.460001] .(0)[3029:momoji]of_get_named_gpiod_flags: parsed 'gpio_scl' property of node '/i2c@11007000[0]' - status (0)
[ 2626.460033] .(0)[3029:momoji]of_get_named_gpiod_flags: parsed 'gpio_sda' property of node '/i2c@11007000[0]' - status (0)
[ 2626.460086] .(0)[3029:momoji]sy7636 0-0062: Unable to write SY7636 reg4 via I2C after waked! retry ...
[ 2626.461403] .(0)[3029:momoji]of_get_named_gpiod_flags: parsed 'gpio_scl' property of node '/i2c@11007000[0]' - status (0)
[ 2626.461434] .(0)[3029:momoji]of_get_named_gpiod_flags: parsed 'gpio_sda' property of node '/i2c@11007000[0]' - status (0)
[ 2626.461484] .(0)[3029:momoji]sy7636 0-0062: Unable to write SY7636 reg4 via I2C after waked! retry ...
[ 2626.467152] .(0)[3029:momoji]lm3630a_bank_a_update_status_446():FL PWR [ON] 
[ 2626.467187] .(0)[3029:momoji]lm3630a_bank_a_update_status_450():FL EN [ON] 
[ 2626.539277] .(0)[3029:momoji][cyttsp5_core_resume_4897] gSleep_Mode_Suspend:1 
[ 2626.540245] .(0)[3029:momoji][cyttsp5_core_resume_4900] set rst high
[ 2626.541336] .(0)[3029:momoji]PM: resume of devices complete after 93.307 msecs
[ 2626.543108] .(0)[3029:momoji]PM: Finishing wakeup.
[ 2626.543122] .(0)[227:mdpd]Restarting tasks ... 
[ 2626.544682] .(0)[227:mdpd][VCU][1][0] wait event return -512 @vcu_ipi_get
[ 2626.545582] done.
[ 2626.545595] .(0)[3029:momoji][CMDQ]cmdq_core_resume_notifier
[ 2626.545684] .(0)[3029:momoji]thermal thermal_zone0: failed to read out thermal zone (-1)
[ 2626.545847] .(0)[3029:momoji]PM: suspend exit 2026-12-21 04:51:25.660116332 UTC
[ 2626.980944] .(0)[2120:kworker/0:1]bd71827-power bd_work_callback():soc(c=90,v=90,clamp_soc=90),vbat(stat=(32,2),v=4072000,vmin=4072000),vsys(v=4071000,vmin=4070000),curr=-11914(avg=-263074),cc=98232876,dcap=1658,fcap=1657
[ 2627.598786] .(0)[3090:kworker/u2:2]thermal thermal_zone0: failed to read out thermal zone (-1)
[ 2627.620847] .(0)[3029:momoji]/home/william/bsp/github/MTKNetronix/BSP/src/kernel/linux/v4.9/drivers/video/backlight/lm3630a_bl.c(1730) lm3630a_update_status(45)
[ 2627.620870] .(0)[3029:momoji][_lm3630a_set_FL-1291] led A c=1,b=174, led B c=3,b=174
[ 2628.639169] .(0)[3090:kworker/u2:2]thermal thermal_zone0: failed to read out thermal zone (-1)
[ 2629.985873] .(0)[101:irq/48-2-0024]Interrupt(174)
[ 2629.985910] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=11 00 01 4B 0D 01 40 00 A0 68 05 48 00 01 00 00 00 
[ 2629.985916] .(0)[101:irq/48-2-0024]
[ 2630.159543] .(0)[101:irq/48-2-0024]Interrupt(175)
[ 2630.159579] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=11 00 01 FB 0D 01 80 00 60 68 05 48 00 01 00 00 00 
[ 2630.159585] .(0)[101:irq/48-2-0024]
[ 2630.164458] .(0)[101:irq/48-2-0024]Interrupt(176)
[ 2630.164493] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=07 00 01 05 0E 00 C0 
[ 2630.164499] .(0)[101:irq/48-2-0024]
[ 2630.319984] .(0)[14:kworker/u3:0]sy7636_get_temperature():temperature = 23,reg=0x17
[ 2631.173440] .(0)[101:irq/48-2-0024]Interrupt(177)
[ 2631.173472] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=11 00 01 06 12 01 00 00 A0 8B 04 07 01 01 00 00 00 
[ 2631.173476] .(0)[101:irq/48-2-0024]
[ 2631.283082] .(0)[101:irq/48-2-0024]Interrupt(178)
[ 2631.283117] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=11 00 01 76 12 01 40 00 60 8B 04 07 01 01 00 00 00 
[ 2631.283123] .(0)[101:irq/48-2-0024]
[ 2631.289274] .(0)[101:irq/48-2-0024]Interrupt(179)
[ 2631.289305] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=07 00 01 80 12 00 80 
[ 2631.289311] .(0)[101:irq/48-2-0024]
[ 2631.438488] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: phase: [map:ff87ffff] [maxlen:19] [final:6]
[ 2631.438516] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: Final pad delay: 6
[ 2631.938378] .(0)[101:irq/48-2-0024]Interrupt(180)
[ 2631.938400] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=11 00 01 13 15 01 C0 00 A0 7F 04 F5 00 01 00 00 00 
[ 2631.938403] .(0)[101:irq/48-2-0024]
[ 2632.048603] .(0)[101:irq/48-2-0024]Interrupt(181)
[ 2632.048624] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=11 00 01 83 15 01 00 00 60 7F 04 F5 00 01 00 00 00 
[ 2632.048627] .(0)[101:irq/48-2-0024]
[ 2632.054042] .(0)[101:irq/48-2-0024]Interrupt(182)
[ 2632.054060] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=07 00 01 8C 15 00 40 
[ 2632.054064] .(0)[101:irq/48-2-0024]
[ 2632.344389] .(0)[3029:momoji]/home/william/bsp/github/MTKNetronix/BSP/src/kernel/linux/v4.9/drivers/video/backlight/lm3630a_bl.c(1730) lm3630a_update_status(45)
[ 2632.344409] .(0)[3029:momoji][_lm3630a_set_FL-1291] led A c=1,b=174, led B c=3,b=174
=== END CAPTURE (action=reboot) ===
========================================
=== START Mon Dec 21 12:58:08 CST 2026 ===
--- UPTIME ---
 12:58:08 up 6 min,  0 users,  load average: 5.13, 3.80, 1.80
--- PSTORE (前次 Kernel Crash 痕跡) ---
(no pstore)
--- BACKLIGHT BEFORE ---
leda=174 ledb=174
--- MEM BEFORE ---
MemTotal:         448932 kB
MemFree:          227884 kB
MemAvailable:     320904 kB
Buffers:           11360 kB
Cached:           101972 kB
SwapTotal:             0 kB
SwapFree:              0 kB
--- PS BEFORE ---
   44 root      0:00 [watchdogd]
   94 root      0:00 [btif_rxd]
  356 root      0:00 /usr/local/Kobo/hindenburg
  357 root      0:18 /usr/local/Kobo/nickel -platform kobo -skipFontLoad
  924 root      0:00 {sickel-launcher} /bin/sh /usr/local/Kobo/sickel-launcher.sh
  925 root      0:00 /usr/local/Kobo/sickel -platform kobo:noscreen
 1001 root      0:00 [mtk_stp_btm]
 1313 root      0:00 /bin/sh /mnt/onboard/.adds/momoji/debug_momoji.sh
--- PS AFTER STOP ---
   44 root      0:00 [watchdogd]
   94 root      0:00 [btif_rxd]
 1001 root      0:00 [mtk_stp_btm]
 1313 root      0:00 /bin/sh /mnt/onboard/.adds/momoji/debug_momoji.sh
--- LAUNCHING: /mnt/onboard/.adds/momoji/momoji  ---
[momoji] Starting standalone Writer Deck (base=/mnt/onboard/.adds/momoji, screen=1072x1448)
[HB up=387.33s pid=1401 rss=716kB MemFree:279060 MemAvailable:372636 leda=174 ledb=174]
[input] Exclusive EVIOCGRAB acquired on /dev/input/event1 (cyttsp5_mt)
[input] Power key Exclusive EVIOCGRAB acquired on /dev/input/event1 (cyttsp5_mt)
[input] Touchscreen Exclusive EVIOCGRAB acquired on /dev/input/event1 (cyttsp5_mt)
[input] Exclusive EVIOCGRAB acquired on /dev/input/event2 (bd71828-pwrkey)
[input] Power key Exclusive EVIOCGRAB acquired on /dev/input/event2 (bd71828-pwrkey)
[font] Loaded NotoSerifJP-VF.ttf (13256 KB)
[font] Loaded NotoSansJP-VF.ttf (9365 KB)
[font] Loaded KleeOne-Regular.ttf (8519 KB)
[ime] mmap-loaded Mozc dictionary (2672 POS entries)
[input] Sysfs event0 appeared: name="gpio-keys" uhid=0 dev_exists=1 target=../../devices/platform/ntx_event0/input/input0/event0
[input] Sysfs event1 appeared: name="cyttsp5_mt" uhid=0 dev_exists=1 target=../../devices/platform/1001e000.i2c/i2c-2/2-0024/input/input1/event1
[input] Sysfs event2 appeared: name="bd71828-pwrkey" uhid=0 dev_exists=1 target=../../devices/platform/10019000.i2c/i2c-1/1-004b/bd71828-pwrkey.6.auto/input/input2/event2
[touch] native=(996,1414) logical=(996,1414) orient=0 ctx=Editor => MenuTrigger refresh=QualityGc16
[touch] native=(761,743) logical=(761,743) orient=0 ctx=OverlayMenu => Menu(SetDirection(Horizontal)) refresh=QualityGc16
[touch] native=(458,860) logical=(458,860) orient=0 ctx=OverlayMenu => Menu(SetOrientation(Landscape90)) refresh=ForceFull
[touch] native=(542,611) logical=(611,529) orient=90 ctx=OverlayMenu => Menu(SetDirection(VerticalRl)) refresh=QualityGc16
[touch] native=(415,445) logical=(445,656) orient=90 ctx=OverlayMenu => Menu(SetOrientation(Portrait0)) refresh=ForceFull
[touch] native=(931,297) logical=(931,297) orient=0 ctx=OverlayMenu => Menu(CloseMenu) refresh=ForceFull
[touch] native=(993,1394) logical=(993,1394) orient=0 ctx=Editor => MenuTrigger refresh=QualityGc16
[touch] native=(872,1308) logical=(872,1308) orient=0 ctx=OverlayMenu => Menu(CloseMenu) refresh=ForceFull
[input] Power key released on /dev/input/event2 (EVIOCGRAB)
[sleep] Entering Momoji sleep...
[hw] suspend_frontlight: saved b=45% (raw=Some(45)), w=48% (raw=None), channels=(Some(45), Some(174), Some(174))
[bt-suspend] prepare_suspend result=Acked (timeout=4000ms)
[sleep] /sys/power/state attempt 1 failed: Resource busy (os error 16)
[sleep] /sys/power/state attempt 2 failed: Operation not permitted (os error 1)
[sleep] /sys/power/state attempt 3 failed: Operation not permitted (os error 1)
[sleep] Kernel suspend-to-RAM unavailable (Operation not permitted (os error 1)), holding in soft sleep
[HB up=402.96s pid=1401 rss=20356kB MemFree:262376 MemAvailable:364576 leda=0 ledb=0]
[sleep] Woke from kernel suspend-to-RAM (after soft-sleep retry)
[input] Power key released on /dev/input/event2 (EVIOCGRAB)
[HB up=425.91s pid=1401 rss=20364kB MemFree:262616 MemAvailable:364816 leda=0 ledb=0]
[hw] resume_frontlight: target=(b=45%, w=48%) -> actual=(b=45%, w=48%)
[wake] Post-wake keyboard probe: existing=None evdev_connected=false
[bt-wake] Scheduled OnWake (sleep_epoch=2, evdev=false, cancel_late_suspend=false)
[bt-wake] powered=false any_connected=false agent_re_registered=false
[bt-wake] health: powered=false any_connected=false agent_re_registered=false evdev=false
[touch] native=(989,1412) logical=(989,1412) orient=0 ctx=Editor => MenuTrigger refresh=QualityGc16
[touch] native=(826,1137) logical=(826,1137) orient=0 ctx=OverlayMenu => Menu(ArmExitConfirm) refresh=QualityGc16
[touch] native=(833,1147) logical=(833,1147) orient=0 ctx=OverlayMenu => Menu(ConfirmExit) refresh=None
[shutdown] Final persistence outcome: manuscript=Saved, configuration=Saved, ime_learning=Saved
[bt-suspend] prepare_suspend result=Acked (timeout=4000ms)
[bt-shutdown] suspend=Acked worker_exited=true
[momoji] Exit reason=ReturnToKobo, Bluetooth activated=false
[momoji] Returning to Kobo...  Rebooting cleanly...
=== EXIT code=0 Mon Dec 21 12:58:56 CST 2026 ===
--- UPTIME AFTER ---
 12:58:56 up 7 min,  0 users,  load average: 5.11, 3.96, 1.94
--- BACKLIGHT AFTER ---
leda=174 ledb=174
--- MEM AFTER ---
MemTotal:         448932 kB
MemFree:          268524 kB
MemAvailable:     371176 kB
Buffers:           11392 kB
Cached:           111552 kB
SwapTotal:             0 kB
SwapFree:              0 kB
--- PS AFTER EXIT ---
   44 root      0:00 [watchdogd]
   94 root      0:00 [btif_rxd]
 1001 root      0:00 [mtk_stp_btm]
 1313 root      0:00 /bin/sh /mnt/onboard/.adds/momoji/debug_momoji.sh
--- DMESG FILTERED ---
[  176.185257] .(0)[357:nickel][_lm3630a_set_FL-1291] led A c=1,b=170, led B c=3,b=171
[  176.233022] .(0)[357:nickel][_lm3630a_set_FL-1291] led A c=1,b=171, led B c=3,b=173
[  176.264019] .(0)[357:nickel][_lm3630a_set_FL-1291] led A c=1,b=172, led B c=3,b=173
[  176.296125] .(0)[357:nickel][_lm3630a_set_FL-1291] led A c=1,b=173, led B c=3,b=173
[  176.328234] .(0)[357:nickel][_lm3630a_set_FL-1291] led A c=1,b=173, led B c=3,b=174
[  176.360075] .(0)[357:nickel][_lm3630a_set_FL-1291] led A c=1,b=173, led B c=3,b=174
[  176.393019] .(0)[357:nickel][_lm3630a_set_FL-1291] led A c=1,b=174, led B c=3,b=174
[  176.603361] .(0)[1004:mtk_wmtd][WMT-IC][I]mtk_wcn_soc_rom_patch_dwn:[RomPatch]BTime=20201021154247,HVer=0x8a00,SVer=0x8a00,Platform=ALPS
[  176.603388] .(0)[1004:mtk_wmtd][WMT-IC][I]mtk_wcn_soc_rom_patch_dwn:[Rom Patch]Name=soc2_1_ram_bt_2_1_hdr.bin,EmiOffset=0x110000,Size=0x9bffc
[  176.607332] .(0)[1004:mtk_wmtd][WMT-IC][I]mtk_wcn_soc_rom_patch_dwn:[RomPatch]BTime=201021154107000,HVer=0x8a00,SVer=0x8a00,Platform=ALPS
[  176.608144] .(0)[1004:mtk_wmtd][WMT-IC][I]mtk_wcn_soc_rom_patch_dwn:[RomPatch]BTime=201021154107000,HVer=0x8a00,SVer=0x8a00,Platform=ALPS
[  176.711871] .(0)[1004:mtk_wmtd][STP-BTIF][I]mtk_wcn_consys_stp_btif_tx:recovered,len(1000),retry_left(8)
[  176.745313] .(0)[1004:mtk_wmtd][WMT-IC][I]mtk_wcn_soc_sw_init:bt_tssi_from_wifi=0, bt_tssi_target=0
[  177.900421] .(0)[102:kworker/0:2][connlog] bt_fw emi ring is empty!!
[  207.847479] .(0)[42:kworker/0:1][connlog] bt_fw emi ring is empty!!
[  245.469505] .(0)[102:kworker/0:2][connlog] bt_fw emi ring is empty!!
[  275.477532] .(0)[42:kworker/0:1][connlog] bt_fw emi ring is empty!!
[  300.007592] .(0)[102:kworker/0:2][connlog] bt_fw emi ring is empty!!
[  335.493663] .(0)[1299:kworker/0:3][connlog] bt_fw emi ring is empty!!
[  365.501021] .(0)[4:kworker/0:0][connlog] bt_fw emi ring is empty!!
[  384.233749] .(0)[4:kworker/0:0][connlog] bt_fw emi ring is empty!!
[  399.730247] .(0)[1401:momoji]/home/william/bsp/github/MTKNetronix/BSP/src/kernel/linux/v4.9/drivers/video/backlight/lm3630a_bl.c(1730) lm3630a_update_status(0)
[  399.730266] .(0)[1401:momoji][_lm3630a_set_FL-1291] led A c=0,b=0, led B c=0,b=0
[  399.730271] .(0)[1401:momoji]_lm3630a_set_FL_1314():FL EN [OFF] 
[  399.730292] .(0)[1401:momoji]_lm3630a_set_FL_1317():FL PWR [OFF] 
[  400.661075] .(0)[1401:momoji]active wakeup source: hwtcon_wakelock
[  401.078721] .(0)[1401:momoji]lm3630a_bank_a_update_status_375(): Hiber FL EN [OFF] 
[  401.078737] .(0)[1401:momoji]lm3630a_bank_a_update_status_379(): Hiber FL PWR[OFF] 
[  401.085258] .(0)[1401:momoji][HWTCON ERR]hwtcon_fb_suspend xon off timer pending ! @hwtcon_fb_suspend,2248
[  401.086338] .(0)[1401:momoji]PM: Device 14000000.hwtcon failed to suspend: error -1
[  401.098839] .(0)[1401:momoji]lm3630a_bank_a_update_status_446():FL PWR [ON] 
[  401.098867] .(0)[1401:momoji]lm3630a_bank_a_update_status_450():FL EN [ON] 
[  401.670666] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: phase: [map:ff87ffff] [maxlen:19] [final:6]
[  401.670689] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: Final pad delay: 6
[  401.683495] .(0)[1401:momoji]lm3630a_bank_a_update_status_375(): Hiber FL EN [OFF] 
[  401.683507] .(0)[1401:momoji]lm3630a_bank_a_update_status_379(): Hiber FL PWR[OFF] 
[  401.691003] .(0)[1401:momoji]lm3630a_bank_a_update_status_446():FL PWR [ON] 
[  401.691013] .(0)[1401:momoji]lm3630a_bank_a_update_status_450():FL EN [ON] 
[  401.880118] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: phase: [map:ff87ffff] [maxlen:19] [final:6]
[  401.880141] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: Final pad delay: 6
[  416.890310] .(0)[1401:momoji]lm3630a_bank_a_update_status_375(): Hiber FL EN [OFF] 
[  416.890326] .(0)[1401:momoji]lm3630a_bank_a_update_status_379(): Hiber FL PWR[OFF] 
[  416.927881] .(0)[1401:momoji]lm3630a_bank_a_update_status_446():FL PWR [ON] 
[  416.927915] .(0)[1401:momoji]lm3630a_bank_a_update_status_450():FL EN [ON] 
[  417.179420] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: phase: [map:ff87ffff] [maxlen:19] [final:6]
[  417.179443] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: Final pad delay: 6
[  418.073093] .(0)[1401:momoji]/home/william/bsp/github/MTKNetronix/BSP/src/kernel/linux/v4.9/drivers/video/backlight/lm3630a_bl.c(1730) lm3630a_update_status(45)
[  418.073119] .(0)[1401:momoji][_lm3630a_set_FL-1291] led A c=1,b=174, led B c=3,b=174
[  422.980502] .(0)[1401:momoji]/home/william/bsp/github/MTKNetronix/BSP/src/kernel/linux/v4.9/drivers/video/backlight/lm3630a_bl.c(1730) lm3630a_update_status(45)
[  422.980527] .(0)[1401:momoji][_lm3630a_set_FL-1291] led A c=1,b=174, led B c=3,b=174
--- DMESG TAIL 60 ---
[  416.912563] .(0)[1401:momoji]gpio-keys gpio-keys: LINE = 414, state: 0,gpioval=0
[  416.912573] .(0)[1401:momoji]gpio-keys gpio-keys: skipped report the same irq=58,state=0
[  416.919143] .(0)[1401:momoji]of_get_named_gpiod_flags: parsed 'gpio_scl' property of node '/i2c@11007000[0]' - status (0)
[  416.919186] .(0)[1401:momoji]of_get_named_gpiod_flags: parsed 'gpio_sda' property of node '/i2c@11007000[0]' - status (0)
[  416.919252] .(0)[1401:momoji]sy7636 0-0062: Unable to write SY7636 reg4 via I2C after waked! retry ...
[  416.920578] .(0)[1401:momoji]of_get_named_gpiod_flags: parsed 'gpio_scl' property of node '/i2c@11007000[0]' - status (0)
[  416.920609] .(0)[1401:momoji]of_get_named_gpiod_flags: parsed 'gpio_sda' property of node '/i2c@11007000[0]' - status (0)
[  416.920661] .(0)[1401:momoji]sy7636 0-0062: Unable to write SY7636 reg4 via I2C after waked! retry ...
[  416.922130] .(0)[1401:momoji]of_get_named_gpiod_flags: parsed 'gpio_scl' property of node '/i2c@11007000[0]' - status (0)
[  416.922161] .(0)[1401:momoji]of_get_named_gpiod_flags: parsed 'gpio_sda' property of node '/i2c@11007000[0]' - status (0)
[  416.922214] .(0)[1401:momoji]sy7636 0-0062: Unable to write SY7636 reg4 via I2C after waked! retry ...
[  416.927881] .(0)[1401:momoji]lm3630a_bank_a_update_status_446():FL PWR [ON] 
[  416.927915] .(0)[1401:momoji]lm3630a_bank_a_update_status_450():FL EN [ON] 
[  417.001604] .(0)[1401:momoji][cyttsp5_core_resume_4897] gSleep_Mode_Suspend:1 
[  417.002574] .(0)[1401:momoji][cyttsp5_core_resume_4900] set rst high
[  417.003666] .(0)[1401:momoji]PM: resume of devices complete after 94.996 msecs
[  417.005442] .(0)[1401:momoji]PM: Finishing wakeup.
[  417.005457] .(0)[227:mdpd]Restarting tasks ... 
[  417.006702] .(0)[227:mdpd][VCU][1][0] wait event return -512 @vcu_ipi_get
[  417.008914] done.
[  417.008932] .(0)[1401:momoji][CMDQ]cmdq_core_resume_notifier
[  417.009024] .(0)[1401:momoji]thermal thermal_zone0: failed to read out thermal zone (-1)
[  417.009193] .(0)[1401:momoji]PM: suspend exit 2026-12-21 04:58:49.591740924 UTC
[  417.179420] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: phase: [map:ff87ffff] [maxlen:19] [final:6]
[  417.179443] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: Final pad delay: 6
[  417.446004] .(0)[4:kworker/0:0]bd71827-power bd_work_callback():soc(c=91,v=91,clamp_soc=91),vbat(stat=(32,2),v=4071000,vmin=4069000),vsys(v=4069000,vmin=4065000),curr=-9016(avg=-100142),cc=98910892,dcap=1658,fcap=1657
[  418.073093] .(0)[1401:momoji]/home/william/bsp/github/MTKNetronix/BSP/src/kernel/linux/v4.9/drivers/video/backlight/lm3630a_bl.c(1730) lm3630a_update_status(45)
[  418.073119] .(0)[1401:momoji][_lm3630a_set_FL-1291] led A c=1,b=174, led B c=3,b=174
[  418.081486] .(0)[1453:kworker/u2:3]thermal thermal_zone0: failed to read out thermal zone (-1)
[  419.122087] .(0)[1453:kworker/u2:3]thermal thermal_zone0: failed to read out thermal zone (-1)
[  419.982273] .(0)[101:irq/48-2-0024]Interrupt(170)
[  419.982372] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=11 00 01 72 0B 01 40 00 A0 84 05 52 00 01 00 00 00 
[  419.982379] .(0)[101:irq/48-2-0024]
[  420.282108] .(0)[101:irq/48-2-0024]Interrupt(171)
[  420.282212] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=11 00 01 A3 0C 01 80 00 60 84 05 52 00 01 00 00 00 
[  420.282218] .(0)[101:irq/48-2-0024]
[  420.286753] .(0)[101:irq/48-2-0024]Interrupt(172)
[  420.286785] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=07 00 01 AC 0C 00 C0 
[  420.286791] .(0)[101:irq/48-2-0024]
[  420.432077] .(0)[14:kworker/u3:0]sy7636_get_temperature():temperature = 24,reg=0x18
[  421.641010] .(0)[101:irq/48-2-0024]Interrupt(173)
[  421.641046] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=11 00 01 0E 12 01 00 00 A0 71 04 F5 00 01 00 00 00 
[  421.641052] .(0)[101:irq/48-2-0024]
[  421.767214] .(0)[101:irq/48-2-0024]Interrupt(174)
[  421.767320] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=11 00 01 8E 12 01 40 00 60 71 04 F5 00 01 00 00 00 
[  421.767327] .(0)[101:irq/48-2-0024]
[  421.772190] .(0)[101:irq/48-2-0024]Interrupt(175)
[  421.772215] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=07 00 01 98 12 00 80 
[  421.772218] .(0)[101:irq/48-2-0024]
[  422.761591] .(0)[101:irq/48-2-0024]Interrupt(176)
[  422.761627] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=11 00 01 86 16 01 C0 00 A0 7B 04 EE 00 01 00 00 00 
[  422.761633] .(0)[101:irq/48-2-0024]
[  422.887031] .(0)[101:irq/48-2-0024]Interrupt(177)
[  422.887135] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=11 00 01 07 17 01 00 00 60 7B 04 EE 00 01 00 00 00 
[  422.887141] .(0)[101:irq/48-2-0024]
[  422.891970] .(0)[101:irq/48-2-0024]Interrupt(178)
[  422.891994] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=07 00 01 10 17 00 40 
[  422.891998] .(0)[101:irq/48-2-0024]
[  422.980502] .(0)[1401:momoji]/home/william/bsp/github/MTKNetronix/BSP/src/kernel/linux/v4.9/drivers/video/backlight/lm3630a_bl.c(1730) lm3630a_update_status(45)
[  422.980527] .(0)[1401:momoji][_lm3630a_set_FL-1291] led A c=1,b=174, led B c=3,b=174
=== END CAPTURE (action=reboot) ===
```
