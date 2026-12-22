# 2026-12-22 Bluetooth Cold Activation, Direct Connect & Discoverable Reconnect Probe

> Context: RNDIS SSH root shell and Momoji runtime logs during Classic BR/EDR HID keyboard (`MOBO K2TF83J`) reconnect reliability investigation.
> Device/FW: Kobo Clara BW N365, FW 4.46.23852.
> Scope: `/etc/bluetooth/main.conf` and `bt_stack.conf`, `BluedroidManager1.On` cold activation timing, `Device1.Pair()` `Trusted` requirement, direct `Device1.Connect()` on unpaired Classic HID (with `dbus-monitor` excerpt), post-reboot `Connect()` timeouts, `Adapter1.Discoverable` check, Knob A (`Discoverable=true`) reconnect verification, `Adapter1.DiscoverableTimeout` (`5` / `0` / `3600` s) expiry behavior, and key Momoji log excerpts.
> Authority: [Hardware SSOT](../kobo-clara-bw.md); this file preserves redacted raw evidence only.
> Redaction & excerpts: Line endings normalized to LF; paired keyboard MAC redacted to `D1:XX:XX:XX:XX:72` (`d1:xx:xx:xx:xx:72`, `D1_XX_XX_XX_XX_72`, reversed `72:XX:XX:XX:XX:D1`); local adapter MAC redacted to `XX:XX:XX:XX:XX:XX`; Windows username redacted to `<user>`; no `LinkKey` or `LE_LOCAL_KEY_*` values present (`bt_config.conf` printed keys only). The `dbus-monitor` block is an excerpt of Step 2B signals (lines 1079-1162 and 1335-1420), and Momoji/Round 1-2 blocks are verbatim line-range excerpts.

## 1. SSH Probe Transcript (`main.conf`, `bt_stack.conf`, Cold `On`, `Pair` w/o `Trusted`, Direct `Connect`, Post-Reboot `Connect` & Daemon Restart)

