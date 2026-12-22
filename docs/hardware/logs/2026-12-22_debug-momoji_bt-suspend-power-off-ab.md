# 2026-12-22 Bluetooth Suspend Power-Off A/B Capture

> Context: Standalone Momoji runs on Kobo Clara BW comparing default `MOMOJI_BT_POWER_OFF_ON_SUSPEND=0` (keeping MTK Bluedroid `Powered=true` across kernel `mem` suspend) against `MOMOJI_BT_POWER_OFF_ON_SUSPEND=1` (`start_momoji.sh --debug`, powering Bluetooth off before `mem` suspend and back on upon wake) with Classic BR/EDR HID keyboard (`MOBO K2TF83J`).
> Device/FW: Kobo Clara BW N365, FW 4.46.23852.
> Scope: (1) Baseline 3-sleep `momoji.log` (Sleep #1 soft-sleep OK, Sleep #2 real `mem` suspend wedges post-wake BT despite `Discoverable=true | Powered=true`, Sleep #3 fails +15 s soft-sleep retry with `EPERM`); (2) post-`mem`-suspend RNDIS SSH snapshot (`Adapter1`, `GetManagedObjects`, `/dev/input/`, `/sys/power/wake_lock`, `/sys/class/leds/LED`, `momoji.log` tail); (3) Strategy B (`MOMOJI_BT_POWER_OFF_ON_SUSPEND=1`) Run 3 (`crash_repro.log` lines 614–917) with two consecutive real `mem` suspend cycles (`BT_close` ~39–41 ms, white LED off, `BluedroidManager1.On` 0.08 s, `BT_open` ~58 ms, first-try `RegisterAgent`, ~1.3 s Classic HID reconnect and typing `O`/`A`).
> Authority: [Hardware SSOT](../kobo-clara-bw.md); this file preserves redacted raw evidence only.
> Redaction & formatting: Line endings normalized from CRLF to LF; test keyboard MAC redacted to `D1:XX:XX:XX:XX:72` (`D1_XX_XX_XX_XX_72`, reversed `72:XX:XX:XX:XX:D1`); no `LinkKey` or `LE_LOCAL_KEY_*` values or draft text present. Section 3 is a verbatim line-range excerpt of Run 3 (`23:34:34`–`23:37:43`, lines 614–917) from `crash_repro.log`.

## 1. Baseline (`MOMOJI_BT_POWER_OFF_ON_SUSPEND=0`): 3-Sleep `momoji.log`

Sleep #1 woke from soft sleep on PowerKey before entering kernel `mem` suspend and reconnected (`AlreadyConnected`, 0.08 s). Sleep #2 entered real kernel `mem` suspend with Bluetooth left `Powered=true`; after wake, `adapter-diag` reported `Discoverable=true | DiscoverableTimeout=180 | Pairable=true | Powered=true`, yet `RSSI` read `0` and `Connect()` timed out (14.82 s). Sleep #3 then failed both the initial 3 attempts and the +15 s `retry 1` with `Operation not permitted (os error 1)` while the white LED stayed lit and blinked 3× per retry cycle.

```text
[start] launching standalone momoji Tue Dec 22 23:13:21 CST 2026
[momoji] Starting standalone Writer Deck (base=/mnt/onboard/.adds/momoji, screen=1072x1448)
[time] Synced kernel timezone to localtime (startup, minuteswest=0->-480, offset_secs=28800, epoch_delta=0s)
[input] Exclusive EVIOCGRAB acquired on /dev/input/event1 (cyttsp5_mt)
[input] Power key Exclusive EVIOCGRAB acquired on /dev/input/event1 (cyttsp5_mt)
[input] Touchscreen Exclusive EVIOCGRAB acquired on /dev/input/event1 (cyttsp5_mt)
[input] Exclusive EVIOCGRAB acquired on /dev/input/event2 (bd71828-pwrkey)
[input] Power key Exclusive EVIOCGRAB acquired on /dev/input/event2 (bd71828-pwrkey)
[input] Sysfs event0 appeared: name="gpio-keys" uhid=0 dev_exists=1 target=../../devices/platform/ntx_event0/input/input0/event0
[input] Sysfs event1 appeared: name="cyttsp5_mt" uhid=0 dev_exists=1 target=../../devices/platform/1001e000.i2c/i2c-2/2-0024/input/input1/event1
[input] Sysfs event2 appeared: name="bd71828-pwrkey" uhid=0 dev_exists=1 target=../../devices/platform/10019000.i2c/i2c-1/1-004b/bd71828-pwrkey.6.auto/input/input2/event2
[font] Loaded NotoSerifJP-VF.ttf (13256 KB)
[font] Loaded NotoSansJP-VF.ttf (9365 KB)
[font] Loaded KleeOne-Regular.ttf (8519 KB)
[ime] mmap-loaded Mozc dictionary (2672 POS entries)
[bt] Auto-reconnecting remembered keyboard D1:XX:XX:XX:XX:72...
[bt-mtk] BluedroidManager1.On -> OK (0.08s)
[bt-agent] Acquired D-Bus name com.kobo.bluetooth.Agent
[bt-agent] Exported /com/kobo/bluetooth/Agent and /com/momoji/agent on :1.14
[bt-agent] RegisterAgent (DisplayYesNo) first try -> org.bluez.Error.AlreadyExists: call .UnregisterAgent first
[bt-agent] Cleared stale agent /com/momoji/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /com/momoji/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /com/kobo/bluetooth/Agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /com/kobo/bluetooth/Agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /com/kobo/bluetooth/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /com/kobo/bluetooth/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /org/bluez/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /org/bluez/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /com/kobo/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /com/kobo/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /kobo/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /kobo/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent / via org.bluez.AgentManager1
[bt-agent] Cleared stale agent / via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] AgentManager1.RegisterAgent (DisplayYesNo) -> OK
[bt-agent] BroadcastAgentManager1 introspect: <method name="RegisterAgent"> <arg direction="in" type="o" name="agent"/> <arg direction="in" type="s" name="capability"/> <method name="UnregisterAgent"> <arg direction="in" type="o" name="agent"/> <signal name="DisplayPinCode"> <arg direction="out" type="o" name="device"/> <arg direction="out" type="s" name="pincode"/> <signal name="RequestConfirmation"> <arg direction="out" type="o" name="device"/> <arg direction="out" type="u" name="passkey"/>
[bt-agent] AgentManager1 introspect: <method name="RegisterAgent"> <arg direction="in" type="o" name="agent"/> <arg direction="in" type="s" name="capability"/> <method name="UnregisterAgent"> <arg direction="in" type="o" name="agent"/> <method name="RequestDefaultAgent"> <arg direction="in" type="o" name="agent"/>
[bt-agent] BroadcastAgentManager1.RegisterAgent -> shared slot (AlreadyExists)
[bt-agent] Registered /com/kobo/bluetooth/Agent (capability="DisplayYesNo") via com.kobo.mtk.bluedroid/org/bluez
[bt-agent] Listening for BroadcastAgentManager1 signals on /org/bluez
[bt-mtk] pre-connect /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 -> Adapter=object path "/org/bluez/hci0" | Address=string "D1:XX:XX:XX:XX:72" | Alias=string "" | Appearance=uint16 0 | Blocked=boolean false | Class=uint32 9536 | Connected=boolean false | Icon=string "input-keyboard" | LegacyPairing=boolean false | Modalias=string "" | Name=string "MOBO K2TF83J" | Paired=boolean true | RSSI=int16 -127 | ServicesResolved=boolean true | Trusted=boolean false | UUIDs=[00001124-0000-1000-8000-00805f9b34fb,DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF]
[bt-mtk] /dev/uhid exists=true
[bt-mtk] Connect(D1:XX:XX:XX:XX:72) OK (5.02s)
[bt-mtk] post-connect /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 -> Adapter=object path "/org/bluez/hci0" | Address=string "D1:XX:XX:XX:XX:72" | Alias=string "" | Appearance=uint16 0 | Blocked=boolean false | Class=uint32 9536 | Connected=boolean true | Icon=string "input-keyboard" | LegacyPairing=boolean false | Modalias=string "" | Name=string "MOBO K2TF83J" | Paired=boolean true | RSSI=int16 -127 | ServicesResolved=boolean true | Trusted=boolean true | UUIDs=[00001124-0000-1000-8000-00805f9b34fb,DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF]
[bt-mtk] post-connect HID UUID present=true
[bt-mtk] post-connect inputs: [event0(gpio-keys,uhid=0,kbd=0), event1(cyttsp5_mt,uhid=0,kbd=0), event2(bd71828-pwrkey,uhid=0,kbd=0)]
[input] Sysfs event3 appeared: name="MOBO K2TF83J" uhid=1 dev_exists=1 target=../../devices/virtual/misc/uhid/0005:056E:1050.0001/input/input3/event3
[input] Exclusive EVIOCGRAB acquired on /dev/input/event3 (MOBO K2TF83J)
[input] Attached keyboard /dev/input/event3 (MOBO K2TF83J, uhid=true, grabbed=true, gen=1, uniq=Some("72:XX:XX:XX:XX:D1") phys=None target=../../devices/virtual/misc/uhid/0005:056E:1050.0001/input/input3/event3)
[app] Keyboard ReaderAttached: MOBO K2TF83J
[app] Active keyboard changed -> Some("MOBO K2TF83J")
[input] First key event on /dev/input/event3 (MOBO K2TF83J, gen=1): code=22 val=1 mapped=Some(U)
[app] Keyboard InputObserved: MOBO K2TF83J
[input] Power key released on /dev/input/event2 (EVIOCGRAB)
[sleep] Entering Momoji sleep...
[save] Persisted draft_1797936067_01.txt
[hw] suspend_frontlight: saved b=45% (raw=Some(45)), w=48% (raw=None), channels=(Some(45), Some(174), Some(174))
[bt-suspend] Disconnected MOBO K2TF83J (D1:XX:XX:XX:XX:72) before suspend
[bt-suspend] prepare_suspend result=Acked (timeout=4000ms)
[input] Detached keyboard /dev/input/event3 (MOBO K2TF83J, gen=1) reason=poll hangup/err (revents=0x18)
[input] Sysfs event3 vanished (was ../../devices/virtual/misc/uhid/0005:056E:1050.0001/input/input3/event3)
[sleep] /sys/power/state attempt 1 failed: Operation not permitted (os error 1)
[sleep] /sys/power/state attempt 2 failed: Operation not permitted (os error 1)
[sleep] /sys/power/state attempt 3 failed: Operation not permitted (os error 1)
[sleep] Kernel suspend-to-RAM unavailable (Operation not permitted (os error 1)), holding in soft sleep
[input] Power key released on /dev/input/event2 (EVIOCGRAB)
[sleep] Waking from soft sleep on PowerKey
[time] Kernel timezone already matches localtime (wake, minuteswest=-480, offset_secs=28800)
[hw] resume_frontlight: target=(b=45%, w=48%) -> actual=(b=45%, w=48%)
[wake] Post-wake keyboard probe: existing=None evdev_connected=false
[bt-wake] Scheduled OnWake (sleep_epoch=2, evdev=false, cancel_late_suspend=false)
[bt-agent] RegisterAgent (DisplayYesNo) first try -> org.bluez.Error.AlreadyExists: call .UnregisterAgent first
[bt-agent] Cleared stale agent /com/momoji/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /com/momoji/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /com/kobo/bluetooth/Agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /com/kobo/bluetooth/Agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /com/kobo/bluetooth/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /com/kobo/bluetooth/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /org/bluez/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /org/bluez/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /com/kobo/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /com/kobo/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /kobo/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /kobo/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent / via org.bluez.AgentManager1
[bt-agent] Cleared stale agent / via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] AgentManager1.RegisterAgent (DisplayYesNo) -> OK
[bt-agent] BroadcastAgentManager1.RegisterAgent -> shared slot (AlreadyExists)
[bt-agent] Registered /com/kobo/bluetooth/Agent (capability="DisplayYesNo") via com.kobo.mtk.bluedroid/org/bluez
[bt-wake] powered=true any_connected=false agent_re_registered=true
[bt-wake] health: powered=true any_connected=false agent_re_registered=true evdev=false
[bt-wake] No uhid keyboard on wake; scheduling host reconnect in 2s
[bt-retry] Executing host reconnect for D1:XX:XX:XX:XX:72 (step=1)
[bt-mtk] pre-connect /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 -> Adapter=object path "/org/bluez/hci0" | Address=string "D1:XX:XX:XX:XX:72" | Alias=string "" | Appearance=uint16 0 | Blocked=boolean false | Class=uint32 9536 | Connected=boolean false | Icon=string "input-keyboard" | LegacyPairing=boolean false | Modalias=string "" | Name=string "MOBO K2TF83J" | Paired=boolean true | RSSI=int16 -1 | ServicesResolved=boolean true | Trusted=boolean true | UUIDs=[00001124-0000-1000-8000-00805f9b34fb,DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF]
[bt-mtk] /dev/uhid exists=true
[bt-mtk] Connect(D1:XX:XX:XX:XX:72) returned AlreadyConnected (0.08s)
[input] Sysfs event3 appeared: name="MOBO K2TF83J" uhid=1 dev_exists=0 target=../../devices/virtual/misc/uhid/0005:056E:1050.0002/input/input4/event3
[bt-mtk] post-connect /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 -> Adapter=object path "/org/bluez/hci0" | Address=string "D1:XX:XX:XX:XX:72" | Alias=string "" | Appearance=uint16 0 | Blocked=boolean false | Class=uint32 9536 | Connected=boolean true | Icon=string "input-keyboard" | LegacyPairing=boolean false | Modalias=string "" | Name=string "MOBO K2TF83J" | Paired=boolean true | RSSI=int16 -127 | ServicesResolved=boolean true | Trusted=boolean true | UUIDs=[00001124-0000-1000-8000-00805f9b34fb,DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF]
[bt-mtk] post-connect HID UUID present=true
[bt-mtk] post-connect inputs: [event0(gpio-keys,uhid=0,kbd=0), event1(cyttsp5_mt,uhid=0,kbd=0), event2(bd71828-pwrkey,uhid=0,kbd=0), event3(MOBO K2TF83J,uhid=1,kbd=1)]
[input] Exclusive EVIOCGRAB acquired on /dev/input/event3 (MOBO K2TF83J)
[input] Attached keyboard /dev/input/event3 (MOBO K2TF83J, uhid=true, grabbed=true, gen=2, uniq=Some("72:XX:XX:XX:XX:D1") phys=None target=../../devices/virtual/misc/uhid/0005:056E:1050.0002/input/input4/event3)
[app] Keyboard ReaderAttached: MOBO K2TF83J
[app] Active keyboard changed -> Some("MOBO K2TF83J")
[input] First key event on /dev/input/event3 (MOBO K2TF83J, gen=2): code=58 val=1 mapped=None
[app] Keyboard InputObserved: MOBO K2TF83J
[input] Power key released on /dev/input/event2 (EVIOCGRAB)
[sleep] Entering Momoji sleep...
[save] Persisted draft_1797936067_01.txt
[hw] suspend_frontlight: saved b=45% (raw=Some(45)), w=48% (raw=None), channels=(Some(45), Some(174), Some(174))
[bt-suspend] Disconnected MOBO K2TF83J (D1:XX:XX:XX:XX:72) before suspend
[bt-suspend] prepare_suspend result=Acked (timeout=4000ms)
[input] Detached keyboard /dev/input/event3 (MOBO K2TF83J, gen=2) reason=poll hangup/err (revents=0x18)
[input] Sysfs event3 vanished (was ../../devices/virtual/misc/uhid/0005:056E:1050.0002/input/input4/event3)
[sleep] /sys/power/state attempt 1 failed: Operation not permitted (os error 1)
[sleep] /sys/power/state attempt 2 failed: Operation not permitted (os error 1)
[sleep] /sys/power/state attempt 3 failed: Operation not permitted (os error 1)
[sleep] Kernel suspend-to-RAM unavailable (Operation not permitted (os error 1)), holding in soft sleep
[sleep] Woke from kernel suspend-to-RAM (after soft-sleep retry)
[input] Power key released on /dev/input/event2 (EVIOCGRAB)
[time] Kernel timezone already matches localtime (wake, minuteswest=-480, offset_secs=28800)
[hw] resume_frontlight: target=(b=45%, w=48%) -> actual=(b=45%, w=48%)
[wake] Post-wake keyboard probe: existing=None evdev_connected=false
[bt-wake] Scheduled OnWake (sleep_epoch=4, evdev=false, cancel_late_suspend=false)
[bt-agent] RegisterAgent (DisplayYesNo) first try -> org.bluez.Error.AlreadyExists: call .UnregisterAgent first
[bt-agent] Cleared stale agent /com/momoji/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /com/momoji/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /com/kobo/bluetooth/Agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /com/kobo/bluetooth/Agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /com/kobo/bluetooth/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /com/kobo/bluetooth/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /org/bluez/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /org/bluez/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /com/kobo/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /com/kobo/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /kobo/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /kobo/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent / via org.bluez.AgentManager1
[bt-agent] Cleared stale agent / via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] AgentManager1.RegisterAgent (DisplayYesNo) -> OK
[bt-agent] BroadcastAgentManager1.RegisterAgent -> shared slot (AlreadyExists)
[bt-agent] Registered /com/kobo/bluetooth/Agent (capability="DisplayYesNo") via com.kobo.mtk.bluedroid/org/bluez
[bt-wake] powered=true any_connected=false agent_re_registered=true
[bt-wake] health: powered=true any_connected=false agent_re_registered=true evdev=false
[bt-wake] No uhid keyboard on wake; scheduling host reconnect in 2s
[bt-retry] Executing host reconnect for D1:XX:XX:XX:XX:72 (step=1)
[bt-mtk] pre-connect /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 -> Adapter=object path "/org/bluez/hci0" | Address=string "D1:XX:XX:XX:XX:72" | Alias=string "" | Appearance=uint16 0 | Blocked=boolean false | Class=uint32 9536 | Connected=boolean false | Icon=string "input-keyboard" | LegacyPairing=boolean false | Modalias=string "" | Name=string "MOBO K2TF83J" | Paired=boolean true | RSSI=int16 0 | ServicesResolved=boolean true | Trusted=boolean true | UUIDs=[00001124-0000-1000-8000-00805f9b34fb,DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF]
[bt-mtk] /dev/uhid exists=true
[touch] native=(38,1217) logical=(1217,1033) orient=90 ctx=Editor => BtBadge refresh=QualityGc16
[bt-mtk] Connect(D1:XX:XX:XX:XX:72) failed (14.82s): Error org.bluez.Error.Failed: connection timeout
[touch] native=(976,1108) logical=(1108,95) orient=90 ctx=OverlayMenu => Menu(CloseMenu) refresh=ForceFull
[bt-mtk] adapter-diag /org/bluez/hci0 -> Discoverable=boolean true | DiscoverableTimeout=uint32 180 | Discovering=boolean false | Pairable=boolean true | Powered=boolean true
[bt-mtk] post-pair managed: [D1:XX:XX:XX:XX:72(name="MOBO K2TF83J",paired=true,conn=false,hid=true)]
[bt-mtk] Connect(D1:XX:XX:XX:XX:72) not established: Error org.bluez.Error.Failed: connection timeout
[bt-retry] AutoReconnect(D1:XX:XX:XX:XX:72) not ready (接続できません: Failed: connection timeout); next attempt in 6s
[bt-retry] Executing host reconnect for D1:XX:XX:XX:XX:72 (step=2)
[bt-mtk] pre-connect /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 -> Adapter=object path "/org/bluez/hci0" | Address=string "D1:XX:XX:XX:XX:72" | Alias=string "" | Appearance=uint16 0 | Blocked=boolean false | Class=uint32 9536 | Connected=boolean false | Icon=string "input-keyboard" | LegacyPairing=boolean false | Modalias=string "" | Name=string "MOBO K2TF83J" | Paired=boolean true | RSSI=int16 0 | ServicesResolved=boolean true | Trusted=boolean true | UUIDs=[00001124-0000-1000-8000-00805f9b34fb,DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF]
[bt-mtk] /dev/uhid exists=true
[input] Power key released on /dev/input/event2 (EVIOCGRAB)
[sleep] Entering Momoji sleep...
[hw] suspend_frontlight: saved b=45% (raw=Some(45)), w=48% (raw=None), channels=(Some(45), Some(174), Some(174))
[bt-mtk] Connect(D1:XX:XX:XX:XX:72) failed (10.34s): cancelled
[bt-mtk] Abort-Connect Disconnect(/org/bluez/hci0/dev_D1_XX_XX_XX_XX_72) -> OK
[bt-suspend] prepare_suspend result=Acked (timeout=4000ms)
[sleep] /sys/power/state attempt 1 failed: Operation not permitted (os error 1)
[sleep] /sys/power/state attempt 2 failed: Operation not permitted (os error 1)
[sleep] /sys/power/state attempt 3 failed: Operation not permitted (os error 1)
[sleep] Kernel suspend-to-RAM unavailable (Operation not permitted (os error 1)), holding in soft sleep
[sleep] /sys/power/state attempt 1 failed: Operation not permitted (os error 1)
[sleep] /sys/power/state attempt 2 failed: Operation not permitted (os error 1)
[sleep] /sys/power/state attempt 3 failed: Operation not permitted (os error 1)
[sleep] suspend-to-RAM retry 1 failed (Operation not permitted (os error 1)); remaining in soft sleep
[input] Power key released on /dev/input/event2 (EVIOCGRAB)
[sleep] Waking from soft sleep on PowerKey
[time] Kernel timezone already matches localtime (wake, minuteswest=-480, offset_secs=28800)
[hw] resume_frontlight: target=(b=45%, w=48%) -> actual=(b=45%, w=48%)
[wake] Post-wake keyboard probe: existing=None evdev_connected=false
[bt-wake] Scheduled OnWake (sleep_epoch=6, evdev=false, cancel_late_suspend=false)
[bt-agent] RegisterAgent (DisplayYesNo) first try -> org.bluez.Error.AlreadyExists: call .UnregisterAgent first
[bt-agent] Cleared stale agent /com/momoji/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /com/momoji/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /com/kobo/bluetooth/Agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /com/kobo/bluetooth/Agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /com/kobo/bluetooth/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /com/kobo/bluetooth/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /org/bluez/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /org/bluez/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /com/kobo/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /com/kobo/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /kobo/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /kobo/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent / via org.bluez.AgentManager1
[bt-agent] Cleared stale agent / via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] AgentManager1.RegisterAgent (DisplayYesNo) -> OK
[bt-agent] BroadcastAgentManager1.RegisterAgent -> shared slot (AlreadyExists)
[bt-agent] Registered /com/kobo/bluetooth/Agent (capability="DisplayYesNo") via com.kobo.mtk.bluedroid/org/bluez
[bt-wake] powered=true any_connected=false agent_re_registered=true
[bt-wake] health: powered=true any_connected=false agent_re_registered=true evdev=false
[bt-wake] No uhid keyboard on wake; scheduling host reconnect in 2s
[bt-retry] Executing host reconnect for D1:XX:XX:XX:XX:72 (step=1)
[bt-mtk] pre-connect /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 -> Adapter=object path "/org/bluez/hci0" | Address=string "D1:XX:XX:XX:XX:72" | Alias=string "" | Appearance=uint16 0 | Blocked=boolean false | Class=uint32 9536 | Connected=boolean false | Icon=string "input-keyboard" | LegacyPairing=boolean false | Modalias=string "" | Name=string "MOBO K2TF83J" | Paired=boolean true | RSSI=int16 0 | ServicesResolved=boolean true | Trusted=boolean true | UUIDs=[00001124-0000-1000-8000-00805f9b34fb,DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF]
[bt-mtk] /dev/uhid exists=true
[touch] native=(40,1359) logical=(1359,1031) orient=90 ctx=Editor => MenuTrigger refresh=QualityGc16
[touch] native=(34,1371) logical=(1371,1037) orient=90 ctx=OverlayMenu => Menu(CloseMenu) refresh=ForceFull
[touch] native=(37,1368) logical=(1368,1034) orient=90 ctx=Editor => MenuTrigger refresh=QualityGc16
[touch] native=(95,1003) logical=(1003,976) orient=90 ctx=OverlayMenu => Menu(ArmExitConfirm) refresh=QualityGc16
[touch] native=(100,999) logical=(999,971) orient=90 ctx=OverlayMenu => Menu(ConfirmExit) refresh=None
[shutdown] Final persistence outcome: manuscript=Saved, configuration=Saved, ime_learning=Saved
[bt-mtk] Connect(D1:XX:XX:XX:XX:72) failed (5.06s): cancelled
[bt-mtk] Abort-Connect Disconnect(/org/bluez/hci0/dev_D1_XX_XX_XX_XX_72) -> OK
[bt-suspend] prepare_suspend result=Acked (timeout=4000ms)
[bt-shutdown] suspend=Acked worker_exited=true
[momoji] Exit reason=ReturnToKobo, Bluetooth activated=true
[momoji] Returning to Kobo...  Rebooting cleanly...
[exit] rc=0 Tue Dec 22 23:16:22 CST 2026
```

## 2. Baseline (`MOMOJI_BT_POWER_OFF_ON_SUSPEND=0`): Post-`mem`-Suspend RNDIS SSH Snapshot

Read-only SSH snapshot after a real `mem` suspend cycle failed to reconnect: `Adapter1` still reported `Discoverable=true | DiscoverableTimeout=180 | Discovering=false | Pairable=true | Powered=true`, `Connected=false`, `/sys/power/wake_lock` was empty, and `/sys/class/leds/LED` showed `brightness=1` with `trigger=[none] ...`. Both wake `Connect()` attempts timed out (14.50 s and 14.62 s).

```text
[root@kobo ~]# echo "=== Adapter1 ==="
=== Adapter1 ===
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 org.freedesktop.DBus.Prope
rties.GetAll string:org.bluez.Adapter1 | grep -A1 -E "string \"(Powered|Discoverable|DiscoverableTimeout|Pairable|Discov
ering)\""
         string "Discoverable"
         variant             boolean true
 tail ==="
tail -n 60 /tmp/momoji.log 2>&1
--
         string "DiscoverableTimeout"
         variant             uint32 180
--
         string "Discovering"
         variant             boolean false
--
         string "Pairable"
         variant             boolean true
--
         string "Powered"
         variant             boolean true
[root@kobo ~]# echo "=== Managed ==="
=== Managed ===
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid / org.freedesktop.DBus.ObjectManager.GetMa
nagedObjects | grep -E "object path \"/org/bluez/hci0/dev_|string \"(Connected|Paired|Name)\"" -A1
                     string "Name"
                     variant                         string "Kobo"
--
         object path "/org/bluez/hci0/dev_D1_XX_XX_XX_XX_72"
         array [
--
                     string "Connected"
                     variant                         boolean false
--
                     string "Name"
                     variant                         string "MOBO K2TF83J"
--
                     string "Paired"
                     variant                         boolean true
[root@kobo ~]# echo "=== Input / Wakelock / LED ==="
=== Input / Wakelock / LED ===
[root@kobo ~]# ls /dev/input/
by-path  event0   event1   event2
[root@kobo ~]# cat /sys/power/wake_lock 2>&1

[root@kobo ~]# ls -la /sys/class/leds/LED/ && cat /sys/class/leds/LED/brightness /sys/class/leds/LED/trigger 2>&1
total 0
drwxr-xr-x    3 root     root             0 Dec 22 23:16 .
drwxr-xr-x    3 root     root             0 Dec 22 23:16 ..
-rw-r--r--    1 root     root          4096 Dec 22 23:16 brightness
lrwxrwxrwx    1 root     root             0 Dec 22 23:16 device -> ../../../leds
-r--r--r--    1 root     root          4096 Dec 22 23:16 max_brightness
drwxr-xr-x    2 root     root             0 Dec 22 23:16 power
lrwxrwxrwx    1 root     root             0 Dec 22 23:16 subsystem -> ../../../../../class/leds
-rw-r--r--    1 root     root          4096 Dec 22 23:16 trigger
-rw-r--r--    1 root     root          4096 Dec 22 23:16 uevent
1
[none] bd71827_bat-charging-or-full bd71827_bat-charging bd71827_bat-full bd71827_bat-charging-blink-full-solid bd71827_ac-online mmc0 timer
[root@kobo ~]# echo "=== momoji.log tail ==="
=== momoji.log tail ===
[root@kobo ~]# tail -n 60 /tmp/momoji.log 2>&1
[app] Active keyboard changed -> Some("MOBO K2TF83J")
[input] First key event on /dev/input/event3 (MOBO K2TF83J, gen=1): code=58 val=0 mapped=None
[app] Keyboard InputObserved: MOBO K2TF83J
[input] Power key released on /dev/input/event2 (EVIOCGRAB)
[sleep] Entering Momoji sleep...
[save] Persisted draft_1797936067_01.txt
[hw] suspend_frontlight: saved b=45% (raw=Some(45)), w=48% (raw=None), channels=(Some(45), Some(174), Some(174))
[bt-suspend] Disconnected MOBO K2TF83J (D1:XX:XX:XX:XX:72) before suspend
[input] Detached keyboard /dev/input/event3 (MOBO K2TF83J, gen=1) reason=poll hangup/err (revents=0x18)
[bt-suspend] prepare_suspend result=Acked (timeout=4000ms)
[input] Sysfs event3 vanished (was ../../devices/virtual/misc/uhid/0005:056E:1050.0001/input/input3/event3)
[sleep] /sys/power/state attempt 1 failed: Operation not permitted (os error 1)
[sleep] /sys/power/state attempt 2 failed: Operation not permitted (os error 1)
[sleep] /sys/power/state attempt 3 failed: Operation not permitted (os error 1)
[sleep] Kernel suspend-to-RAM unavailable (Operation not permitted (os error 1)), holding in soft sleep
[sleep] Woke from kernel suspend-to-RAM (after soft-sleep retry)
[input] Power key released on /dev/input/event2 (EVIOCGRAB)
[time] Kernel timezone already matches localtime (wake, minuteswest=-480, offset_secs=28800)
[hw] resume_frontlight: target=(b=45%, w=48%) -> actual=(b=45%, w=48%)
[wake] Post-wake keyboard probe: existing=None evdev_connected=false
[bt-wake] Scheduled OnWake (sleep_epoch=2, evdev=false, cancel_late_suspend=false)
[bt-agent] RegisterAgent (DisplayYesNo) first try -> org.bluez.Error.AlreadyExists: call .UnregisterAgent first
[bt-agent] Cleared stale agent /com/momoji/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /com/momoji/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /com/kobo/bluetooth/Agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /com/kobo/bluetooth/Agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /com/kobo/bluetooth/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /com/kobo/bluetooth/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /org/bluez/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /org/bluez/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /com/kobo/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /com/kobo/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /kobo/agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /kobo/agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent /agent via org.bluez.AgentManager1
[bt-agent] Cleared stale agent /agent via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] Cleared stale agent / via org.bluez.AgentManager1
[bt-agent] Cleared stale agent / via com.kobo.bluetooth.BroadcastAgentManager1
[bt-agent] AgentManager1.RegisterAgent (DisplayYesNo) -> OK
[bt-agent] BroadcastAgentManager1.RegisterAgent -> shared slot (AlreadyExists)
[bt-agent] Registered /com/kobo/bluetooth/Agent (capability="DisplayYesNo") via com.kobo.mtk.bluedroid/org/bluez
[bt-wake] powered=true any_connected=false agent_re_registered=true
[bt-wake] health: powered=true any_connected=false agent_re_registered=true evdev=false
[bt-wake] No uhid keyboard on wake; scheduling host reconnect in 2s
[bt-retry] Executing host reconnect for D1:XX:XX:XX:XX:72 (step=1)
[bt-mtk] pre-connect /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 -> Adapter=object path "/org/bluez/hci0" | Address=string "D1:XX:XX:XX:XX:72" | Alias=string "" | Appearance=uint16 0 | Blocked=boolean false | Class=uint32 9536 | Connected=boolean false | Icon=string "input-keyboard" | LegacyPairing=boolean false | Modalias=string "" | Name=string "MOBO K2TF83J" | Paired=boolean true | RSSI=int16 -2 | ServicesResolved=boolean true | Trusted=boolean true | UUIDs=[00001124-0000-1000-8000-00805f9b34fb,DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF]
[bt-mtk] /dev/uhid exists=true
[bt-mtk] Connect(D1:XX:XX:XX:XX:72) failed (14.50s): Error org.bluez.Error.Failed: connection timeout
[bt-mtk] adapter-diag /org/bluez/hci0 -> Discoverable=boolean true | DiscoverableTimeout=uint32 180 | Discovering=boolean false | Pairable=boolean true | Powered=boolean true
[bt-mtk] post-pair managed: [D1:XX:XX:XX:XX:72(name="MOBO K2TF83J",paired=true,conn=false,hid=true)]
[bt-mtk] Connect(D1:XX:XX:XX:XX:72) not established: Error org.bluez.Error.Failed: connection timeout
[bt-retry] AutoReconnect(D1:XX:XX:XX:XX:72) not ready (接続できません: Failed: connection timeout); next attempt in 6s
[bt-retry] Executing host reconnect for D1:XX:XX:XX:XX:72 (step=2)
[bt-mtk] pre-connect /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 -> Adapter=object path "/org/bluez/hci0" | Address=string "D1:XX:XX:XX:XX:72" | Alias=string "" | Appearance=uint16 0 | Blocked=boolean false | Class=uint32 9536 | Connected=boolean false | Icon=string "input-keyboard" | LegacyPairing=boolean false | Modalias=string "" | Name=string "MOBO K2TF83J" | Paired=boolean true | RSSI=int16 -2 | ServicesResolved=boolean true | Trusted=boolean true | UUIDs=[00001124-0000-1000-8000-00805f9b34fb,DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF]
[bt-mtk] /dev/uhid exists=true
[bt-mtk] Connect(D1:XX:XX:XX:XX:72) failed (14.62s): Error org.bluez.Error.Failed: connection timeout
[bt-mtk] adapter-diag /org/bluez/hci0 -> Discoverable=boolean true | DiscoverableTimeout=uint32 180 | Discovering=boolean false | Pairable=boolean true | Powered=boolean true
[bt-mtk] post-pair managed: [D1:XX:XX:XX:XX:72(name="MOBO K2TF83J",paired=true,conn=false,hid=true)]
[bt-mtk] Connect(D1:XX:XX:XX:XX:72) not established: Error org.bluez.Error.Failed: connection timeout
[bt-retry] Exhausted host reconnect attempts; entering passive standby
[root@kobo ~]#
```

## 3. Strategy B (`MOMOJI_BT_POWER_OFF_ON_SUSPEND=1`): Two Consecutive `mem` Suspend Cycles (`crash_repro.log` Excerpt, Lines 614–917)

Launched via `MOMOJI_BT_POWER_OFF_ON_SUSPEND=1 /bin/sh /mnt/onboard/.adds/momoji/start_momoji.sh --debug` (unplugged for testing). Both suspend cycles cleanly executed `BT_close: WMT turn off BT OK!` (~39–41 ms) with zero `NoReply` or daemon kills and turned the white LED off during deep `mem` suspend. Each wake ran `BluedroidManager1.On -> OK (0.08s)`, `BT_open` (~58 ms), first-try `AgentManager1.RegisterAgent (DisplayYesNo) -> OK` (no stale-agent sweep), and reconnected `MOBO K2TF83J` cleanly (`event3` created in ~1.3 s; typing `O` and `A` verified).

```text
========================================
=== START Tue Dec 22 23:34:34 CST 2026 ===
--- UPTIME ---
 23:34:34 up 0 min,  1 users,  load average: 3.14, 0.86, 0.29
--- PSTORE (前次 Kernel Crash 痕跡) ---
(no pstore)
--- BACKLIGHT BEFORE ---
leda=174 ledb=174
--- MEM BEFORE ---
MemTotal:         448932 kB
MemFree:          267588 kB
MemAvailable:     341396 kB
Buffers:           10288 kB
Cached:            83996 kB
SwapTotal:             0 kB
SwapFree:              0 kB
--- PS BEFORE ---
   44 root      0:00 [watchdogd]
   94 root      0:00 [btif_rxd]
  356 root      0:00 /usr/local/Kobo/hindenburg
  357 root      0:04 /usr/local/Kobo/nickel -platform kobo -skipFontLoad
  931 root      0:00 {sickel-launcher} /bin/sh /usr/local/Kobo/sickel-launcher.sh
  932 root      0:00 /usr/local/Kobo/sickel -platform kobo:noscreen
 1018 root      0:00 /bin/sh /mnt/onboard/.adds/momoji/start_momoji.sh --debug
--- PS AFTER STOP ---
   44 root      0:00 [watchdogd]
   94 root      0:00 [btif_rxd]
 1018 root      0:00 /bin/sh /mnt/onboard/.adds/momoji/start_momoji.sh --debug
--- LAUNCHING: /mnt/onboard/.adds/momoji/momoji  ---
[momoji] Starting standalone Writer Deck (base=/mnt/onboard/.adds/momoji, screen=1072x1448)
[time] Synced kernel timezone to localtime (startup, minuteswest=0->-480, offset_secs=28800, epoch_delta=0s)
[HB up=52.73s pid=1100 rss=644kB MemFree:302308 MemAvailable:376728 leda=174 ledb=174]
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
[bt] Auto-reconnecting remembered keyboard D1:XX:XX:XX:XX:72...
[bt-mtk] /dev/stpbt missing; initializing MTK WMT radio stack...
argc:1,argv:/usr/bin/wmt_loader
chip id from property:-1
SOC chip no need do combo chip power on.
chipid (0x8512) detected
set property(persist.vendor.connsys.chipid) to 0x8512 succeed.
do kernel module init succeed: 0
Use modules built out of kernel tree chip id 8512 
Success to insmod wmt wifi module
Success to insmod wlan module
Success to insmod bt module
[bt-mtk] BluedroidManager1.On -> OK (3.25s)
[bt-agent] Acquired D-Bus name com.kobo.bluetooth.Agent
[bt-agent] Exported /com/kobo/bluetooth/Agent and /com/momoji/agent on :1.8
[bt-agent] AgentManager1.RegisterAgent (DisplayYesNo) -> OK
[bt-agent] BroadcastAgentManager1 introspect: <method name="RegisterAgent"> <arg direction="in" type="o" name="agent"/> <arg direction="in" type="s" name="capability"/> <method name="UnregisterAgent"> <arg direction="in" type="o" name="agent"/> <signal name="DisplayPinCode"> <arg direction="out" type="o" name="device"/> <arg direction="out" type="s" name="pincode"/> <signal name="RequestConfirmation"> <arg direction="out" type="o" name="device"/> <arg direction="out" type="u" name="passkey"/>
[bt-agent] AgentManager1 introspect: <method name="RegisterAgent"> <arg direction="in" type="o" name="agent"/> <arg direction="in" type="s" name="capability"/> <method name="UnregisterAgent"> <arg direction="in" type="o" name="agent"/> <method name="RequestDefaultAgent"> <arg direction="in" type="o" name="agent"/>
[bt-agent] BroadcastAgentManager1.RegisterAgent -> shared slot (AlreadyExists)
[bt-agent] Registered /com/kobo/bluetooth/Agent (capability="DisplayYesNo") via com.kobo.mtk.bluedroid/org/bluez
[bt-agent] Listening for BroadcastAgentManager1 signals on /org/bluez
[bt-mtk] pre-connect /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 -> Adapter=object path "/org/bluez/hci0" | Address=string "D1:XX:XX:XX:XX:72" | Alias=string "" | Appearance=uint16 0 | Blocked=boolean false | Class=uint32 9536 | Connected=boolean false | Icon=string "input-keyboard" | LegacyPairing=boolean false | Modalias=string "" | Name=string "MOBO K2TF83J" | Paired=boolean true | RSSI=int16 -127 | ServicesResolved=boolean true | Trusted=boolean false | UUIDs=[00001124-0000-1000-8000-00805f9b34fb,DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF]
[bt-mtk] /dev/uhid exists=true
[HB up=67.79s pid=1100 rss=18648kB MemFree:272320 MemAvailable:364540 leda=174 ledb=174]
[bt-mtk] Connect(D1:XX:XX:XX:XX:72) OK (6.32s)
[bt-mtk] post-connect /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 -> Adapter=object path "/org/bluez/hci0" | Address=string "D1:XX:XX:XX:XX:72" | Alias=string "" | Appearance=uint16 0 | Blocked=boolean false | Class=uint32 9536 | Connected=boolean true | Icon=string "input-keyboard" | LegacyPairing=boolean false | Modalias=string "" | Name=string "MOBO K2TF83J" | Paired=boolean true | RSSI=int16 -127 | ServicesResolved=boolean true | Trusted=boolean true | UUIDs=[00001124-0000-1000-8000-00805f9b34fb,DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF]
[bt-mtk] post-connect HID UUID present=true
[bt-mtk] post-connect inputs: [event0(gpio-keys,uhid=0,kbd=0), event1(cyttsp5_mt,uhid=0,kbd=0), event2(bd71828-pwrkey,uhid=0,kbd=0)]
[input] Sysfs event3 appeared: name="MOBO K2TF83J" uhid=1 dev_exists=1 target=../../devices/virtual/misc/uhid/0005:056E:1050.0001/input/input3/event3
[input] Exclusive EVIOCGRAB acquired on /dev/input/event3 (MOBO K2TF83J)
[app] Keyboard ReaderAttached: MOBO K2TF83J
[app] Active keyboard changed -> Some("MOBO K2TF83J")
[input] Attached keyboard /dev/input/event3 (MOBO K2TF83J, uhid=true, grabbed=true, gen=1, uniq=Some("72:XX:XX:XX:XX:D1") phys=None target=../../devices/virtual/misc/uhid/0005:056E:1050.0001/input/input3/event3)
[input] First key event on /dev/input/event3 (MOBO K2TF83J, gen=1): code=22 val=1 mapped=Some(U)
[app] Keyboard InputObserved: MOBO K2TF83J
[input] Power key released on /dev/input/event2 (EVIOCGRAB)
[sleep] Entering Momoji sleep...
[sleep] Could not trim /tmp/momoji.log: No such file or directory (os error 2)
[save] Persisted draft_1797936067_01.txt
[hw] suspend_frontlight: saved b=45% (raw=Some(45)), w=48% (raw=None), channels=(Some(45), Some(174), Some(174))
[HB up=82.88s pid=1100 rss=20780kB MemFree:269676 MemAvailable:362584 leda=0 ledb=0]
[bt-suspend] Disconnected MOBO K2TF83J (D1:XX:XX:XX:XX:72) before suspend
[input] Detached keyboard /dev/input/event3 (MOBO K2TF83J, gen=1) reason=poll hangup/err (revents=0x18)
[input] Sysfs event3 vanished (was ../../devices/virtual/misc/uhid/0005:056E:1050.0001/input/input3/event3)
[bt-suspend] prepare_suspend result=Acked (timeout=6000ms)
[sleep] /sys/power/state attempt 1 failed: Operation not permitted (os error 1)
[sleep] /sys/power/state attempt 2 failed: Operation not permitted (os error 1)
[sleep] /sys/power/state attempt 3 failed: Operation not permitted (os error 1)
[sleep] Kernel suspend-to-RAM unavailable (Operation not permitted (os error 1)), holding in soft sleep
[HB up=97.94s pid=1100 rss=20780kB MemFree:269468 MemAvailable:362392 leda=0 ledb=0]
[sleep] Woke from kernel suspend-to-RAM (after soft-sleep retry)
[input] Power key released on /dev/input/event2 (EVIOCGRAB)
[time] Kernel timezone already matches localtime (wake, minuteswest=-480, offset_secs=28800)
[hw] resume_frontlight: target=(b=45%, w=48%) -> actual=(b=45%, w=48%)
[wake] Post-wake keyboard probe: existing=None evdev_connected=false
[bt-wake] Scheduled OnWake (sleep_epoch=2, evdev=false, cancel_late_suspend=false)
[bt-wake] powered=false any_connected=false agent_re_registered=false
[bt-wake] health: powered=false any_connected=false agent_re_registered=false evdev=false
[bt-wake] No uhid keyboard on wake; scheduling host reconnect in 2s
[bt-retry] Executing host reconnect for D1:XX:XX:XX:XX:72 (step=1)
[bt-mtk] BluedroidManager1.On -> OK (0.08s)
[bt-agent] AgentManager1.RegisterAgent (DisplayYesNo) -> OK
[bt-agent] BroadcastAgentManager1.RegisterAgent -> shared slot (AlreadyExists)
[bt-agent] Registered /com/kobo/bluetooth/Agent (capability="DisplayYesNo") via com.kobo.mtk.bluedroid/org/bluez
[bt-mtk] AutoReconnect(D1:XX:XX:XX:XX:72) skipped: live evdev keyboard is connected
[input] Sysfs event3 appeared: name="MOBO K2TF83J" uhid=1 dev_exists=1 target=../../devices/virtual/misc/uhid/0005:056E:1050.0002/input/input4/event3
[input] Exclusive EVIOCGRAB acquired on /dev/input/event3 (MOBO K2TF83J)
[app] Keyboard ReaderAttached: MOBO K2TF83J
[app] Active keyboard changed -> Some("MOBO K2TF83J")
[input] Attached keyboard /dev/input/event3 (MOBO K2TF83J, uhid=true, grabbed=true, gen=2, uniq=Some("72:XX:XX:XX:XX:D1") phys=None target=../../devices/virtual/misc/uhid/0005:056E:1050.0002/input/input4/event3)
[input] First key event on /dev/input/event3 (MOBO K2TF83J, gen=2): code=24 val=1 mapped=Some(O)
[app] Keyboard InputObserved: MOBO K2TF83J
[HB up=148.30s pid=1100 rss=19264kB MemFree:270268 MemAvailable:363216 leda=174 ledb=174]
[input] Power key released on /dev/input/event2 (EVIOCGRAB)
[sleep] Entering Momoji sleep...
[sleep] Could not trim /tmp/momoji.log: No such file or directory (os error 2)
[save] Persisted draft_1797936067_01.txt
[hw] suspend_frontlight: saved b=45% (raw=Some(45)), w=48% (raw=None), channels=(Some(45), Some(174), Some(174))
[bt-suspend] Disconnected MOBO K2TF83J (D1:XX:XX:XX:XX:72) before suspend
[input] Detached keyboard /dev/input/event3 (MOBO K2TF83J, gen=2) reason=poll hangup/err (revents=0x18)
[input] Sysfs event3 vanished (was ../../devices/virtual/misc/uhid/0005:056E:1050.0002/input/input4/event3)
[HB up=163.36s pid=1100 rss=20776kB MemFree:269680 MemAvailable:362628 leda=0 ledb=0]
[bt-suspend] prepare_suspend result=Acked (timeout=6000ms)
[sleep] /sys/power/state attempt 1 failed: Operation not permitted (os error 1)
[sleep] /sys/power/state attempt 2 failed: Operation not permitted (os error 1)
[sleep] /sys/power/state attempt 3 failed: Operation not permitted (os error 1)
[sleep] Kernel suspend-to-RAM unavailable (Operation not permitted (os error 1)), holding in soft sleep
[HB up=178.42s pid=1100 rss=20776kB MemFree:269588 MemAvailable:362552 leda=0 ledb=0]
[sleep] Woke from kernel suspend-to-RAM (after soft-sleep retry)
[input] Power key released on /dev/input/event2 (EVIOCGRAB)
[time] Kernel timezone already matches localtime (wake, minuteswest=-480, offset_secs=28800)
[hw] resume_frontlight: target=(b=45%, w=48%) -> actual=(b=45%, w=48%)
[wake] Post-wake keyboard probe: existing=None evdev_connected=false
[bt-wake] Scheduled OnWake (sleep_epoch=4, evdev=false, cancel_late_suspend=false)
[bt-wake] powered=false any_connected=false agent_re_registered=false
[bt-wake] health: powered=false any_connected=false agent_re_registered=false evdev=false
[bt-wake] No uhid keyboard on wake; scheduling host reconnect in 2s
[bt-retry] Executing host reconnect for D1:XX:XX:XX:XX:72 (step=1)
[bt-mtk] BluedroidManager1.On -> OK (0.08s)
[bt-agent] AgentManager1.RegisterAgent (DisplayYesNo) -> OK
[bt-agent] BroadcastAgentManager1.RegisterAgent -> shared slot (AlreadyExists)
[bt-agent] Registered /com/kobo/bluetooth/Agent (capability="DisplayYesNo") via com.kobo.mtk.bluedroid/org/bluez
[bt-mtk] AutoReconnect(D1:XX:XX:XX:XX:72) skipped: live evdev keyboard is connected
[input] Sysfs event3 appeared: name="MOBO K2TF83J" uhid=1 dev_exists=1 target=../../devices/virtual/misc/uhid/0005:056E:1050.0003/input/input5/event3
[input] Exclusive EVIOCGRAB acquired on /dev/input/event3 (MOBO K2TF83J)
[app] Keyboard ReaderAttached: MOBO K2TF83J
[app] Active keyboard changed -> Some("MOBO K2TF83J")
[input] Attached keyboard /dev/input/event3 (MOBO K2TF83J, uhid=true, grabbed=true, gen=3, uniq=Some("72:XX:XX:XX:XX:D1") phys=None target=../../devices/virtual/misc/uhid/0005:056E:1050.0003/input/input5/event3)
[input] First key event on /dev/input/event3 (MOBO K2TF83J, gen=3): code=30 val=1 mapped=Some(A)
[app] Keyboard InputObserved: MOBO K2TF83J
[HB up=218.88s pid=1100 rss=19260kB MemFree:270568 MemAvailable:363552 leda=174 ledb=174]
[key] ctx=Editor stroke=Escape => RouteToIme refresh=QualityGc16
[input] Detached keyboard /dev/input/event3 (MOBO K2TF83J, gen=3) reason=poll hangup/err (revents=0x18)
[app] Keyboard reader disconnected
[app] Active keyboard changed -> None
[bt-retry] Keyboard disconnected; waiting 5s before host reconnect (D1:XX:XX:XX:XX:72)
[input] Sysfs event3 vanished (was ../../devices/virtual/misc/uhid/0005:056E:1050.0003/input/input5/event3)
[HB up=233.93s pid=1100 rss=19456kB MemFree:270304 MemAvailable:363336 leda=174 ledb=174]
[touch] native=(42,1386) logical=(1386,1029) orient=90 ctx=Editor => MenuTrigger refresh=QualityGc16
[touch] native=(105,1000) logical=(1000,966) orient=90 ctx=OverlayMenu => Menu(ArmExitConfirm) refresh=QualityGc16
[touch] native=(100,973) logical=(973,971) orient=90 ctx=OverlayMenu => Menu(ConfirmExit) refresh=None
[shutdown] Final persistence outcome: manuscript=Saved, configuration=Saved, ime_learning=Saved
[bt-suspend] prepare_suspend result=Acked (timeout=6000ms)
[bt-shutdown] suspend=Acked worker_exited=true
[momoji] Exit reason=ReturnToKobo, Bluetooth activated=true
[momoji] Returning to Kobo...  Rebooting cleanly...
=== EXIT code=0 Tue Dec 22 23:37:43 CST 2026 ===
--- UPTIME AFTER ---
 23:37:43 up 4 min,  0 users,  load average: 4.93, 2.41, 0.94
--- BACKLIGHT AFTER ---
leda=174 ledb=174
--- MEM AFTER ---
MemTotal:         448932 kB
MemFree:          273348 kB
MemAvailable:     368940 kB
Buffers:           10476 kB
Cached:           105420 kB
SwapTotal:             0 kB
SwapFree:              0 kB
--- PS AFTER EXIT ---
   44 root      0:00 [watchdogd]
   94 root      0:00 [btif_rxd]
 1018 root      0:00 /bin/sh /mnt/onboard/.adds/momoji/start_momoji.sh --debug
 1128 root      0:00 [mtk_stp_btm]
 1173 root      0:00 {mtkbtd-launcher} /bin/sh /usr/local/Kobo/mtkbtd-launcher.sh
 1174 root      0:00 /usr/local/Kobo/mtkbtd -skipFontLoad -platform kobo:noscreen --debug
 1180 root      0:01 /usr/bin/btservice
--- DMESG FILTERED ---
[  124.743839] .(0)[1191:bt_jni_workqueu][STP-PSM] [I]_stp_psm_do_wait: STP is waiting state for ACT, i=1, state = 3
[  124.781571] .(0)[1191:bt_jni_workqueu][STP-PSM] [I]_stp_psm_do_wait: +Total waits for ACT takes 37718 usec
[  124.782799] .(0)[1191:bt_jni_workqueu][HIF-SDIO][I]mtk_wcn_wmt_func_ctrl:OPID(4) type(0) ok
[  124.782815] .(0)[1191:bt_jni_workqueu][MTK-BT] BT_close: WMT turn off BT OK!
[  125.328275] .(0)[1100:momoji]lm3630a_bank_a_update_status_375(): Hiber FL EN [OFF] 
[  125.328293] .(0)[1100:momoji]lm3630a_bank_a_update_status_379(): Hiber FL PWR[OFF] 
[  125.334734] .(0)[1100:momoji][HWTCON ERR]hwtcon_fb_suspend xon off timer pending ! @hwtcon_fb_suspend,2248
[  125.335814] .(0)[1100:momoji]PM: Device 14000000.hwtcon failed to suspend: error -1
[  125.344884] .(0)[1100:momoji]lm3630a_bank_a_update_status_446():FL PWR [ON] 
[  125.344904] .(0)[1100:momoji]lm3630a_bank_a_update_status_450():FL EN [ON] 
[  125.919646] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: phase: [map:ff87ffff] [maxlen:19] [final:6]
[  125.919674] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: Final pad delay: 6
[  125.932150] .(0)[1100:momoji]lm3630a_bank_a_update_status_375(): Hiber FL EN [OFF] 
[  125.932167] .(0)[1100:momoji]lm3630a_bank_a_update_status_379(): Hiber FL PWR[OFF] 
[  125.939179] .(0)[1100:momoji]lm3630a_bank_a_update_status_446():FL PWR [ON] 
[  125.939204] .(0)[1100:momoji]lm3630a_bank_a_update_status_450():FL EN [ON] 
[  126.420300] .(0)[142:mmcqd/0]PM: Syncing filesystems ... 
[  126.509667] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: phase: [map:ff87ffff] [maxlen:19] [final:6]
[  126.509700] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: Final pad delay: 6
[  126.523056] .(0)[1100:momoji]lm3630a_bank_a_update_status_375(): Hiber FL EN [OFF] 
[  126.523073] .(0)[1100:momoji]lm3630a_bank_a_update_status_379(): Hiber FL PWR[OFF] 
[  126.529334] .(0)[1100:momoji][HWTCON ERR]hwtcon_fb_suspend xon off timer pending ! @hwtcon_fb_suspend,2248
[  126.530416] .(0)[1100:momoji]PM: Device 14000000.hwtcon failed to suspend: error -1
[  126.534741] .(0)[1100:momoji]lm3630a_bank_a_update_status_446():FL PWR [ON] 
[  126.534759] .(0)[1100:momoji]lm3630a_bank_a_update_status_450():FL EN [ON] 
[  139.082423] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: phase: [map:ff87ffff] [maxlen:19] [final:6]
[  139.082450] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: Final pad delay: 6
[  141.734858] .(0)[1100:momoji]lm3630a_bank_a_update_status_375(): Hiber FL EN [OFF] 
[  141.734874] .(0)[1100:momoji]lm3630a_bank_a_update_status_379(): Hiber FL PWR[OFF] 
[  141.770403] .(0)[1100:momoji]lm3630a_bank_a_update_status_446():FL PWR [ON] 
[  141.770437] .(0)[1100:momoji]lm3630a_bank_a_update_status_450():FL EN [ON] 
[  142.904356] .(0)[1100:momoji]/home/william/bsp/github/MTKNetronix/BSP/src/kernel/linux/v4.9/drivers/video/backlight/lm3630a_bl.c(1730) lm3630a_update_status(45)
[  142.904382] .(0)[1100:momoji][_lm3630a_set_FL-1291] led A c=1,b=174, led B c=3,b=174
[  146.043850] .(0)[1754:hci_thread][MTK-BT] BT_open: major 192 minor 0 (pid 1754)
[  146.101305] .(0)[1754:hci_thread][MTK-BT] BT_open: WMT turn on BT OK!
[  146.101312] .(0)[1754:hci_thread][MTK-BT] BT_open: Now it's in MTK Bluetooth Mode
[  146.101318] .(0)[1754:hci_thread][MTK-BT] BT_open: STP is ready!
[  146.101329] .(0)[1754:hci_thread][BTFWLOG]bt_state_notify: g_bt_on 0, on_off 255
[  146.239221] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: phase: [map:ff87ffff] [maxlen:19] [final:6]
[  146.239244] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: Final pad delay: 6
[  173.621765] .(0)[1191:bt_jni_workqueu][MTK-BT] BT_close: major 192 minor 0 (pid 1191)
[  173.621785] .(0)[1191:bt_jni_workqueu][BTFWLOG]bt_state_notify: g_bt_on 255, on_off 0
[  173.621792] .(0)[1191:bt_jni_workqueu][BTFWLOG]bt_state_notify: BT func off, no need to send hci cmd
[  173.621818] .(0)[1191:bt_jni_workqueu][HIF-SDIO][I]mtk_wcn_wmt_func_ctrl:wmt-exp: OPID(4) type(0) start
[  173.622035] .(0)[1191:bt_jni_workqueu][STP-PSM] [I]_stp_psm_do_wait: STP is waiting state for ACT, i=1, state = 3
[  173.661416] .(0)[1191:bt_jni_workqueu][STP-PSM] [I]_stp_psm_do_wait: +Total waits for ACT takes 39368 usec
[  173.662599] .(0)[1191:bt_jni_workqueu][HIF-SDIO][I]mtk_wcn_wmt_func_ctrl:OPID(4) type(0) ok
[  173.662616] .(0)[1191:bt_jni_workqueu][MTK-BT] BT_close: WMT turn off BT OK!
[  173.786014] .(0)[1100:momoji]/home/william/bsp/github/MTKNetronix/BSP/src/kernel/linux/v4.9/drivers/video/backlight/lm3630a_bl.c(1730) lm3630a_update_status(45)
[  173.786039] .(0)[1100:momoji][_lm3630a_set_FL-1291] led A c=1,b=174, led B c=3,b=174
--- DMESG TAIL 60 ---
[  142.904356] .(0)[1100:momoji]/home/william/bsp/github/MTKNetronix/BSP/src/kernel/linux/v4.9/drivers/video/backlight/lm3630a_bl.c(1730) lm3630a_update_status(45)
[  142.904382] .(0)[1100:momoji][_lm3630a_set_FL-1291] led A c=1,b=174, led B c=3,b=174
[  143.062323] .(0)[237:kworker/u3:1]sy7636_get_temperature():temperature = 25,reg=0x19
[  146.043850] .(0)[1754:hci_thread][MTK-BT] BT_open: major 192 minor 0 (pid 1754)
[  146.043885] .(0)[1754:hci_thread][HIF-SDIO][I]mtk_wcn_wmt_func_ctrl:wmt-exp: OPID(3) type(0) start
[  146.044136] .(0)[1754:hci_thread][STP-PSM] [I]_stp_psm_do_wait: STP is waiting state for ACT, i=1, state = 3
[  146.081666] .(0)[1754:hci_thread][STP-PSM] [I]_stp_psm_do_wait: +Total waits for ACT takes 37516 usec
[  146.101121] .(0)[1131:mtk_wmtd][WMT-CORE][I]opfunc_utc_time_sync:Send WMT_UTC_SYNC_CMD command OK!
[  146.101155] .(0)[1131:mtk_wmtd][WMT-CORE][I]wmt_core_dump_func_state:[AF FUNC ON]status(b:2 f:0 g:0 w:0 lpbk:2 coredump:0 wmt:2 ant:0 sd1:0 sd2:0 stp:0)
[  146.101287] .(0)[1754:hci_thread][HIF-SDIO][I]mtk_wcn_wmt_func_ctrl:OPID(3) type(0) ok
[  146.101305] .(0)[1754:hci_thread][MTK-BT] BT_open: WMT turn on BT OK!
[  146.101312] .(0)[1754:hci_thread][MTK-BT] BT_open: Now it's in MTK Bluetooth Mode
[  146.101318] .(0)[1754:hci_thread][MTK-BT] BT_open: STP is ready!
[  146.101329] .(0)[1754:hci_thread][BTFWLOG]bt_state_notify: g_bt_on 0, on_off 255
[  146.239221] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: phase: [map:ff87ffff] [maxlen:19] [final:6]
[  146.239244] .(0)[142:mmcqd/0]mtk-msdc 11230000.mmc: Final pad delay: 6
[  147.379800] .(0)[102:kworker/0:2]input: MOBO K2TF83J as /devices/virtual/misc/uhid/0005:056E:1050.0003/input/input5
[  147.397771] .(0)[102:kworker/0:2]hid-generic 0005:056E:1050.0003: input,hidraw0: BLUETOOTH HID v0.1b Keyboard [MOBO K2TF83J] on 
[  147.397812] .(0)[102:kworker/0:2]BOOTPROF:    147397.807732:probe: probe=hid_device_probe drv=hid-generic(c0ddb2d8)    21.096923ms
[  152.815442] .(0)[102:kworker/0:2]bd71827-power bd_work_callback():soc(c=99,v=100,clamp_soc=99),vbat(stat=(32,2),v=4172000,vmin=4170000),vsys(v=4170500,vmin=4166500),curr=-60214(avg=-21252),cc=107995218,dcap=1658,fcap=1657
[  163.054578] .(0)[102:kworker/0:2]bd71827-power bd_work_callback():soc(c=99,v=100,clamp_soc=99),vbat(stat=(32,2),v=4171333,vmin=4167333),vsys(v=4169666,vmin=4163333),curr=-30590(avg=-21252),cc=107985492,dcap=1658,fcap=1657
[  169.443368] .(0)[101:irq/48-2-0024]Interrupt(25)
[  169.443405] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=11 00 01 7F 6E 01 40 00 A0 6A 05 05 04 01 00 00 00 
[  169.443411] .(0)[101:irq/48-2-0024]
[  169.599608] .(0)[101:irq/48-2-0024]Interrupt(26)
[  169.599711] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=11 00 01 1F 6F 01 80 00 60 6A 05 05 04 01 00 00 00 
[  169.599718] .(0)[101:irq/48-2-0024]
[  169.604478] .(0)[101:irq/48-2-0024]Interrupt(27)
[  169.604509] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=07 00 01 29 6F 00 C0 
[  169.604515] .(0)[101:irq/48-2-0024]
[  171.024398] .(0)[101:irq/48-2-0024]Interrupt(28)
[  171.024435] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=11 00 01 D9 74 01 00 00 A0 E8 03 C6 03 01 00 00 00 
[  171.024441] .(0)[101:irq/48-2-0024]
[  171.149714] .(0)[101:irq/48-2-0024]Interrupt(29)
[  171.149817] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=11 00 01 5A 75 01 40 00 60 E8 03 C6 03 01 00 00 00 
[  171.149823] .(0)[101:irq/48-2-0024]
[  171.154609] .(0)[101:irq/48-2-0024]Interrupt(30)
[  171.154634] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=07 00 01 63 75 00 80 
[  171.154638] .(0)[101:irq/48-2-0024]
[  171.927372] .(0)[101:irq/48-2-0024]Interrupt(31)
[  171.927403] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=11 00 01 75 78 01 C0 00 A0 CD 03 CB 03 01 00 00 00 
[  171.927408] .(0)[101:irq/48-2-0024]
[  172.085313] .(0)[101:irq/48-2-0024]Interrupt(32)
[  172.085340] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=11 00 01 15 79 01 00 00 60 CD 03 CB 03 01 00 00 00 
[  172.085344] .(0)[101:irq/48-2-0024]
[  172.090560] .(0)[101:irq/48-2-0024]Interrupt(33)
[  172.090585] .(0)[101:irq/48-2-0024]cyttsp5_OpModeData=07 00 01 1F 79 00 40 
[  172.090589] .(0)[101:irq/48-2-0024]
[  173.292581] .(0)[102:kworker/0:2]bd71827-power bd_work_callback():soc(c=99,v=100,clamp_soc=99),vbat(stat=(32,2),v=4170750,vmin=4166000),vsys(v=4168250,vmin=4162000),curr=-43148(avg=-21252),cc=107976606,dcap=1658,fcap=1657
[  173.621765] .(0)[1191:bt_jni_workqueu][MTK-BT] BT_close: major 192 minor 0 (pid 1191)
[  173.621785] .(0)[1191:bt_jni_workqueu][BTFWLOG]bt_state_notify: g_bt_on 255, on_off 0
[  173.621792] .(0)[1191:bt_jni_workqueu][BTFWLOG]bt_state_notify: BT func off, no need to send hci cmd
[  173.621818] .(0)[1191:bt_jni_workqueu][HIF-SDIO][I]mtk_wcn_wmt_func_ctrl:wmt-exp: OPID(4) type(0) start
[  173.622035] .(0)[1191:bt_jni_workqueu][STP-PSM] [I]_stp_psm_do_wait: STP is waiting state for ACT, i=1, state = 3
[  173.661416] .(0)[1191:bt_jni_workqueu][STP-PSM] [I]_stp_psm_do_wait: +Total waits for ACT takes 39368 usec
[  173.662488] .(0)[1131:mtk_wmtd][WMT-CORE][I]wmt_core_dump_func_state:[AF FUNC OFF]status(b:0 f:0 g:0 w:0 lpbk:2 coredump:0 wmt:2 ant:0 sd1:0 sd2:0 stp:0)
[  173.662599] .(0)[1191:bt_jni_workqueu][HIF-SDIO][I]mtk_wcn_wmt_func_ctrl:OPID(4) type(0) ok
[  173.662616] .(0)[1191:bt_jni_workqueu][MTK-BT] BT_close: WMT turn off BT OK!
[  173.786014] .(0)[1100:momoji]/home/william/bsp/github/MTKNetronix/BSP/src/kernel/linux/v4.9/drivers/video/backlight/lm3630a_bl.c(1730) lm3630a_update_status(45)
[  173.786039] .(0)[1100:momoji][_lm3630a_set_FL-1291] led A c=1,b=174, led B c=3,b=174
=== END CAPTURE (action=reboot) ===
```