```text
Windows PowerShell 5.1
Copyright (C) Microsoft Corporation.著作權所有，並保留一切權利。

PS C:\Users\<user>> ssh root@192.168.7.2
[root@kobo ~]# echo "=== 0. BASELINE ==="
=== 0. BASELINE ===
[root@kobo ~]# ls -l /dev/stpbt /dev/uhid /dev/input/ 2>&1
btservice|nickel|momoji' | grep -v grep
echo "--- main.conf ---"
cat /etc/bluetooth/main.conf 2>&1
echo "--- bt_stack.conf ---"
grep -v '^#' /etc/bluetooth/bt_stack.conf | grep -v '^$' 2>&1
echo "--- bt_config.conf keys only ---"
awk '/^\[/{s=$0} /^[A-Za-z]/{split($0,a,"="); gsub(/^[ \t]+|[ \t]+$/,"",a[ls: /dev/stpbt: No such file or directory
crw-rw----    1 root     root       10, 239 May 15  2025 /dev/uhid

/dev/input/:
total 0
drwxr-xr-x    2 root     root           100 Dec 22 20:20 by-path
1]); print s" :: "a[1]}' /data/misc/bluedroid/bt_config.conf 2>&1crw-r-----    1 root     root       13,  64 May 15  2025 event0
crw-r-----    1 root     root       13,  65 May 15  2025 event1
crw-r-----    1 root     root       13,  66 May 15  2025 event2
[root@kobo ~]# ps | grep -E 'wmt|mtkbtd|btservice|nickel|momoji' | grep -v grep
  360 root      0:06 /usr/local/Kobo/nickel -platform kobo -skipFontLoad
[root@kobo ~]# echo "--- main.conf ---"
--- main.conf ---
[root@kobo ~]# cat /etc/bluetooth/main.conf 2>&1
[General]
Name=Kobo
InitVolume=false

[Policy]
ReconnectAttempts=10
ReconnectUUIDs=00001124-0000-1000-8000-00805f9b34fb,0000110b-0000-1000-8000-00805f9b34fb
ReconnectIntervals=1,2,4,8,16,32,64
[root@kobo ~]# echo "--- bt_stack.conf ---"
--- bt_stack.conf ---
[root@kobo ~]# grep -v '^#' /etc/bluetooth/bt_stack.conf | grep -v '^$' 2>&1
BtSnoopLogOutput=false
BtSnoopFileName=/var/log/btsnoop_hci.log
BtSnoopSaveLog=false
BtSnoopLogMode=0
BtSnoopMaxLogFileSize=30000000
BtSnoopTrimmedPacketSize=1026
BtSnoopMaxFileNum=0
MWTraceConf=true
TRC_MW_COMM=3
TRC_MW_GAP=3
TRC_MW_A2DP=3
TRC_MW_AVRCP=3
TRC_MW_HID=3
TRC_MW_SPP=3
TRC_MW_GATT=3
TRC_MW_HFP=3
TRC_MW_PB=3
TRC_MW_UPL=3
TRC_MW_MESH=3
TraceConf=true
TRC_BTM=2
TRC_HCI=2
TRC_L2CAP=2
TRC_RFCOMM=2
TRC_OBEX=2
TRC_AVCT=2
TRC_AVDT=2
TRC_AVRC=2
TRC_AVDT_SCB=2
TRC_AVDT_CCB=2
TRC_A2D=2
TRC_SDP=2
TRC_GATT=2
TRC_SMP=2
TRC_BTAPP=2
TRC_BTIF=2
TRC_GAP=2
TRC_BNEP=2
TRC_PAN=2
BtStackLog2File=false
BtStackLogOnly2File=true
BtStackLogSlice=false
BtStackLogFileSize=3000000
BtStackLogMaxFileNum=2
BtStackFileName=/var/log/bt_stack.log
BtStackLogBufSize=100000
BtStackLogTimeout=10
BtStackSaveLog=false
BtStackLogLevel=4
BtStackA2dpLogLevel=1
BtSnoopLogPure=false
BtSnoopPureName=/var/log/btsnoop_pure.log
BtPicusParam=
mt66xx_fwlog_level=0
mt66xx_fwlog_path=/var/log/stp_dump
mt66xx_fwlog_size=5120000
mt66xx_fwlog_count=5
[root@kobo ~]# echo "--- bt_config.conf keys only ---"
--- bt_config.conf keys only ---
[root@kobo ~]# awk '/^\[/{s=$0} /^[A-Za-z]/{split($0,a,"="); gsub(/^[ \t]+|[ \t]+$/,"",a[1]); print s"
 :: "a[1]}' /data/misc/bluedroid/bt_config.conf 2>&1
[Info] :: FileSource
[Info] :: TimeCreated
[Adapter] :: Address
[Adapter] :: LE_LOCAL_KEY_IRK
[Adapter] :: LE_LOCAL_KEY_IR
[Adapter] :: LE_LOCAL_KEY_DHK
[Adapter] :: Name
[Adapter] :: LE_LOCAL_KEY_ER
[Adapter] :: ScanMode
[root@kobo ~]#
[root@kobo ~]#
[root@kobo ~]# echo "=== 1. BluedroidManager1.On 15s TEST ==="
=== 1. BluedroidManager1.On 15s TEST ===
[root@kobo ~]# killall mtkbtd btservice 2>/dev/null
int-reply --reply-timeout=15000 \
  --dest=com.kobo.mtk.bluedroid / \
  com.kobo.bluetooth.BluedroidManager1.On 2>&1
echo "on_rc=$?"
echo -n "T1="; cat /proc/uptime
dbus-send --system --print-reply --reply-timeout=5000 \
  --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 \
  org.freedesktop.DBus.Properties.Get \
  string:org.bluez.Adapter1 string:Powered 2>&1
ps | grep -E 'mtkbtd|btservice' | grep -v grep[root@kobo ~]# sleep 2
[root@kobo ~]# ps | grep -E 'mtkbtd|btservice|wmt_launcher' | grep -v grep
 1171 root      0:00 /usr/bin/wmt_launcher -p /lib/firmware
[root@kobo ~]# echo -n "T0="; cat /proc/uptime
T0=331.51 273.65
[root@kobo ~]# dbus-send --system --print-reply --reply-timeout=15000 \
>   --dest=com.kobo.mtk.bluedroid / \
>   com.kobo.bluetooth.BluedroidManager1.On 2>&1
method return sender=:1.13 -> dest=:1.12 reply_serial=2
[root@kobo ~]# echo "on_rc=$?"
on_rc=0
[root@kobo ~]# echo -n "T1="; cat /proc/uptime
T1=334.66 276.61
[root@kobo ~]# dbus-send --system --print-reply --reply-timeout=5000 \
>   --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 \
>   org.freedesktop.DBus.Properties.Get \
>   string:org.bluez.Adapter1 string:Powered 2>&1
method return sender=:1.13 -> dest=:1.14 reply_serial=2
   variant       boolean false
[root@kobo ~]# ps | grep -E 'mtkbtd|btservice' | grep -v grep
 1259 root      0:00 {mtkbtd-launcher} /bin/sh /usr/local/Kobo/mtkbtd-launcher.sh
 1260 root      0:00 /usr/local/Kobo/mtkbtd -skipFontLoad -platform kobo:noscreen --debug
 1262 root      0:00 /usr/bin/btservice
[root@kobo ~]#
[root@kobo ~]#  echo "=== 2. momoji bt no scan ==="
=== 2. momoji bt no scan ===
[root@kobo ~]# DEV=/org/bluez/hci0/dev_D1_XX_XX_XX_XX_72
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 org.blue
z.Adapter1.StartDiscovery
ply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 org.bluez.Adapter1.StopDiscovery
dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid $DEV org.freedesktop.DBus.Properties.GetAll string:org.bluez.Device1 2>&1method return sender=:1.23 -> dest=:1.31 reply_serial=2
[root@kobo ~]# sleep 5
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 org.blue
z.Adapter1.StopDiscovery
method return sender=:1.23 -> dest=:1.32 reply_serial=2
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid $DEV org.freedesktop.DBu
s.Properties.GetAll string:org.bluez.Device1 2>&1
method return sender=:1.23 -> dest=:1.33 reply_serial=2
   array [
      dict entry(
         string "Adapter"
         variant             object path "/org/bluez/hci0"
      )
      dict entry(
         string "Address"
         variant             string "D1:XX:XX:XX:XX:72"
      )
      dict entry(
         string "Alias"
         variant             string ""
      )
      dict entry(
         string "Appearance"
         variant             uint16 0
      )
      dict entry(
         string "Blocked"
         variant             boolean false
      )
      dict entry(
         string "Class"
         variant             uint32 9536
      )
      dict entry(
         string "Connected"
         variant             boolean false
      )
      dict entry(
         string "Icon"
         variant             string "input-keyboard"
      )
      dict entry(
         string "LegacyPairing"
         variant             boolean false
      )
      dict entry(
         string "Modalias"
         variant             string ""
      )
      dict entry(
         string "Name"
         variant             string ""
      )
      dict entry(
         string "Paired"
         variant             boolean false
      )
      dict entry(
         string "RSSI"
         variant             int16 -88
      )
      dict entry(
         string "ServicesResolved"
         variant             boolean false
      )
      dict entry(
         string "Trusted"
         variant             boolean false
      )
      dict entry(
         string "UUIDs"
         variant             array [
            ]
      )
   ]
[root@kobo ~]# echo "=== 2A. PAIR AND OBSERVE 8s ==="
=== 2A. PAIR AND OBSERVE 8s ===
[root@kobo ~]# echo -n "PAIR_T0="; cat /proc/uptime
PAIR_T0=eply-timeout=30000 \
  --dest=com.kobo.mtk.bluedroid $DEV org.bluez.Device1.Pair 2>&1
echo "pair_rc=$?"
echo -n "PAIR_T1="; cat /proc/uptime
for i in 1 2 3 4 5 6 7 8; do
  sleep 1
  echo "--- +${i}s ---"
  dbus-send --system --print-reply --reply-timeout=2000 \
    --dest=com.kobo.mtk.bluedroid $DEV \
    org.freedesktop.DBus.Properties.GetAll string:org.bluez.Device1 2>&1 \
    | grep -E 'string "(Connected|Paired|ServicesResolved|Trusted|Name|UUIDs)"|boolean|00001124'
  ech556.44 495.94
[root@kobo ~]# dbus-send --system --print-reply --reply-timeout=30000 \
>   --dest=com.kobo.mtk.bluedroid $DEV org.bluez.Device1.Pair 2>&1
o "sysfs=$(ls /sys/class/input/) | dev=$(ls /dev/input/)"
doneError org.bluez.Error.InvalidArguments: device must be trusted before pairing
[root@kobo ~]# echo "pair_rc=$?"
pair_rc=1
[root@kobo ~]# echo -n "PAIR_T1="; cat /proc/uptime
PAIR_T1=556.48 495.94
[root@kobo ~]# for i in 1 2 3 4 5 6 7 8; do
>   sleep 1
>   echo "--- +${i}s ---"
>   dbus-send --system --print-reply --reply-timeout=2000 \
>     --dest=com.kobo.mtk.bluedroid $DEV \
>     org.freedesktop.DBus.Properties.GetAll string:org.bluez.Device1 2>&1 \
>     | grep -E 'string "(Connected|Paired|ServicesResolved|Trusted|Name|UUIDs)"|boolean|00001124'
>   echo "sysfs=$(ls /sys/class/input/) | dev=$(ls /dev/input/)"
> done
--- +1s ---
         variant             boolean false
         string "Connected"
         variant             boolean false
         variant             boolean false
         string "Name"
         string "Paired"
         variant             boolean false
         string "ServicesResolved"
         variant             boolean false
         string "Trusted"
         variant             boolean false
         string "UUIDs"
sysfs=event0
event1
event2
input0
input1
input2 | dev=by-path
event0
event1
event2
--- +2s ---
         variant             boolean false
         string "Connected"
         variant             boolean false
         variant             boolean false
         string "Name"
         string "Paired"
         variant             boolean false
         string "ServicesResolved"
         variant             boolean false
         string "Trusted"
         variant             boolean false
         string "UUIDs"
sysfs=event0
event1
event2
input0
input1
input2 | dev=by-path
event0
event1
event2
--- +3s ---
         variant             boolean false
         string "Connected"
         variant             boolean false
         variant             boolean false
         string "Name"
         string "Paired"
         variant             boolean false
         string "ServicesResolved"
         variant             boolean false
         string "Trusted"
         variant             boolean false
         string "UUIDs"
sysfs=event0
event1
event2
input0
input1
input2 | dev=by-path
event0
event1
event2
--- +4s ---
         variant             boolean false
         string "Connected"
         variant             boolean false
         variant             boolean false
         string "Name"
         string "Paired"
         variant             boolean false
         string "ServicesResolved"
         variant             boolean false
         string "Trusted"
         variant             boolean false
         string "UUIDs"
sysfs=event0
event1
event2
input0
input1
input2 | dev=by-path
event0
event1
event2
--- +5s ---
         variant             boolean false
         string "Connected"
         variant             boolean false
         variant             boolean false
         string "Name"
         string "Paired"
         variant             boolean false
         string "ServicesResolved"
         variant             boolean false
         string "Trusted"
         variant             boolean false
         string "UUIDs"
sysfs=event0
event1
event2
input0
input1
input2 | dev=by-path
event0
event1
event2
--- +6s ---
         variant             boolean false
         string "Connected"
         variant             boolean false
         variant             boolean false
         string "Name"
         string "Paired"
         variant             boolean false
         string "ServicesResolved"
         variant             boolean false
         string "Trusted"
         variant             boolean false
         string "UUIDs"
sysfs=event0
event1
event2
input0
input1
input2 | dev=by-path
event0
event1
event2
--- +7s ---
         variant             boolean false
         string "Connected"
         variant             boolean false
         variant             boolean false
         string "Name"
         string "Paired"
         variant             boolean false
         string "ServicesResolved"
         variant             boolean false
         string "Trusted"
         variant             boolean false
         string "UUIDs"
sysfs=event0
event1
event2
input0
input1
input2 | dev=by-path
event0
event1
event2
--- +8s ---
         variant             boolean false
         string "Connected"
         variant             boolean false
         variant             boolean false
         string "Name"
         string "Paired"
         variant             boolean false
         string "ServicesResolved"
         variant             boolean false
         string "Trusted"
         variant             boolean false
         string "UUIDs"
sysfs=event0
event1
event2
input0
input1
input2 | dev=by-path
event0
event1
event2
[root@kobo ~]# echo "=== 2B. CONNECT AFTER SETTLE ==="
=== 2B. CONNECT AFTER SETTLE ===
[root@kobo ~]# echo -n "CONN_T0="; cat /proc/uptime
CONN_T0=conn_rc=$?"
echo -n "CONN_T1="; cat /proc/uptime
sleep 3
echo "sysfs=$(ls /sys/class/input/) | dev=$(ls /dev/input/)"
awk '/^\[/{s=$0} /^[A-Za-z]/{split($0,a,"="); gsub(/^[ \t]+|[ \t]+$/,"",a[575.27 514.24
[root@kobo ~]# dbus-send --system --print-reply --reply-timeout=20000 \
>   --dest=com.kobo.mtk.bluedroid $DEV org.bluez.Device1.Connect 2>&1
1]); print s" :: "a[1]}' /data/misc/bluedroid/bt_config.confmethod return sender=:1.23 -> dest=:1.43 reply_serial=2
[root@kobo ~]# echo "conn_rc=$?"
conn_rc=0
[root@kobo ~]# echo -n "CONN_T1="; cat /proc/uptime
CONN_T1=576.74 515.58
[root@kobo ~]# sleep 3
[root@kobo ~]# echo "sysfs=$(ls /sys/class/input/) | dev=$(ls /dev/input/)"
sysfs=event0
event1
event2
event3
input0
input1
input2
input3 | dev=by-path
event0
event1
event2
event3
[root@kobo ~]# awk '/^\[/{s=$0} /^[A-Za-z]/{split($0,a,"="); gsub(/^[ \t]+|[ \t]+$/,"",a[1]); print s"
 :: "a[1]}' /data/misc/bluedroid/bt_config.conf
[Info] :: FileSource
[Info] :: TimeCreated
[Adapter] :: Address
[Adapter] :: LE_LOCAL_KEY_IRK
[Adapter] :: LE_LOCAL_KEY_IR
[Adapter] :: LE_LOCAL_KEY_DHK
[Adapter] :: Name
[Adapter] :: LE_LOCAL_KEY_ER
[Adapter] :: ScanMode
[d1:xx:xx:xx:xx:72] :: Timestamp
[d1:xx:xx:xx:xx:72] :: DevClass
[d1:xx:xx:xx:xx:72] :: DevType
[d1:xx:xx:xx:xx:72] :: AddrType
[d1:xx:xx:xx:xx:72] :: Name
[d1:xx:xx:xx:xx:72] :: Manufacturer
[d1:xx:xx:xx:xx:72] :: LmpVer
[d1:xx:xx:xx:xx:72] :: LmpSubVer
[d1:xx:xx:xx:xx:72] :: LinkKeyType
[d1:xx:xx:xx:xx:72] :: PinLength
[d1:xx:xx:xx:xx:72] :: LinkKey
[d1:xx:xx:xx:xx:72] :: HidAttrMask
[d1:xx:xx:xx:xx:72] :: HidSubClass
[d1:xx:xx:xx:xx:72] :: HidAppId
[d1:xx:xx:xx:xx:72] :: HidVendorId
[d1:xx:xx:xx:xx:72] :: HidProductId
[d1:xx:xx:xx:xx:72] :: HidVersion
[d1:xx:xx:xx:xx:72] :: HidCountryCode
[d1:xx:xx:xx:xx:72] :: HidSSRMaxLatency
[d1:xx:xx:xx:xx:72] :: HidSSRMinTimeout
[d1:xx:xx:xx:xx:72] :: HidDescriptor
[root@kobo ~]# Connection to 192.168.7.2 closed by remote host.
Connection to 192.168.7.2 closed.
PS C:\Users\<user>>
PS C:\Users\<user>> ssh root@192.168.7.2
[root@kobo ~]# DEV=/org/bluez/hci0/dev_D1_XX_XX_XX_XX_72
[root@kobo ~]# echo "=== 3-1. RECONNECT EXISTING BOND ==="
=== 3-1. RECONNECT EXISTING BOND ===
[root@kobo ~]# for n in mtkbtd btservice wmt_launcher; do
>   for d in /proc/[0-9]*; do
>     [ "$(cat "$d/comm" 2>/dev/null)" = "$n" ] || continue
>     echo "$n pid=${d#/proc/} $(grep Threads "$d/status")"
>   done
> done
mtkbtd pid=1152 Threads:        3
btservice pid=1154 Threads:     18
wmt_launcher pid=1129 Threads:  1
[root@kobo ~]# dbus-send --system --print-reply --reply-timeout=3000 \
>   --dest=com.kobo.mtk.bluedroid $DEV \
>   org.freedesktop.DBus.Properties.GetAll string:org.bluez.Device1 2>&1
method return sender=:1.3 -> dest=:1.165 reply_serial=2
   array [
      dict entry(
         string "Adapter"
         variant             object path "/org/bluez/hci0"
      )
      dict entry(
         string "Address"
         variant             string "D1:XX:XX:XX:XX:72"
      )
      dict entry(
         string "Alias"
         variant             string ""
      )
      dict entry(
         string "Appearance"
         variant             uint16 0
      )
      dict entry(
         string "Blocked"
         variant             boolean false
      )
      dict entry(
         string "Class"
         variant             uint32 9536
      )
      dict entry(
         string "Connected"
         variant             boolean false
      )
      dict entry(
         string "Icon"
         variant             string "input-keyboard"
      )
      dict entry(
         string "LegacyPairing"
         variant             boolean false
      )
      dict entry(
         string "Modalias"
         variant             string ""
      )
      dict entry(
         string "Name"
         variant             string "MOBO K2TF83J"
      )
      dict entry(
         string "Paired"
         variant             boolean true
      )
      dict entry(
         string "RSSI"
         variant             int16 -127
      )
      dict entry(
         string "ServicesResolved"
         variant             boolean true
      )
      dict entry(
         string "Trusted"
         variant             boolean true
      )
      dict entry(
         string "UUIDs"
         variant             array [
               string "00001124-0000-1000-8000-00805f9b34fb"
               string "DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF"
            ]
      )
   ]
[root@kobo ~]# echo -n "T0="; cat /proc/uptime
T0=152.39 124.75
[root@kobo ~]# dbus-send --system --print-reply --reply-timeout=20000 \
>   --dest=com.kobo.mtk.bluedroid $DEV org.bluez.Device1.Connect 2>&1

Error org.bluez.Error.Failed: connection failed
[root@kobo ~]# echo "rc=$?"
rc=1
[root@kobo ~]# echo -n "T1="; cat /proc/uptime
T1=158.37 130.68
[root@kobo ~]# echo "sysfs=$(ls /sys/class/input/) | dev=$(ls /dev/input/)"
sysfs=event0
event1
event2
input0
input1
input2 | dev=by-path
event0
event1
event2
[root@kobo ~]# dmesg | grep -iE 'uhid|hid|stpbt|wmt|btif' | tail -n 20
[   86.885826] .(0)[1110:mtk_wmtd_worker][MTK-WIFI] register_set_p2p_mode_handler[I]: (pid 1110) register set p2p mode handler   (null)
[   86.885831] .(0)[1110:mtk_wmtd_worker][MTK-WIFI] update_driver_loaded_status[I]: update_driver_loaded_status: 0
[   86.885862] .(0)[1110:mtk_wmtd_worker][wlan][1110]kalPerMonDisable:(SW4 INFO) enter kalPerMonDisable
[   86.897735] .(0)[1110:mtk_wmtd_worker][wlan][1110]wlanOffStopWlanThreads:(INIT INFO) wlan thread stopped
[   86.897827] .(0)[1110:mtk_wmtd_worker][wlan][1110]halHifPowerOffWifi:(INIT INFO) Power off Wi-Fi!
[   86.897885] .(0)[1110:mtk_wmtd_worker]padding for alignment
[   86.897920] .(0)[1110:mtk_wmtd_worker][wlan][1110]wlanCheckWifiFunc:(INIT INFO) Handle pending interrupt
[   86.921370] .(0)[1110:mtk_wmtd_worker][wlan][1110]wlanCheckWifiFunc:(INIT INFO) Wi-Fi power off done!
[   86.926858] .(0)[1110:mtk_wmtd_worker][wlan][1110]aisFsmUninit:(SW1 INFO) ->aisFsmUninit(0)
[   86.926876] .(0)[1110:mtk_wmtd_worker][wlan][1110]aisFsmFlushRequest:(AIS INFO) aisFsmFlushRequest 0
[   86.926895] .(0)[1110:mtk_wmtd_worker][wlan][1110]rsnFlushPmkid:(RSN INFO) [0] Flush Pmkid total:0
[   86.926902] .(0)[1110:mtk_wmtd_worker][wlan][1110]scnUninit:(SCN INFO) scnUninit()
[   86.927061] .(0)[1110:mtk_wmtd_worker][wlan][1110]wlanRemove:(INIT INFO) HAL_LP_OWN_SET(1)
[   86.992055] .(0)[1110:mtk_wmtd_worker][wlan][1110]halUninitMsduTokenInfo:(HAL INFO) Msdu Token Uninit: Tot[512] Used[0]
[   87.021821] .(0)[1110:mtk_wmtd_worker][WMT-FUNC][W]wmt_func_wifi_off:WMT-FUNC: wmt call wlan remove ok
[   87.022008] .(0)[1110:mtk_wmtd_worker][STP-PSM] [I]_stp_psm_do_wait: STP is waiting state for ACT, i=1, state = 3
[   87.061837] .(0)[1110:mtk_wmtd_worker][STP-PSM] [I]_stp_psm_do_wait: +Total waits for ACT takes 39815 usec
[   87.061971] .(0)[1110:mtk_wmtd_worker][WMT-CORE][I]wmt_core_dump_func_state:[AF FUNC OFF]status(b:2 f:0 g:0 w:0 lpbk:2 coredump:0 wmt:2 ant:0 sd1:0 sd2:0 stp:0)
[   87.062003] .(0)[1095:momoji][HIF-SDIO][I]mtk_wcn_wmt_func_ctrl:OPID(33) type(3) ok
[   87.062010] .(0)[1095:momoji][MTK-WIFI] WIFI_write[I]: WMT turn off WIFI OK!
[root@kobo ~]# echo "=== 3-2. AFTER KEYPRESS ON KB ==="
=== 3-2. AFTER KEYPRESS ON KB ===
[root@kobo ~]# echo "sysfs=$(ls /sys/class/input/) | dev=$(ls /dev/input/)"
sysfs=event0
event1
event2
input0
input1
input2 | dev=by-path
event0
event1
event2
[root@kobo ~]# dbus-send --system --print-reply --reply-timeout=3000 \
>   --dest=com.kobo.mtk.bluedroid $DEV \
>   org.freedesktop.DBus.Properties.Get string:org.bluez.Device1 string:Connected 2>&1
method return sender=:1.3 -> dest=:1.167 reply_serial=2
   variant       boolean false
[root@kobo ~]# echo "=== 3-3. RESTART MTK DAEMONS ONLY ==="
=== 3-3. RESTART MTK DAEMONS ONLY ===
[root@kobo ~]# killall mtkbtd btservice 2>/dev/null
 dev=$(ls /dev/input/)"[root@kobo ~]# sleep 2
[root@kobo ~]# dbus-send --system --print-reply --reply-timeout=15000 \
>   --dest=com.kobo.mtk.bluedroid / com.kobo.bluetooth.BluedroidManager1.On 2>&1
method return sender=:1.169 -> dest=:1.168 reply_serial=2
[root@kobo ~]# dbus-send --system --print-reply --reply-timeout=5000 \
>   --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 \
>   org.freedesktop.DBus.Properties.Set \
>   string:org.bluez.Adapter1 string:Powered variant:boolean:true 2>&1
method return sender=:1.169 -> dest=:1.170 reply_serial=2
[root@kobo ~]# sleep 2
[root@kobo ~]# echo -n "T0="; cat /proc/uptime
T0=292.78 264.09
[root@kobo ~]# dbus-send --system --print-reply --reply-timeout=20000 \
>   --dest=com.kobo.mtk.bluedroid $DEV org.bluez.Device1.Connect 2>&1

Error org.bluez.Error.Failed: connection timeout
[root@kobo ~]# echo "rc=$?"
rc=1
[root@kobo ~]# echo -n "T1="; cat /proc/uptime
T1=308.01 279.21
[root@kobo ~]# echo "sysfs=$(ls /sys/class/input/) | dev=$(ls /dev/input/)"
sysfs=event0
event1
event2
input0
input1
input2 | dev=by-path
event0
event1
event2
[root@kobo ~]# Connection to 192.168.7.2 closed by remote host.
Connection to 192.168.7.2 closed.
PS C:\Users\<user>>
```

## 2. Step 2B `dbus-monitor --system` Signal Excerpt (Direct `Device1.Connect()` on Unpaired Classic HID)

Lines 1079-1162 (`Connected=true`, `InterfacesAdded` with `Paired=true`, `Trusted=false`, `ServicesResolved=false`, `UUIDs=[]`):

```text
signal sender=:1.23 -> dest=(null destination) serial=63 path=/org/bluez/hci0/dev_D1_XX_XX_XX_XX_72; interface=org.freedesktop.DBus.Properties; member=PropertiesChanged
   string "org.bluez.Device1"
   array [
      dict entry(
         string "Connected"
         variant             boolean true
      )
   ]
   array [
   ]
signal sender=:1.23 -> dest=(null destination) serial=64 path=/; interface=org.freedesktop.DBus.ObjectManager; member=InterfacesAdded
   object path "/org/bluez/hci0/dev_D1_XX_XX_XX_XX_72"
   array [
      dict entry(
         string "org.bluez.Device1"
         array [
            dict entry(
               string "Adapter"
               variant                   object path "/org/bluez/hci0"
            )
            dict entry(
               string "Address"
               variant                   string "D1:XX:XX:XX:XX:72"
            )
            dict entry(
               string "Alias"
               variant                   string ""
            )
            dict entry(
               string "Appearance"
               variant                   uint16 0
            )
            dict entry(
               string "Blocked"
               variant                   boolean false
            )
            dict entry(
               string "Class"
               variant                   uint32 9536
            )
            dict entry(
               string "Connected"
               variant                   boolean true
            )
            dict entry(
               string "Icon"
               variant                   string "input-keyboard"
            )
            dict entry(
               string "LegacyPairing"
               variant                   boolean false
            )
            dict entry(
               string "Modalias"
               variant                   string ""
            )
            dict entry(
               string "Name"
               variant                   string "MOBO K2TF83J"
            )
            dict entry(
               string "Paired"
               variant                   boolean true
            )
            dict entry(
               string "RSSI"
               variant                   int16 -127
            )
            dict entry(
               string "ServicesResolved"
               variant                   boolean false
            )
            dict entry(
               string "Trusted"
               variant                   boolean false
            )
            dict entry(
               string "UUIDs"
               variant                   array [
                  ]
            )
         ]
      )
   ]
```

Lines 1335-1420 (`PropertiesChanged Paired=true`, `InterfacesAdded` with `ServicesResolved=true`, `UUIDs=[00001124, DEADBEEF]`):

```text
signal sender=:1.23 -> dest=(null destination) serial=69 path=/org/bluez/hci0/dev_D1_XX_XX_XX_XX_72; interface=org.freedesktop.DBus.Properties; member=PropertiesChanged
   string "org.bluez.Device1"
   array [
      dict entry(
         string "Paired"
         variant             boolean true
      )
   ]
   array [
   ]
signal sender=:1.23 -> dest=(null destination) serial=70 path=/; interface=org.freedesktop.DBus.ObjectManager; member=InterfacesAdded
   object path "/org/bluez/hci0/dev_D1_XX_XX_XX_XX_72"
   array [
      dict entry(
         string "org.bluez.Device1"
         array [
            dict entry(
               string "Adapter"
               variant                   object path "/org/bluez/hci0"
            )
            dict entry(
               string "Address"
               variant                   string "D1:XX:XX:XX:XX:72"
            )
            dict entry(
               string "Alias"
               variant                   string ""
            )
            dict entry(
               string "Appearance"
               variant                   uint16 0
            )
            dict entry(
               string "Blocked"
               variant                   boolean false
            )
            dict entry(
               string "Class"
               variant                   uint32 9536
            )
            dict entry(
               string "Connected"
               variant                   boolean true
            )
            dict entry(
               string "Icon"
               variant                   string "input-keyboard"
            )
            dict entry(
               string "LegacyPairing"
               variant                   boolean false
            )
            dict entry(
               string "Modalias"
               variant                   string ""
            )
            dict entry(
               string "Name"
               variant                   string "MOBO K2TF83J"
            )
            dict entry(
               string "Paired"
               variant                   boolean true
            )
            dict entry(
               string "RSSI"
               variant                   int16 -127
            )
            dict entry(
               string "ServicesResolved"
               variant                   boolean true
            )
            dict entry(
               string "Trusted"
               variant                   boolean false
            )
            dict entry(
               string "UUIDs"
               variant                   array [
                     string "00001124-0000-1000-8000-00805f9b34fb"
                     string "DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF"
                  ]
            )
         ]
      )
   ]
```

## 3. Adapter1 State & 5 s Scan Check (`Discoverable=false`, `Connect()` Timeout)

```text
PS C:\Users\<user>> ssh root@192.168.7.2
[root@kobo ~]# DEV=/org/bluez/hci0/dev_D1_XX_XX_XX_XX_72
[root@kobo ~]# echo "=== CHECK Y: Adapter1 + 5s Scan ==="
=== CHECK Y: Adapter1 + 5s Scan ===
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 \
>   org.freedesktop.DBus.Properties.GetAll string:org.bluez.Adapter1 2>&1
method return sender=:1.2 -> dest=:1.66 reply_serial=2
   array [
      dict entry(
         string "Address"
         variant             string "XX:XX:XX:XX:XX:XX"
      )
      dict entry(
         string "AddressType"
         variant             string "public"
      )
      dict entry(
         string "Alias"
         variant             string "Kobo"
      )
      dict entry(
         string "Class"
         variant             uint32 0
      )
      dict entry(
         string "Discoverable"
         variant             boolean false
      )
      dict entry(
         string "DiscoverableTimeout"
         variant             uint32 180
      )
      dict entry(
         string "Discovering"
         variant             boolean false
      )
      dict entry(
         string "Modalias"
         variant             string ""
      )
      dict entry(
         string "Name"
         variant             string "Kobo"
      )
      dict entry(
         string "Pairable"
         variant             boolean true
      )
      dict entry(
         string "PairableTimeout"
         variant             uint32 0
      )
      dict entry(
         string "Powered"
         variant             boolean true
      )
      dict entry(
         string "UUIDs"
         variant             array [
            ]
      )
   ]
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 org.bluez.Adapter1.StartDi
scovery
method return sender=:1.2 -> dest=:1.67 reply_serial=2
[root@kobo ~]# sleep 5
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 org.bluez.Adapter1.StopDis
covery
method return sender=:1.2 -> dest=:1.68 reply_serial=2
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid / org.freedesktop.DBus.ObjectManager.GetMa
nagedObjects 2>&1 | grep -E 'object path|string "(Address|Name|RSSI|Connected)"|int16|boolean'
         object path "/org/bluez/hci0"
                     string "Address"
                     variant                         boolean false
                     variant                         boolean false
                     string "Name"
                     variant                         boolean true
                     variant                         boolean true
         object path "/org/bluez/hci0/dev_D1_XX_XX_XX_XX_72"
                     variant                         object path "/org/bluez/hci0"
                     string "Address"
                     variant                         uint16 0
                     variant                         boolean false
                     string "Connected"
                     variant                         boolean false
                     variant                         boolean false
                     string "Name"
                     variant                         boolean true
                     string "RSSI"
                     variant                         int16 -127
                     variant                         boolean true
                     variant                         boolean true
[root@kobo ~]# ls /dev/input/
by-path  event0   event1   event2
[root@kobo ~]# dbus-send --system --print-reply --reply-timeout=20000 \
>   --dest=com.kobo.mtk.bluedroid $DEV org.bluez.Device1.Connect 2>&1
Error org.bluez.Error.Failed: connection timeout
[root@kobo ~]#
```

## 4. Knob A Verification (`Adapter1.Discoverable=true` Enables Immediate Classic HID Reconnect)

Setting `Adapter1.Discoverable=true` alone (with Wi-Fi off, no `StartDiscovery`, and no host `Device1.Connect()`) allowed `MOBO K2TF83J` on fold/unfold wake to reconnect (`event3` created, `Connected=true`) and type normally.

```text
PS C:\Users\<user>> ssh root@192.168.7.2
[root@kobo ~]# DEV=/org/bluez/hci0/dev_D1_XX_XX_XX_XX_72
[root@kobo ~]# echo "=== KNOB A: Discoverable=true ==="
=== KNOB A: Discoverable=true ===
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 \
>   org.freedesktop.DBus.Properties.Set string:org.bluez.Adapter1 string:Discoverable variant:boolean:true 2>&1
method return sender=:1.2 -> dest=:1.135 reply_serial=2
[root@kobo ~]# ls /dev/input/
bus-send --system --print-reply --dest=com.kobo.mtk.bluedroid $DEV \
  org.freedesktop.DBus.Propby-path  event0   event1   event2   event3
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid $DEV \
>   org.freedesktop.DBus.Properties.Get string:org.bluez.Device1 string:Connected 2>&1
method return sender=:1.2 -> dest=:1.165 reply_serial=2
   variant       boolean true
[root@kobo ~]#
```

## 5. Key Momoji Runtime Log Excerpts

### 5.1 Round 1 Failure Excerpt (lines 95-112: post-`Pair()` `Connect()` OK with `ServicesResolved=true` + `00001124` yet no `uhid`, retry `connection timeout`)

```text
[touch] native=(782,990) logical=(990,289) orient=90 ctx=OverlayMenu => Menu(BtToggleScan) refresh=QualityGc16
[touch] native=(643,743) logical=(743,428) orient=90 ctx=OverlayMenu => Menu(BtConnectDevice("D1:XX:XX:XX:XX:72")) refresh=QualityGc16
[bt-mtk] pre-connect /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 -> Adapter=object path "/org/bluez/hci0" | Address=string "D1:XX:XX:XX:XX:72" | Alias=string "" | Appearance=uint16 0 | Blocked=boolean false | Class=uint32 9536 | Connected=boolean false | Icon=string "input-keyboard" | LegacyPairing=boolean false | Modalias=string "" | Name=string "MOBO K2TF83J" | Paired=boolean false | RSSI=int16 -58 | ServicesResolved=boolean false | Trusted=boolean false | UUIDs=[]
[bt-mtk] Pair(D1:XX:XX:XX:XX:72) start (agent_registered=true)
[bt-mtk] Pair(D1:XX:XX:XX:XX:72) returned OK after 1.13s
[bt-mtk] post-pair /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 -> Adapter=object path "/org/bluez/hci0" | Address=string "D1:XX:XX:XX:XX:72" | Alias=string "" | Appearance=uint16 0 | Blocked=boolean false | Class=uint32 9536 | Connected=boolean false | Icon=string "input-keyboard" | LegacyPairing=boolean false | Modalias=string "" | Name=string "MOBO K2TF83J" | Paired=boolean true | RSSI=int16 -127 | ServicesResolved=boolean false | Trusted=boolean true | UUIDs=[]
[bt-mtk] post-pair managed: [D1:XX:XX:XX:XX:72(name="MOBO K2TF83J",paired=true,conn=false,hid=true)]
[bt-mtk] /dev/uhid exists=true
[bt-mtk] Connect(D1:XX:XX:XX:XX:72) OK
[bt-mtk] post-connect /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 -> Adapter=object path "/org/bluez/hci0" | Address=string "D1:XX:XX:XX:XX:72" | Alias=string "" | Appearance=uint16 0 | Blocked=boolean false | Class=uint32 9536 | Connected=boolean true | Icon=string "input-keyboard" | LegacyPairing=boolean false | Modalias=string "" | Name=string "MOBO K2TF83J" | Paired=boolean true | RSSI=int16 -127 | ServicesResolved=boolean true | Trusted=boolean true | UUIDs=[00001124-0000-1000-8000-00805f9b34fb,DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF]
[bt-mtk] post-connect HID UUID present=true
[bt-mtk] post-connect inputs: [event0(gpio-keys,uhid=0,kbd=0), event1(cyttsp5_mt,uhid=0,kbd=0), event2(bd71828-pwrkey,uhid=0,kbd=0)]
[bt-mtk] Post-pair link for D1:XX:XX:XX:XX:72 had no HID keyboard; recycling ACL and retrying Connect once
[bt-mtk] /dev/uhid exists=true
[bt-mtk] Connect(D1:XX:XX:XX:XX:72) failed: Error org.bluez.Error.Failed: connection timeout
[bt-mtk] post-pair managed: [D1:XX:XX:XX:XX:72(name="MOBO K2TF83J",paired=true,conn=false,hid=true)]
[bt-mtk] Connect(D1:XX:XX:XX:XX:72) not established: Error org.bluez.Error.Failed: connection timeout
[touch] native=(686,1084) logical=(1084,385) orient=90 ctx=OverlayMenu => Menu(BtRemoveDevice("D1:XX:XX:XX:XX:72")) refresh=QualityGc16
```

### 5.2 Round 2 Success Excerpt (lines 61-81: initial scan `Name=""`, `Class=9536`, `Icon="input-keyboard"`, `Appearance=0`, async `event3` `dev_exists=0`)

```text
[bt-mtk] pre-connect /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 -> Adapter=object path "/org/bluez/hci0" | Address=string "D1:XX:XX:XX:XX:72" | Alias=string "" | Appearance=uint16 0 | Blocked=boolean false | Class=uint32 9536 | Connected=boolean false | Icon=string "input-keyboard" | LegacyPairing=boolean false | Modalias=string "" | Name=string "" | Paired=boolean false | RSSI=int16 -53 | ServicesResolved=boolean false | Trusted=boolean false | UUIDs=[]
[bt-mtk] Pair(D1:XX:XX:XX:XX:72) start (agent_registered=true)
[bt-mtk] Pair(D1:XX:XX:XX:XX:72) returned OK after 0.65s
[bt-mtk] post-pair /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 -> Adapter=object path "/org/bluez/hci0" | Address=string "D1:XX:XX:XX:XX:72" | Alias=string "" | Appearance=uint16 0 | Blocked=boolean false | Class=uint32 9536 | Connected=boolean false | Icon=string "input-keyboard" | LegacyPairing=boolean false | Modalias=string "" | Name=string "MOBO K2TF83J" | Paired=boolean true | RSSI=int16 -127 | ServicesResolved=boolean false | Trusted=boolean true | UUIDs=[]
[bt-mtk] post-pair managed: [D1:XX:XX:XX:XX:72(name="MOBO K2TF83J",paired=true,conn=true,hid=true)]
[bt-mtk] /dev/uhid exists=true
[bt-mtk] Connect(D1:XX:XX:XX:XX:72) returned AlreadyConnected
[bt-mtk] post-connect /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 -> Adapter=object path "/org/bluez/hci0" | Address=string "D1:XX:XX:XX:XX:72" | Alias=string "" | Appearance=uint16 0 | Blocked=boolean false | Class=uint32 9536 | Connected=boolean true | Icon=string "input-keyboard" | LegacyPairing=boolean false | Modalias=string "" | Name=string "MOBO K2TF83J" | Paired=boolean true | RSSI=int16 -127 | ServicesResolved=boolean false | Trusted=boolean true | UUIDs=[]
[bt-mtk] post-connect HID UUID present=false
[bt-mtk] post-connect inputs: [event0(gpio-keys,uhid=0,kbd=0), event1(cyttsp5_mt,uhid=0,kbd=0), event2(bd71828-pwrkey,uhid=0,kbd=0)]
[bt-mtk] Post-pair link for D1:XX:XX:XX:XX:72 had no HID keyboard; recycling ACL and retrying Connect once
[bt-mtk] /dev/uhid exists=true
[bt-mtk] Connect(D1:XX:XX:XX:XX:72) OK
[bt-mtk] post-connect-retry /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 -> Adapter=object path "/org/bluez/hci0" | Address=string "D1:XX:XX:XX:XX:72" | Alias=string "" | Appearance=uint16 0 | Blocked=boolean false | Class=uint32 9536 | Connected=boolean true | Icon=string "input-keyboard" | LegacyPairing=boolean false | Modalias=string "" | Name=string "MOBO K2TF83J" | Paired=boolean true | RSSI=int16 -127 | ServicesResolved=boolean true | Trusted=boolean true | UUIDs=[00001124-0000-1000-8000-00805f9b34fb,DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF]
[bt-mtk] post-connect-retry inputs: [event0(gpio-keys,uhid=0,kbd=0), event1(cyttsp5_mt,uhid=0,kbd=0), event2(bd71828-pwrkey,uhid=0,kbd=0)]
[input] Sysfs event3 appeared: name="MOBO K2TF83J" uhid=1 dev_exists=0 target=../../devices/virtual/misc/uhid/0005:056E:1050.0001/input/input3/event3
[input] Exclusive EVIOCGRAB acquired on /dev/input/event3 (MOBO K2TF83J)
[input] Attached keyboard /dev/input/event3 (MOBO K2TF83J, uhid=true, grabbed=true, gen=1, uniq=Some("72:XX:XX:XX:XX:D1") phys=None target=../../devices/virtual/misc/uhid/0005:056E:1050.0001/input/input3/event3)
[app] Keyboard ReaderAttached: MOBO K2TF83J
[app] Active keyboard changed -> Some("MOBO K2TF83J")
[bt-retry] Adopted live keyboard "MOBO K2TF83J" (D1:XX:XX:XX:XX:72) over saved reconnect target
```

### 5.3 `momoji.log.prev` Excerpt (lines 57-102: already-off `Set(Powered=false)` / `Off` `NoReply` and Step 2B `event3` typing)

```text
[touch] native=(793,560) logical=(560,278) orient=90 ctx=OverlayMenu => Menu(BtTogglePower(false)) refresh=QualityGc16
[bt-mtk] Adapter1.Set(Powered=false) failed: Error org.freedesktop.DBus.Error.NoReply: Did not receive a reply. Possible causes include: the remote application did not send a reply, the message bus security policy blocked the reply, the reply timeout expired, or the network connection was broken.
[bt-mtk] BluedroidManager1.Off failed: Error org.freedesktop.DBus.Error.NoReply: Did not receive a reply. Possible causes include: the remote application did not send a reply, the message bus security policy blocked the reply, the reply timeout expired, or the network connection was broken.
[bt-mtk] power-off failure wmt_launcher state: Single(1171)
[bt-wmt-dmesg] [  285.021576] .(0)[1152:mtk_wmtd_worker][STP-PSM] [I]_stp_psm_do_wait: +Total waits for ACT takes 39754 usec
[bt-wmt-dmesg] [  285.021731] .(0)[1152:mtk_wmtd_worker][WMT-CORE][I]wmt_core_dump_func_state:[AF FUNC OFF]status(b:2 f:0 g:0 w:0 lpbk:2 coredump:0 wmt:2 ant:0 sd1:0 sd2:0 stp:0)
[bt-wmt-dmesg] [  285.021763] .(0)[1137:momoji][HIF-SDIO][I]mtk_wcn_wmt_func_ctrl:OPID(33) type(3) ok
[bt-wmt-dmesg] [  285.021770] .(0)[1137:momoji][MTK-WIFI] WIFI_write[I]: WMT turn off WIFI OK!
[bt-wmt-dmesg] [  293.023050] .(0)[1215:bt_jni_workqueu][HIF-SDIO][I]mtk_wcn_wmt_func_ctrl:wmt-exp: OPID(4) type(0) start
[bt-wmt-dmesg] [  293.064217] .(0)[1151:mtk_wmtd][WMT-CORE][I]wmt_core_dump_func_state:[AF FUNC OFF]status(b:0 f:0 g:0 w:0 lpbk:2 coredump:0 wmt:2 ant:0 sd1:0 sd2:0 stp:0)
[bt-wmt-dmesg] [  293.064316] .(0)[1215:bt_jni_workqueu][HIF-SDIO][I]mtk_wcn_wmt_func_ctrl:OPID(4) type(0) ok
[bt-wmt-dmesg] [  293.064329] .(0)[1215:bt_jni_workqueu][MTK-BT] BT_close: WMT turn off BT OK!
[bt-mtk] Stopping stale MTK processes: [1260, 1262]
[touch] native=(785,564) logical=(564,286) orient=90 ctx=OverlayMenu => Menu(BtTogglePower(true)) refresh=QualityGc16
[bt-mtk] BluedroidManager1.On -> Error org.freedesktop.DBus.Error.NoReply: Did not receive a reply. Possible causes include: the remote application did not send a reply, the message bus security policy blocked the reply, the reply timeout expired, or the network connection was broken.
[bt-agent] BroadcastAgentManager1.RegisterAgent (os) -> OK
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
[input] Sysfs event3 appeared: name="MOBO K2TF83J" uhid=1 dev_exists=1 target=../../devices/virtual/misc/uhid/0005:056E:1050.0001/input/input3/event3
[input] Exclusive EVIOCGRAB acquired on /dev/input/event3 (MOBO K2TF83J)
[app] Keyboard ReaderAttached: MOBO K2TF83J
[app] Active keyboard changed -> Some("MOBO K2TF83J")
[input] Attached keyboard /dev/input/event3 (MOBO K2TF83J, uhid=true, grabbed=true, gen=1, uniq=Some("72:XX:XX:XX:XX:D1") phys=None target=../../devices/virtual/misc/uhid/0005:056E:1050.0001/input/input3/event3)
[bt-retry] Adopted live keyboard "MOBO K2TF83J" (D1:XX:XX:XX:XX:72) over saved reconnect target
[touch] native=(967,1142) logical=(1142,104) orient=90 ctx=OverlayMenu => Menu(CloseMenu) refresh=ForceFull
[input] First key event on /dev/input/event3 (MOBO K2TF83J, gen=1): code=22 val=1 mapped=Some(U)
[app] Keyboard InputObserved: MOBO K2TF83J
[touch] native=(43,1371) logical=(1371,1028) orient=90 ctx=Editor => MenuTrigger refresh=QualityGc16
```

### 5.4 `momoji.log` Excerpt (lines 57-86: `AutoReconnect` 8 s `NoReply` + `Abort-Connect Disconnect` loop x3)

```text
[bt-mtk] pre-connect /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 -> Adapter=object path "/org/bluez/hci0" | Address=string "D1:XX:XX:XX:XX:72" | Alias=string "" | Appearance=uint16 0 | Blocked=boolean false | Class=uint32 9536 | Connected=boolean false | Icon=string "input-keyboard" | LegacyPairing=boolean false | Modalias=string "" | Name=string "MOBO K2TF83J" | Paired=boolean true | RSSI=int16 -127 | ServicesResolved=boolean true | Trusted=boolean false | UUIDs=[00001124-0000-1000-8000-00805f9b34fb,DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF]
[bt-mtk] /dev/uhid exists=true
[touch] native=(868,1058) logical=(1058,203) orient=90 ctx=OverlayMenu => Menu(SelectTab(Bluetooth)) refresh=QualityGc16
[touch] native=(792,554) logical=(554,279) orient=90 ctx=OverlayMenu => Menu(BtTogglePower(true)) refresh=QualityGc16
[bt-mtk] Connect(D1:XX:XX:XX:XX:72) failed: Error org.freedesktop.DBus.Error.NoReply: Did not receive a reply. Possible causes include: the remote application did not send a reply, the message bus security policy blocked the reply, the reply timeout expired, or the network connection was broken.
[touch] native=(786,564) logical=(564,285) orient=90 ctx=OverlayMenu => Menu(BtTogglePower(true)) refresh=QualityGc16
[touch] native=(783,537) logical=(537,288) orient=90 ctx=OverlayMenu => Menu(BtTogglePower(true)) refresh=QualityGc16
[bt-mtk] Abort-Connect Disconnect(/org/bluez/hci0/dev_D1_XX_XX_XX_XX_72) -> OK
[bt-mtk] post-pair managed: [D1:XX:XX:XX:XX:72(name="MOBO K2TF83J",paired=true,conn=false,hid=true)]
[bt-mtk] Connect(D1:XX:XX:XX:XX:72) not established: Error org.freedesktop.DBus.Error.NoReply: Did not receive a reply. Possible causes include: the remote application did not send a reply, the message bus security policy blocked the reply, the reply timeout expired, or the network connection was broken.
[bt-retry] AutoReconnect(D1:XX:XX:XX:XX:72) not ready (接続できません: タイムアウト); next attempt in 2s
[bt-retry] Executing host reconnect for D1:XX:XX:XX:XX:72 (step=1)
[bt-mtk] pre-connect /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 -> Adapter=object path "/org/bluez/hci0" | Address=string "D1:XX:XX:XX:XX:72" | Alias=string "" | Appearance=uint16 0 | Blocked=boolean false | Class=uint32 9536 | Connected=boolean false | Icon=string "input-keyboard" | LegacyPairing=boolean false | Modalias=string "" | Name=string "MOBO K2TF83J" | Paired=boolean true | RSSI=int16 -127 | ServicesResolved=boolean true | Trusted=boolean true | UUIDs=[00001124-0000-1000-8000-00805f9b34fb,DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF]
[bt-mtk] /dev/uhid exists=true
[bt-mtk] Connect(D1:XX:XX:XX:XX:72) failed: Error org.freedesktop.DBus.Error.NoReply: Did not receive a reply. Possible causes include: the remote application did not send a reply, the message bus security policy blocked the reply, the reply timeout expired, or the network connection was broken.
[touch] native=(967,1127) logical=(1127,104) orient=90 ctx=OverlayMenu => Menu(CloseMenu) refresh=ForceFull
[bt-mtk] Abort-Connect Disconnect(/org/bluez/hci0/dev_D1_XX_XX_XX_XX_72) -> OK
[bt-mtk] post-pair managed: [D1:XX:XX:XX:XX:72(name="MOBO K2TF83J",paired=true,conn=false,hid=true)]
[bt-mtk] Connect(D1:XX:XX:XX:XX:72) not established: Error org.freedesktop.DBus.Error.NoReply: Did not receive a reply. Possible causes include: the remote application did not send a reply, the message bus security policy blocked the reply, the reply timeout expired, or the network connection was broken.
[bt-retry] AutoReconnect(D1:XX:XX:XX:XX:72) not ready (接続できません: タイムアウト); next attempt in 6s
[touch] native=(42,1364) logical=(1364,1029) orient=90 ctx=Editor => MenuTrigger refresh=QualityGc16
[bt-retry] Executing host reconnect for D1:XX:XX:XX:XX:72 (step=2)
[bt-mtk] pre-connect /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 -> Adapter=object path "/org/bluez/hci0" | Address=string "D1:XX:XX:XX:XX:72" | Alias=string "" | Appearance=uint16 0 | Blocked=boolean false | Class=uint32 9536 | Connected=boolean false | Icon=string "input-keyboard" | LegacyPairing=boolean false | Modalias=string "" | Name=string "MOBO K2TF83J" | Paired=boolean true | RSSI=int16 -127 | ServicesResolved=boolean true | Trusted=boolean true | UUIDs=[00001124-0000-1000-8000-00805f9b34fb,DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF]
[bt-mtk] /dev/uhid exists=true
[touch] native=(967,1117) logical=(1117,104) orient=90 ctx=OverlayMenu => Menu(CloseMenu) refresh=ForceFull
[bt-mtk] Connect(D1:XX:XX:XX:XX:72) failed: Error org.freedesktop.DBus.Error.NoReply: Did not receive a reply. Possible causes include: the remote application did not send a reply, the message bus security policy blocked the reply, the reply timeout expired, or the network connection was broken.
[bt-mtk] Abort-Connect Disconnect(/org/bluez/hci0/dev_D1_XX_XX_XX_XX_72) -> OK
[bt-mtk] post-pair managed: [D1:XX:XX:XX:XX:72(name="MOBO K2TF83J",paired=true,conn=false,hid=true)]
[bt-mtk] Connect(D1:XX:XX:XX:XX:72) not established: Error org.freedesktop.DBus.Error.NoReply: Did not receive a reply. Possible causes include: the remote application did not send a reply, the message bus security policy blocked the reply, the reply timeout expired, or the network connection was broken.
[bt-retry] Exhausted host reconnect attempts; entering passive standby
```

## 6. `Adapter1.DiscoverableTimeout` Expiry Probe (`5` s, `0` s, `3600` s)

Part A (`5` s expires to `false` by +7 s; `0` s immediately flips `Discoverable` back to `false`):

```text
[root@kobo ~]# # ?? 5 ???? Discoverable?? 7 ?????????? false
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 \
>   org.freedesktop.DBus.Properties.Set \
>   string:org.bluez.Adapter1 string:DiscoverableTimeout variant:uint32:5
Get \
  string:org.bluez.Adapter1 string:Discoverablemethod return sender=:1.4 -> dest=:1.8 reply_serial=2
[root@kobo ~]#
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 \
>   org.freedesktop.DBus.Properties.Set \
>   string:org.bluez.Adapter1 string:Discoverable variant:boolean:true
method return sender=:1.4 -> dest=:1.9 reply_serial=2
[root@kobo ~]#
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 \
>   org.freedesktop.DBus.Properties.GetAll string:org.bluez.Adapter1 \
>   | grep -A1 -E 'string "(Discoverable|DiscoverableTimeout)"'
         string "Discoverable"
         variant             boolean true
--
         string "DiscoverableTimeout"
         variant             uint32 5
[root@kobo ~]#
[root@kobo ~]# sleep 7
[root@kobo ~]#
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 \
>   org.freedesktop.DBus.Properties.Get \
>   string:org.bluez.Adapter1 string:Discoverable
method return sender=:1.4 -> dest=:1.11 reply_serial=2
   variant       boolean false
[root@kobo ~]#
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 \
>   org.freedesktop.DBus.Properties.Set \
>   string:org.bluez.Adapter1 string:DiscoverableTimeout variant:uint32:0
method return sender=:1.4 -> dest=:1.12 reply_serial=2
ep -A1 -E 'string "(Discoverable|DiscoverableTimeout)"'[root@kobo ~]#
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 \
>   org.freedesktop.DBus.Properties.Set \
>   string:org.bluez.Adapter1 string:Discoverable variant:boolean:true
method return sender=:1.4 -> dest=:1.13 reply_serial=2
[root@kobo ~]#
[root@kobo ~]# # ?????????? 0?? Discoverable=true
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 \
>   org.freedesktop.DBus.Properties.GetAll string:org.bluez.Adapter1 \
>   | grep -A1 -E 'string "(Discoverable|DiscoverableTimeout)"'
         string "Discoverable"
         variant             boolean false
--
         string "DiscoverableTimeout"
         variant             uint32 0
[root@kobo ~]#
```

Part B (`3600` s accepted without clamping; `Discoverable` remained `true` at +3 s; full 3600 s expiry not waited out):

```text
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 \
>   org.freedesktop.DBus.Properties.Set \
>   string:org.bluez.Adapter1 string:DiscoverableTimeout variant:uint32:3600
method return sender=:1.4 -> dest=:1.16 reply_serial=2
coverable|DiscoverableTimeout)"'[root@kobo ~]#
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 \
>   org.freedesktop.DBus.Properties.Set \
>   string:org.bluez.Adapter1 string:Discoverable variant:boolean:true
method return sender=:1.4 -> dest=:1.17 reply_serial=2
[root@kobo ~]#
[root@kobo ~]# sleep 3
[root@kobo ~]#
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 \
>   org.freedesktop.DBus.Properties.GetAll string:org.bluez.Adapter1 \
>   | grep -A1 -E 'string "(Discoverable|DiscoverableTimeout)"'
         string "Discoverable"
         variant             boolean true
--
         string "DiscoverableTimeout"
         variant             uint32 3600
[root@kobo ~]#
```
