# 2026-12-21 Root Shell Wi-Fi AP Mode / NL80211 Read-Only Check

> Context: Six read-only root-shell batches (plus 6b) with Nickel running; no writes, no `insmod`, no reading of WPA config contents. Checks AP-mode feasibility (driver modes, cfg80211, userspace tools, stock `wpa_supplicant`).
> Device/FW: Kobo Clara BW N365, FW 4.46.23852 (Dec 21 18:56–19:21, uptime ~724–781 s).
> Scope: Batch 1 `phy0`/`wlan0`/`iw`, cfg80211, tool presence, kernel Wi-Fi config, Nickel `wpa_supplicant` args; Batch 2 `wpa_cli` modes/flags, kallsyms AP ops, module params, MTK proc, `.ko` path; Batch 3 `dmesg` slice & `.ko` strings; Batch 4 BusyBox applets, `wmtWifi` refs, `/proc/net/wlan/cfg`; Batch 5 `rcS` module selection & `libnickel` strings; Batch 6 `lsmod`, country, `wpa_cli` caps & strings; Batch 6b `get_capability` parameter re-test.
> Authority: [Hardware SSOT](../kobo-clara-bw.md); this file keeps raw evidence only.
> Cleaning: Verbatim outputs with terminal wraps kept. Paste-ahead fragments removed from Batch 1 (`[PHY: phy0]` `find`), Batch 2 (`head` `find`), Batch 4 (`brctl` `cat /proc/net/wlan/cfg`), and Batch 6 (duplicate Batch 5 + `lsmod` echo block). Batch 3 ARP MAC redacted as `f6:XX:XX:XX:XX:44` and LAN IP as `192.168.0.XX`; no SSID/PSK.
> Limits: Read-only only; AP/P2P mode was never started at runtime. `CONFIG_AP` absence is inferred from binary strings + hostap 2.9 source pattern. Concurrent STA+AP, per-channel regulatory flags, and `DbdcMode` enums were not determined.

## Summary

- **Driver declares AP/IBSS (untested at runtime):** `iw` is absent (Batch 1 empty output). `wpa_cli get_capability modes` reports `IBSS AP` (6b re-confirmed); `driver_flags` includes `AP`, `AP_TEARDOWN_SUPPORT`, `AP_CSA`, `RADAR`, `SAE`, `P2P_CAPABLE`, `P2P_CONCURRENT`. `wlan_drv_gen4m` kallsyms exports `mtk_cfg_start_ap`, `mtk_cfg_change_beacon`, `mtk_cfg_stop_ap`. `cfg` dump shows `D:ApHT=1`, `D:ApVHT=1`, `D:ApChannel=0x0`.
- **FullMAC `cfg80211` only:** `CONFIG_CFG80211=y`, `CONFIG_NL80211_TESTMODE=y`; **`CONFIG_MAC80211`, `CONFIG_HOSTAP`, `CONFIG_CFG80211_WEXT` are NOT set**. Uses out-of-tree `/drivers/mt8113t-ntx/mt66xx/wlan_drv_gen4m.ko` (platform `mt8113t-ntx`).
- **Channels (6b) & country:** 2.4 GHz 1–11; 5 GHz 36–48 & 149–165 (no DFS 52–64/100–144); country `TW`.
- **Userspace gaps (key finding):** No `hostapd`, no DHCP server (`udhcpd`/`dnsmasq` absent; BusyBox lacks `udhcpd`/`dnsd`), no `iptables` (DHCP clients `dhcpcd`/`udhcpc` and BusyBox `brctl`/`ip`/`ifconfig` exist). Stock `/bin/wpa_supplicant` (`v2.9-hostap_2_9-11-g77a773710+`) contains `"AP mode support not included in the build"`, strongly indicating `CONFIG_AP` is compiled out; `get_capability p2p`/`tdls` also return FAIL.
- **`get_capability` keys (6b):** Supported: `auth_alg`, `pairwise`, `group`, `group_mgmt`, `key_mgmt`, `proto`, `eap`, `modes`, `channels`, `freq`. Failed: `p2p`, `tdls`, `erp`, `fips`, `drivers`.
- **Module graph & cold start:** `rcS` picks `WIFI_MODULE=wlan_drv_gen4m` for `MT8113T`. `wmt_drv` feeds `wmt_chrdev_wifi`/`wmt_cdev_bt` -> `wlan_drv_gen4m`. `libnickel.so` references `wmt_loader`, `wmt_launcher -p /lib/firmware`, `/dev/wmtWifi`, and `/proc/driver/wmt_dbg`.
- **Nickel STA invocation:** `wpa_supplicant -D nl80211 -s -i wlan0 -c /etc/wpa_supplicant/wpa_supplicant.conf -C /var/run/wpa_supplicant -B` (config file contents not read).

## Raw transcript (Batch 1)

```text
[root@kobo ~]# echo "=== 1. ??????? (AP Mode Check) ==="
=== 1. 介面與支援模式 (AP Mode Check) ===
[root@kobo ~]# for p in /sys/class/ieee80211/*; do
>   [ -e "$p" ] && phy=$(basename "$p") && echo "[PHY: $phy]" && iw "$phy" info 2>/dev/null | grep -A 10 -i "Supported interface modes"
> done
[PHY: phy0]
[root@kobo ~]# iw list 2>/dev/null | grep -A 10 -i "Supported interface modes"
[root@kobo ~]# for i in $(ls /sys/class/net/ 2>/dev/null | grep -E 'wlan|eth|mlan|uap'); do
>   echo "[IFACE: $i]"
>   iwlist "$i" mode 2>/dev/null || iw dev "$i" info 2>/dev/null
> done
[IFACE: wlan0]
[root@kobo ~]#
[root@kobo ~]# echo "=== 2. NL80211 / cfg80211 ?? ==="
=== 2. NL80211 / cfg80211 檢查 ===
[root@kobo ~]# ls -ld /sys/class/ieee80211 /sys/module/cfg80211 /sys/module/mac80211 2>/dev/null
drwxr-xr-x    2 root     root             0 Dec 21 18:56 /sys/class/ieee80211
drwxr-xr-x    3 root     root             0 Dec 21 19:03 /sys/module/cfg80211
[root@kobo ~]# grep -E "nl80211|cfg80211" /proc/net/netlink /proc/kallsyms /proc/modules 2>/dev/null | head -n 15
/proc/kallsyms:c08bf0c8 t cfg80211_rfkill_poll
/proc/kallsyms:c08bf0d8 t cfg80211_rfkill_sync_work
/proc/kallsyms:c08bf0dc t cfg80211_dev_check_name
/proc/kallsyms:c08bf230 t cfg80211_event_work
/proc/kallsyms:c08bf24c t cfg80211_sched_scan_stop_wk
/proc/kallsyms:c08bfb00 T cfg80211_stop_iface
/proc/kallsyms:c08c0458 T cfg80211_rdev_by_wiphy_idx
/proc/kallsyms:c08c053c T cfg80211_dev_rename
/proc/kallsyms:c08c0604 T cfg80211_switch_netns
/proc/kallsyms:c08c074c T cfg80211_stop_p2p_device
/proc/kallsyms:c08c0834 T cfg80211_stop_nan
/proc/kallsyms:c08c08c4 T cfg80211_shutdown_all_interfaces
/proc/kallsyms:c08c0984 t cfg80211_rfkill_set_block
/proc/kallsyms:c08c09b4 T cfg80211_unregister_wdev
/proc/kallsyms:c08c0ac0 T cfg80211_destroy_ifaces
[root@kobo ~]#
[root@kobo ~]# echo "=== 3. hostapd / dhcpcd ??????? ==="
=== 3. hostapd / dhcpcd 與網路工具檢查 ===
[root@kobo ~]# for bin in hostapd dhcpcd dnsmasq udhcpd udhcpc wpa_supplicant iw iwconfig iwlist ip; do
>   which "$bin" 2>/dev/null || find /sbin /usr/sbin /bin /usr/bin /usr/local -name "$bin" 2>/dev/null
> done
/sbin/dhcpcd
/sbin/udhcpc
/bin/wpa_supplicant
/sbin/iwconfig
/sbin/iwlist
/bin/ip
[root@kobo ~]#
[root@kobo ~]# echo "=== 4. Kernel Config (/proc/config.gz) Wi-Fi ?? ==="
=== 4. Kernel Config (/proc/config.gz) Wi-Fi 段落 ===
[root@kobo ~]# if [ -r /proc/config.gz ]; then
>   zcat /proc/config.gz | grep -iE "CFG80211|NL80211|MAC80211|WIRELESS|WLAN|HOSTAP|BCMDHD|BRCMFMAC|RTL8|MT76|NXP|MXM"
> else
>   echo "/proc/config.gz ??????? CONFIG_IKCONFIG_PROC"
>   ls -l /boot/config* 2>/dev/null
> fi
# CONFIG_MACH_MT7623 is not set
CONFIG_WIRELESS=y
CONFIG_WIRELESS_EXT=y
CONFIG_CFG80211=y
CONFIG_NL80211_TESTMODE=y
CONFIG_CFG80211_DEVELOPER_WARNINGS=y
# CONFIG_CFG80211_CERTIFICATION_ONUS is not set
# CONFIG_CFG80211_DEFAULT_PS is not set
# CONFIG_CFG80211_DEBUGFS is not set
CONFIG_CFG80211_INTERNAL_REGDB=y
CONFIG_CFG80211_CRDA_SUPPORT=y
# CONFIG_CFG80211_WEXT is not set
# CONFIG_MAC80211 is not set
CONFIG_MAC80211_STA_HASH_MAX_SIZE=0
# CONFIG_MTK_COMBO_CHIP_MT7663 is not set
# CONFIG_MTK_COMBO_CHIP_MT7668 is not set
# CONFIG_USB_RTL8150 is not set
# CONFIG_USB_RTL8152 is not set
CONFIG_WLAN=y
CONFIG_WLAN_VENDOR_ADMTEK=y
CONFIG_WLAN_VENDOR_ATH=y
CONFIG_WLAN_VENDOR_ATMEL=y
CONFIG_WLAN_VENDOR_BROADCOM=y
# CONFIG_BRCMFMAC is not set
CONFIG_WLAN_VENDOR_CISCO=y
CONFIG_WLAN_VENDOR_INTEL=y
CONFIG_WLAN_VENDOR_INTERSIL=y
# CONFIG_HOSTAP is not set
CONFIG_WLAN_VENDOR_MARVELL=y
CONFIG_WLAN_VENDOR_MEDIATEK=y
CONFIG_WLAN_VENDOR_RALINK=y
CONFIG_WLAN_VENDOR_REALTEK=y
CONFIG_WLAN_VENDOR_RSI=y
CONFIG_WLAN_VENDOR_ST=y
CONFIG_WLAN_VENDOR_TI=y
CONFIG_WLAN_VENDOR_ZYDAS=y
# CONFIG_USB_NET_RNDIS_WLAN is not set
# CONFIG_SERIAL_SCCNXP is not set
# CONFIG_PINCTRL_MT7623 is not set
# CONFIG_USB_SERIAL_SIERRAWIRELESS is not set
# CONFIG_COMMON_CLK_NXP is not set
[root@kobo ~]#
[root@kobo ~]# echo "=== 5. Nickel WPA ????????????????????? ==="
=== 5. Nickel WPA 設定檔路徑（僅列路徑與執行參數，不含內容） ===
[root@kobo ~]# ps | grep -i wpa_supplicant | grep -v grep
 1043 root      0:00 wpa_supplicant -D nl80211 -s -i wlan0 -c /etc/wpa_supplicant/wpa_supplicant.conf -C /var/run/wpa_supplicant -B
[root@kobo ~]# find /etc /var /run /tmp /mnt/onboard/.kobo -maxdepth 4 \( -name "*wpa*.conf" -o -name "*wifi*" \) 2>/dev/null
/etc/wpa_supplicant/wpa_supplicant.conf
/etc/init.d/upgrade-wifi.sh
[root@kobo ~]#
```

## Batch 2: `wpa_cli` capabilities / driver flags / kallsyms AP ops / MTK proc

```text
[root@kobo ~]# wpa_cli interface
Selected interface 'wlan0'
Available interfaces:
wlan0
[root@kobo ~]# wpa_cli get_capability modes
Selected interface 'wlan0'
IBSS AP[root@kobo ~]# wpa_cli driver_flags
Selected interface 'wlan0'
000000009A9CFAC0:
AP
SET_KEYS_AFTER_ASSOC_DONE
P2P_CONCURRENT
P2P_CAPABLE
AP_TEARDOWN_SUPPORT
P2P_MGMT_AND_NON_P2P
SANE_ERROR_CODES
OFFCHANNEL_TX
BSS_SELECTION
TDLS_SUPPORT
TDLS_EXTERNAL_SETUP
INACTIVITY_TIMER
SAE
IBSS
RADAR
AP_CSA
[root@kobo ~]# grep -iE "start_ap|stop_ap|change_beacon|mtk_cfg80211.*ap| kal_.*ap" /proc/kallsyms | head -n 40
c08d494c t nl80211_stop_ap
c08de1cc t nl80211_start_ap
c08e7054 T __cfg80211_stop_ap
c08e7114 T cfg80211_stop_ap
bf19ad28 t kal_napi_poll        [wlan_drv_gen4m]
bf1fe3c4 t mtk_p2p_cfg80211_stop_ap     [wlan_drv_gen4m]
bf1fe180 t mtk_p2p_cfg80211_change_beacon       [wlan_drv_gen4m]
bf1f5af8 t mtk_cfg80211_vendor_get_rtt_capabilities     [wlan_drv_gen4m]
bf1fd4ac t mtk_p2p_cfg80211_start_ap    [wlan_drv_gen4m]
bf1efc68 t mtk_cfg_start_ap     [wlan_drv_gen4m]
bf1f55b0 t mtk_cfg80211_vendor_get_roaming_capabilities [wlan_drv_gen4m]
bf1efd3c t mtk_cfg_change_beacon        [wlan_drv_gen4m]
bf1efe10 t mtk_cfg_stop_ap      [wlan_drv_gen4m]
[root@kobo ~]#
[root@kobo ~]# echo "--- Module Parameters ---"
--- Module Parameters ---
[root@kobo ~]# ls -la /sys/module/wlan_drv_gen4m/parameters/ 2>&1
ls: /sys/module/wlan_drv_gen4m/parameters/: No such file or directory
[root@kobo ~]# head -n 5 /sys/module/wlan_drv_gen4m/parameters/* 2>&1
head: /sys/module/wlan_drv_gen4m/parameters/*: No such file or directory
[root@kobo ~]#
[root@kobo ~]# echo "--- MTK Proc & Net Interfaces ---"
--- MTK Proc & Net Interfaces ---
[root@kobo ~]# ls -la /proc/net/wlan* /dev/wmt* /dev/stp* 2>&1
crw-rw----    1 root     root      192,   0 Dec 21 18:57 /dev/stpbt
crw-rw----    1 root     root      190,   0 Dec 21 18:57 /dev/stpwmt
crw-rw----    1 root     root      155,   0 Dec 21 18:57 /dev/wmtWifi
crw-rw----    1 root     root      154,   0 Dec 21 18:57 /dev/wmtdetect

/proc/net/wlan:
total 0
dr-xr-xr-x    2 2000     1010             0 Dec 21 19:07 .
dr-xr-xr-x   13 root     root             0 Dec 21 19:07 ..
-rw-rw-r--    1 2000     1010             0 Dec 21 19:07 autoPerfCfg
-rw-rw-r--    1 2000     1010             0 Dec 21 19:07 cfg
-rw-rw-r--    1 2000     1010             0 Dec 21 19:07 country
-rw-rw-r--    1 2000     1010             0 Dec 21 19:07 dbgLevel
-rw-rw-r--    1 2000     1010             0 Dec 21 19:07 driver
-rw-rw-r--    1 2000     1010             0 Dec 21 19:07 efuse_dump
-rw-rw-r--    1 2000     1010             0 Dec 21 19:07 mcr
-rw-rw-r--    1 2000     1010             0 Dec 21 19:07 pktDelay
-rw-rw-r--    1 2000     1010             0 Dec 21 19:07 setCAM

/proc/net/wlan0:
total 0
dr-xr-xr-x    2 root     root             0 Dec 21 19:07 .
dr-xr-xr-x   13 root     root             0 Dec 21 19:07 ..
-r--r--r--    1 root     root             0 Dec 21 19:07 met_ctrl
-r--r--r--    1 root     root             0 Dec 21 19:07 met_port
[root@kobo ~]# cat /proc/net/dev
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
  tunl0:       0       0    0    0    0     0          0         0        0       0    0    0    0     0       0          0
  sit0:       0       0    0    0    0     0          0         0        0       0    0    0    0     0       0          0
  ifb0:       0       0    0    0    0     0          0         0        0       0    0    0    0     0       0          0
  ifb1:       0       0    0    0    0     0          0         0        0       0    0    0    0     0       0          0
    lo:       0       0    0    0    0     0          0         0        0       0    0    0    0     0       0          0
 wlan0: 5424137    4348    0    0    0     0          0         0    98301    1107    0    0    0     0       0          0
[root@kobo ~]#
[root@kobo ~]# echo "--- Driver Load Scripts & Firmware Config ---"
--- Driver Load Scripts & Firmware Config ---
[root@kobo ~]# find /drivers /lib/firmware /etc -maxdepth 4 \( -name "*gen4m*" -o -name "*wifi*.sh" -o -name "wifi.cfg"
-o -name "*mt66*" -o -name "*connac*" \) 2>/dev/null
/drivers/mt8113t-ntx/mt66xx
/drivers/mt8113t-ntx/mt66xx/wlan_drv_gen4m.ko
/etc/init.d/upgrade-wifi.sh
```

## Batch 3: `dmesg` / driver `.ko` strings

```text
[root@kobo ~]# dmesg | grep -iE "wlan|gen4m|cfg80211|mtk|ap0|p2p" | tail -n 50
[  724.773826] -(0)[1026:main_thread][wlan][1026]wlanDumpBssStatistics:(SW4 INFO) LLS BSS[0] BE: T[001130] R[000000] T_D[000000] T_F[000000]
[  724.773848] -(0)[1026:main_thread][wlan][1026]wlanDumpBssStatistics:(SW4 INFO) LLS BSS[0] BK: T[000000] R[000000] T_D[000000] T_F[000000]
[  724.773859] -(0)[1026:main_thread][wlan][1026]wlanDumpBssStatistics:(SW4 INFO) LLS BSS[0] VI: T[000000] R[000000] T_D[000000] T_F[000000]
[  724.773869] -(0)[1026:main_thread][wlan][1026]wlanDumpBssStatistics:(SW4 INFO) LLS BSS[0] VO: T[000001] R[000000] T_D[000000] T_F[000000]
[  726.526457] -(0)[0:swapper/0]mtk_axi_interrupt: 5 callbacks suppressed
[  726.526475] -(0)[0:swapper/0][wlan] In HIF ISR.
[  729.784240] -(0)[0:swapper/0]mtk_axi_interrupt: 2 callbacks suppressed
[  729.784254] -(0)[0:swapper/0][wlan] In HIF ISR.
[  729.784666] .(0)[1028:rx_thread][wlan][1028]kalArpFrameClassifier:(TX INFO) ARP RSP PKT[0xdbafac00] TAR MAC/IP[f6:XX:XX:XX:XX:44]/[192.168.0.XX], SeqNo: 37
[  729.784769] -(0)[1026:main_thread][wlan][1026]nicTxSetPktLowestFixedRate:(NIC INFO) Coex RatePreamble=0, R_SW_IDX:2, R_CODE:0x2
[  729.784824] .(0)[1026:main_thread][wlan][1026]nicTxFillDesc:(NIC INFO) Compose TXD by Msdu info
[  729.786690] .(0)[1026:main_thread][wlan][1026]wlanPktTxDone:(TX INFO) TX DONE, Type[ARP] Tag[0xdbafac00] WIDX:PID[1:38] Status[0], SeqNo: 37
[  733.796798] -(0)[0:swapper/0]mtk_axi_interrupt: 4 callbacks suppressed
[  733.796811] -(0)[0:swapper/0][wlan] In HIF ISR.
[  737.177462] -(0)[0:swapper/0]mtk_axi_interrupt: 10 callbacks suppressed
[  737.177476] -(0)[0:swapper/0][wlan] In HIF ISR.
[  739.250942] -(0)[0:swapper/0]mtk_axi_interrupt: 1 callbacks suppressed
[  739.250956] -(0)[0:swapper/0][wlan] In HIF ISR.
[  742.909759] -(0)[357:nickel]mtk_axi_interrupt: 5 callbacks suppressed
[  742.909775] -(0)[357:nickel][wlan] In HIF ISR.
[  744.960368] -(0)[0:swapper/0]mtk_axi_interrupt: 1 callbacks suppressed
[  744.960382] -(0)[0:swapper/0][wlan] In HIF ISR.
[  750.590648] -(0)[0:swapper/0][wlan] In HIF ISR.
[  752.638729] -(0)[0:swapper/0]mtk_axi_interrupt: 3 callbacks suppressed
[  752.638745] -(0)[0:swapper/0][wlan] In HIF ISR.
[  754.810614] -(0)[1026:main_thread][wlan][1026]wlanDumpBssStatistics:(SW4 INFO) LLS BSS[0] BE: T[001135] R[000000] T_D[000000] T_F[000000]
[  754.810636] -(0)[1026:main_thread][wlan][1026]wlanDumpBssStatistics:(SW4 INFO) LLS BSS[0] BK: T[000000] R[000000] T_D[000000] T_F[000000]
[  754.810646] -(0)[1026:main_thread][wlan][1026]wlanDumpBssStatistics:(SW4 INFO) LLS BSS[0] VI: T[000000] R[000000] T_D[000000] T_F[000000]
[  754.810656] -(0)[1026:main_thread][wlan][1026]wlanDumpBssStatistics:(SW4 INFO) LLS BSS[0] VO: T[000001] R[000000] T_D[000000] T_F[000000]
[  754.810853] -(0)[1027:hif_thread][wlan] In HIF ISR.
[  757.043791] -(0)[0:swapper/0]mtk_axi_interrupt: 6 callbacks suppressed
[  757.043812] -(0)[0:swapper/0][wlan] In HIF ISR.
[  759.397229] -(0)[0:swapper/0]mtk_axi_interrupt: 5 callbacks suppressed
[  759.397305] -(0)[0:swapper/0][wlan] In HIF ISR.
[  761.445327] -(0)[0:swapper/0]mtk_axi_interrupt: 1 callbacks suppressed
[  761.445341] -(0)[0:swapper/0][wlan] In HIF ISR.
[  767.488470] -(0)[0:swapper/0]mtk_axi_interrupt: 1 callbacks suppressed
[  767.488520] -(0)[0:swapper/0][wlan] In HIF ISR.
[  769.536806] -(0)[0:swapper/0]mtk_axi_interrupt: 1 callbacks suppressed
[  769.536820] -(0)[0:swapper/0][wlan] In HIF ISR.
[  772.199291] -(0)[0:swapper/0]mtk_axi_interrupt: 8 callbacks suppressed
[  772.199305] -(0)[0:swapper/0][wlan] In HIF ISR.
[  774.555088] -(0)[0:swapper/0]mtk_axi_interrupt: 1 callbacks suppressed
[  774.555102] -(0)[0:swapper/0][wlan] In HIF ISR.
[  774.841429] .(0)[1028:rx_thread][wlan][1028]kalArpFrameClassifier:(TX INFO) ARP RSP PKT[0xdbaf99c0] TAR MAC/IP[f6:XX:XX:XX:XX:44]/[192.168.0.XX], SeqNo: 38
[  774.841540] -(0)[1026:main_thread][wlan][1026]nicTxSetPktLowestFixedRate:(NIC INFO) Coex RatePreamble=0, R_SW_IDX:2, R_CODE:0x2
[  774.841596] .(0)[1026:main_thread][wlan][1026]nicTxFillDesc:(NIC INFO) Compose TXD by Msdu info
[  774.843527] .(0)[1026:main_thread][wlan][1026]wlanPktTxDone:(TX INFO) TX DONE, Type[ARP] Tag[0xdbaf99c0] WIDX:PID[1:39] Status[0], SeqNo: 38
[  779.264961] -(0)[0:swapper/0]mtk_axi_interrupt: 5 callbacks suppressed
[  779.264974] -(0)[0:swapper/0][wlan] In HIF ISR.
[  781.320082] -(0)[0:swapper/0]mtk_axi_interrupt: 12 callbacks suppressed
[  781.320100] -(0)[0:swapper/0][wlan] In HIF ISR.
[root@kobo ~]# KO_PATH=$(find /drivers /lib/modules -name "*gen4m*.ko" 2>/dev/null | head -n 1)
[root@kobo ~]# echo "Found KO: $KO_PATH"
Found KO: /drivers/mt8113t-ntx/mt66xx/wlan_drv_gen4m.ko
[root@kobo ~]# strings "$KO_PATH" | grep -iE "start_ap|ap_mode|p2p_ap|ap0|cfg80211" | head -n 40
CFG80211_Suspend
CFG80211_Resume
wlanOffNotifyCfg80211Disconnect
mtk_cfg80211_change_iface
mtk_cfg80211_add_key
mtk_cfg80211_get_key
mtk_cfg80211_del_key
mtk_cfg80211_set_default_key
mtk_cfg80211_get_station
mtk_cfg80211_get_link_statistics
mtk_cfg80211_scan
mtk_cfg80211_abort_scan
mtk_cfg80211_external_auth
mtk_cfg80211_disconnect
mtk_cfg80211_join_ibss
mtk_cfg80211_leave_ibss
mtk_cfg80211_set_power_mgmt
mtk_cfg80211_set_pmksa
mtk_cfg80211_del_pmksa
mtk_cfg80211_flush_pmksa
mtk_cfg80211_set_rekey_data
mtk_cfg80211_mgmt_frame_register
mtk_cfg80211_remain_on_channel
mtk_cfg80211_cancel_remain_on_channel
_mtk_cfg80211_mgmt_tx
mtk_cfg80211_mgmt_tx_cancel_wait
mtk_cfg80211_testmode_set_key_ext
mtk_cfg80211_testmode_get_sta_statistics
mtk_cfg80211_testmode_get_link_detection
mtk_cfg80211_sched_scan_start
mtk_cfg80211_sched_scan_stop
mtk_cfg80211_assoc
mtk_cfg80211_testmode_get_scan_done
mtk_cfg80211_change_station
mtk_cfg80211_add_station
mtk_cfg80211_del_station
mtk_cfg80211_tdls_mgmt
mtk_cfg80211_tdls_oper
mtk_cfg80211_process_str_cmd
mtk_cfg80211_suspend
[root@kobo ~]#
```

## Batch 4: BusyBox applets / `wmtWifi` refs / MTK cfg dump

```text
=== 1. 檢查 BusyBox 是否內建 udhcpd (DHCP Server) 與網路工具 ===
[root@kobo ~]# busybox --list | grep -E "udhcpd|dnsd|ip|ifconfig|brctl|iptables"
brctl
bunzip2
bzip2
dnsdomainname
gunzip
gzip
ifconfig
ip
ipaddr
ipcalc
ipcrm
ipcs
iplink
ipneigh
iproute
iprule
iptunnel
pipe_progress
script
scriptreplay
unzip
[root@kobo ~]# which iptables udhcpd dnsmasq 2>/dev/null
[root@kobo ~]#
[root@kobo ~]# echo "=== 2. ?? Kobo ?? Wi-Fi ???????? /dev/wmtWifi ==="
=== 2. 檢查 Kobo 官方 Wi-Fi 啟停腳本怎麼操作 /dev/wmtWifi ===
[root@kobo ~]# grep -rnI "wmtWifi\|wlan_drv_gen4m" /etc /usr/local/Kobo /sbin /bin 2>/dev/null

/etc/init.d/rcS:316:            WIFI_MODULE=wlan_drv_gen4m

/usr/local/Kobo/libnickel.so.1.0.0:1935375:/dev/wmtWifi
/usr/local/Kobo/libnickel.so.1.0:1935375:/dev/wmtWifi
/usr/local/Kobo/libnickel.so:1935375:/dev/wmtWifi
/usr/local/Kobo/libnickel.so.1:1935375:/dev/wmtWifi
[root@kobo ~]#
[root@kobo ~]# echo "=== 3. ?? MTK ????????????????? ==="
=== 3. 讀取 MTK 驅動目前載入的設定與版本（非密碼） ===
[root@kobo ~]# cat /proc/net/wlan/driver 2>/dev/null
[root@kobo ~]# cat /proc/net/wlan/cfg 2>/dev/null

DUMP CONFIGURATION :
<KEY|VALUE> OR <D:KEY|VALUE>
'D': driver part current setting
===================================
AdapScan|0x0
IOTAP27|80:000c43:::::2::1:1
IOTAP28|80:00037f:::::3:2:1:1
IOTAP29|80:00037f:::::4:2:1:1
IOTAP30|80:001018:02fff02c0000:ff00ffffffff:::2::1:1
IOTAP31|80:001018:02ff040c0000:ff00ffffffff:::2::1:1
WmmParamCfgEn|1
WmmParamTxOp|0
WmmParamCwMax|10
WmmParamCwMin|4
WmmParamAifsN|3
EdccaTh5gBw20|0xFFB3
EdccaTh5gBw40|0xFFB3
EdccaTh5gBw80|0xFFB3
StaVHT|0x1
ApVHT|0x1
P2pGoVHT|0x1
P2pGcVHT|0x1
Nss|0x1
DbdcMode|0x0
LdpcTx|0x1
LdpcRx|0x1
StbcTx|0x0
StbcRx|0x1
D:EnDefaultIotApRule|0x1
D:Qos|0x1
D:StaHT|0x1
D:StaVHT|0x1
D:ApHT|0x1
D:ApVHT|0x1
D:P2pGoHT|0x1
D:P2pGoVHT|0x1
D:P2pGcHT|0x1
D:P2pGcVHT|0x1
D:AmpduRx|0x1
D:AmpduTx|0x1
D:AmsduInAmpduRx|0x1
D:AmsduInAmpduTx|0x1
D:HtAmsduInAmpduRx|0x1
D:HtAmsduInAmpduTx|0x1
D:VhtAmsduInAmpduRx|0x1
D:VhtAmsduInAmpduTx|0x1
D:Tspec|0x0
D:Uapsd|0x1
D:StaUapsd|0x0
D:ApUapsd|0x0
D:P2pUapsd|0x1
D:RegP2pIfAtProbe|0x0
D:P2pShareMacAddr|0x0
D:SgiTx|0x1
D:SgiRx|0x1
D:LdpcTx|0x1
D:LdpcRx|0x1
D:StbcTx|0x1
D:StbcRx|0x1
D:StbcRxNss|0x1
D:GfTx|0x1
D:GfRx|0x1
D:SigTaRts|0x0
D:DynBwRts|0x0
D:TxopPsTx|0x0
D:StaHTBfee|0x0
D:StaVHTBfee|0x1
D:StaHTBfer|0x0
D:StaVHTBfer|0x0
D:DataTxDone|0x0
D:DataTxRateMode|0x0
D:DataTxRateCode|0x0
D:ApWpsMode|0x0
D:ThreadSched|0x0
D:ThreadPriority|0x0
D:ThreadNice|0xfffffff6
D:ApForwardBufferCnt|0x200
D:ApChannel|0x0
D:ApSco|0x0
D:P2pGoSco|0x0
D:StaBw|0x3
D:Sta2gBw|0x0
D:Sta5gBw|0x2
D:P2p2gBw|0x0
D:P2p5gBw|0x2
D:ApBw|0x3
D:Ap2gBw|0x0
D:Ap5gBw|0x2
D:ApChnlDefFromCfg|0x1
D:Nss|0x2
D:Ap5gNss|0x1
D:Ap2gNss|0x1
D:Go5gNss|0x2
D:Go2gNss|0x2
D:RxMaxMpduLen|0x0
D:TxMaxAmsduInAmpduLen|0x2000
D:TcRestrict|0xff
D:MaxTxDeQLimit|0x0
D:AlwaysResetUsedRes|0x0
D:MtkOui|0x1
D:MtkOuiCap|0x0
D:Probe256QAM|0x1
D:En256QAM|0x1
D:TxCmdRsv|0x4
D:VhtIeIn2G|0x1
D:TxMgmtQueTO|0x3e8
D:IstLoop|0x20
D:Rx2OsLoop|0x4
D:HifTxLoop|0x1
D:OsTxLoop|0x1
D:Rx2ReorderLoop|0x1
D:IstTxTh|0x1
D:NetifStopTh|0x100
D:NetifStartTh|0x80
D:TxBaSize|0x40
D:RxHtBaSize|0x40
D:RxVhtBaSize|0x40
D:ExtraTxDone|0x1
D:TxDbg|0x0
D:Tc0Page|0x1000
D:Tc1Page|0x1000
D:Tc2Page|0x1000
D:Tc3Page|0x1000
D:Tc4Page|0xff
D:NicTxMsduQueue|0x0
D:TxHifResCtl|0x114211
D:StatsLogTO|0x7530
D:StatsLogDur|0x5dc
D:DhcpTxDone|0x1
D:ArpTxDone|0x1
D:MacOverride|0x0
D:CtiaMode|0x0
D:TpTestMode|0x0
D:DbdcMode|0x2
D:EfuseBufferModeCal|0x0
D:CalTimingCtrl|0x0
D:Wow|0x0
D:Offload|0x0
D:AdvPws|0x1
D:WowOnMdtim|0x1
D:WowOffMdtim|0x3
D:WowEnable|0x1
D:WowScenarioId|0x0
D:WowPinCnt|0x1
D:WowHif|0x3
D:WowGpioPin|0xff
D:WowTriigerLevel|0x3
D:GpioInterval|0x0
D:Sigma|0x0
D:AssertPath|0x0
D:AssertLevel|0x0
D:ScanCtrl|0x2
D:ScnChListenTime|0x0
D:WakeLockRxTO|0x12c
D:WakeLockThreadTO|0x32
D:SmartRTS|0x0
D:PowerSave|0x3
D:UapsdAcBmp|0x0
D:MaxSpLen|0x0
D:DisOnlineScan|0x0
D:DisBcnLostDetection|0x0
D:DisRoaming|0x0
D:AisRoamingNumber|0x1
D:EnArpFilter|0x1
D:DeQuePercentEnable|0x1
D:DeQuePercentVHT80NSS1|0x17
D:DeQuePercentVHT40NSS1|0xa
[root@kobo ~]#
[root@kobo ~]# ps | grep wpa
 1461 root      0:00 wpa_supplicant -D nl80211 -s -i wlan0 -c /etc/wpa_supplicant/wpa_supplicant.conf -C /var/run/wpa_supplicant -B
 1492 root      0:00 grep wpa
[root@kobo ~]#
```

## Batch 5: `rcS` context / `libnickel` `wmtWifi` strings

```text
[root@kobo ~]# echo "=== 1. ?? rcS ??? mt66xx / gen4m ???? ==="
=== 1. 查看 rcS 開機對 mt66xx / gen4m 做了什麼 ===
[root@kobo ~]# grep -n -C 15 "wlan_drv_gen4m" /etc/init.d/rcS
301-            WIFI_MODULE=8192es
302-    elif [ x$WIFI == "xRTL8821CS" ]; then
303-            INTERFACE=wlan0
304-            WIFI_MODULE=8821cs
305-    elif [ x$WIFI == "xRTL8723DS" ]; then
306-            INTERFACE=wlan0
307-            WIFI_MODULE=8723ds
308-    elif [ x$WIFI == "xCYW43455" ]; then
309-            INTERFACE=wlan0
310-            WIFI_MODULE=bcmdhd
311-    elif [ x$WIFI == "x88W8987" ]; then
312-            INTERFACE=mlan0
313-            WIFI_MODULE=moal
314-    elif [ x$WIFI == "xMT8113T" ]; then
315-            INTERFACE=wlan0
316:            WIFI_MODULE=wlan_drv_gen4m
317-    fi
318-fi
319-
320-export INTERFACE
321-export WIFI_MODULE
322-export BATTERY
323-
324-export NICKEL_HOME=/mnt/onboard/.kobo
325-export LD_LIBRARY_PATH=/usr/local/Kobo
326-export LANG=en_US.UTF-8
327-export QT_GSTREAMER_PLAYBIN_AUDIOSINK=alsasink
328-if [ $PLATFORM == mt8113t-ntx ]; then
329-    export QT_GSTREAMER_PLAYBIN_AUDIOSINK=mtkbtmwrpcaudiosink
330-fi
331-export QT_GSTREAMER_PLAYBIN_AUDIOSINK_DEVICE_PARAMETER=bluealsa:DEV=00:00:00:00:00:00
[root@kobo ~]#
[root@kobo ~]# echo "=== 2. ?? libnickel ? wmtWifi ??????? ==="
=== 2. 查看 libnickel 對 wmtWifi 附近的控制字串 ===
[root@kobo ~]# strings /usr/local/Kobo/libnickel.so.1.0.0 | grep -C 8 "wmtWifi"
/proc/eink/waveform/waveform_version
/usr/bin/wmt_loader > /dev/ttyS0 &
/usr/bin/wmt_launcher -p /lib/firmware > /dev/ttyS0 &
/usr/bin/wmt_loader > /dev/null &
/usr/bin/wmt_launcher -p /lib/firmware > /dev/null &
/proc/hwtcon/cmd
fiti_power 1
/bin/ntx_hwconfig -S 1 -p /dev/mmcblk0p6 BootPartNo %0
/dev/wmtWifi
/proc/driver/wmt_dbg
0xDB9DB9
7 9 0
%1/mt66xx/wmt_drv.ko
wmt_drv
%1/mt66xx/wmt_chrdev_wifi.ko
wmt_chrdev_wifi
%1/mt66xx/wmt_cdev_bt.ko
[root@kobo ~]#
```

## Batch 6: loaded modules / country / `wpa_cli` capabilities

```text
[root@kobo ~]# echo "=== 1. ??????? WMT ?? ==="
=== 1. 模組載入狀態與 WMT 程序 ===
[root@kobo ~]# lsmod 2>/dev/null || cat /proc/modules
wlan_drv_gen4m 1908365 0 - Live 0xbf14a000 (O)
wmt_cdev_bt 16871 0 - Live 0xbf141000 (O)
wmt_chrdev_wifi 12825 1 wlan_drv_gen4m, Live 0xbf138000 (O)
wmt_drv 1059215 4 wlan_drv_gen4m,wmt_cdev_bt,wmt_chrdev_wifi, Live 0xbf000000 (O)
[root@kobo ~]# ps | grep -E "wmt|wpa" | grep -v grep
 1013 root      0:00 /usr/bin/wmt_launcher -p /lib/firmware
 1020 root      0:00 [mtk_wmtd]
 1021 root      0:00 [mtk_wmtd_worker]
 1675 root      0:00 wpa_supplicant -D nl80211 -s -i wlan0 -c /etc/wpa_supplicant/wpa_supplicant.conf -C /var/run/wpa_supplicant -B
[root@kobo ~]# ls -la /drivers/mt8113t-ntx/mt66xx/
total 3684
drwxrwxr-x    2 3018     3018          4096 Dec  8 23:17 .
drwxrwxr-x    3 3018     3018          4096 Oct 27 20:49 ..
-rw-rw-r--    1 3018     3018       2740356 Oct 27 20:47 wlan_drv_gen4m.ko
-rw-rw-r--    1 3018     3018         25984 Oct 27 20:47 wmt_cdev_bt.ko
-rw-rw-r--    1 3018     3018         28340 Oct 27 20:47 wmt_chrdev_wifi.ko
-rw-rw-r--    1 3018     3018        961828 Oct 27 20:47 wmt_drv.ko
[root@kobo ~]#
[root@kobo ~]# echo "=== 2. regulatory country ? driver ?? ==="
=== 2. regulatory country 與 driver 節點 ===
[root@kobo ~]# cat /proc/net/wlan/country
Current Country Code: TW
[root@kobo ~]# wc -c /proc/net/wlan/driver
0 /proc/net/wlan/driver
[root@kobo ~]#
[root@kobo ~]# echo "=== 3. phy sysfs ????? ==="
=== 3. phy sysfs 與介面清單 ===
[root@kobo ~]# ls /sys/class/ieee80211/phy0/
address_mask  addresses     index         macaddress    name          power         subsystem     uevent
[root@kobo ~]# ls /sys/class/net/
ifb0   ifb1   lo     sit0   tunl0  wlan0
[root@kobo ~]#
[root@kobo ~]# echo "=== 4. wpa_cli ???????? ==="
=== 4. wpa_cli 能力查詢（唯讀） ===
[root@kobo ~]# wpa_cli -v
wpa_cli v2.9-hostap_2_9-11-g77a773710+
Copyright (c) 2004-2019, Jouni Malinen <j@w1.fi> and contributors
[root@kobo ~]# wpa_cli get_capability ap
Selected interface 'wlan0'
FAIL
[root@kobo ~]# wpa_cli get_capability auth_algs
Selected interface 'wlan0'
FAIL
[root@kobo ~]# wpa_cli get_capability encr
Selected interface 'wlan0'
FAIL
[root@kobo ~]#
[root@kobo ~]# echo "=== 5. wpa_supplicant ?????????????? ==="
=== 5. wpa_supplicant 本體線索（字串提示，非定論） ===
[root@kobo ~]# which wpa_cli
/bin/wpa_cli
[root@kobo ~]# ls -l /bin/wpa_cli /bin/wpa_supplicant
-rwxrwxr-x    1 root     root         76248 Jun 25  2021 /bin/wpa_cli
-rwxrwxr-x    1 root     root       1046956 Jun 25  2021 /bin/wpa_supplicant
[root@kobo ~]# strings /bin/wpa_supplicant | grep -iE "group owner|p2p_group_add|ap mode|hostapd" | head -n 30
hostapd_logger: Failed to allocate message buffer
hostapd_logger: STA %02x:%02x:%02x:%02x:%02x:%02x - %s
hostapd_logger: %s
hostapdWPAGroupState=%d
hostapdWPAPTKState=%d
hostapdWPAPTKGroupState=%d
hostapd
AP mode support not included in the build
Ignore scan results in AP mode
AP: ignore received management frame in non-AP mode
nl80211: Failed to enable Probe Request frame reporting in AP mode
nl80211: Skip disabling of Probe Request reporting nl_preq=%p while in AP mode
nl80211: Supports Probe Response offload in AP mode
[root@kobo ~]#
[root@kobo ~]# echo "=== 6. WMT ??????? stat????? ==="
=== 6. WMT 節點存在性（僅 stat，不寫入） ===
[root@kobo ~]# ls -l /dev/wmtWifi /dev/stpbt /dev/stpwmt /proc/driver/wmt_dbg
crw-rw----    1 root     root      192,   0 Dec 21 18:57 /dev/stpbt
crw-rw----    1 root     root      190,   0 Dec 21 18:57 /dev/stpwmt
crw-rw----    1 root     root      155,   0 Dec 21 18:57 /dev/wmtWifi
-rw-rw-r--    1 root     root             0 Dec 21 19:21 /proc/driver/wmt_dbg
[root@kobo ~]#
```

## Batch 6b: `get_capability` parameter verification

```text
[root@kobo ~]# echo "=== 6b. get_capability ????? (??) ==="
=== 6b. get_capability 參數名驗證 (唯讀) ===
[root@kobo ~]# for cap in auth_alg pairwise group group_mgmt key_mgmt proto eap modes channels freq p2p tdls erp fips dr
ivers; do echo "--- $cap"; wpa_cli get_capability $cap; done
--- auth_alg
Selected interface 'wlan0'
OPEN SHARED LEAP SAE--- pairwise
Selected interface 'wlan0'
CCMP TKIP--- group
Selected interface 'wlan0'
CCMP TKIP WEP104 WEP40--- group_mgmt
Selected interface 'wlan0'
AES-128-CMAC--- key_mgmt
Selected interface 'wlan0'
NONE IEEE8021X WPA-EAP WPA-PSK FT-PSK--- proto
Selected interface 'wlan0'
RSN WPA--- eap
Selected interface 'wlan0'
MD5 TLS MSCHAPV2 PEAP TTLS GTC OTP LEAP FAST PAX SAKE GPSK WSC IKEV2 TNC PWD--- modes
Selected interface 'wlan0'
IBSS AP--- channels
Selected interface 'wlan0'
Mode[G] Channels: 1 2 3 4 5 6 7 8 9 10 11
Mode[A] Channels: 36 40 44 48 149 153 157 161 165
Mode[B] Channels: 1 2 3 4 5 6 7 8 9 10 11
--- freq
Selected interface 'wlan0'
Mode[G] Channels:
 1 = 2412 MHz
 2 = 2417 MHz
 3 = 2422 MHz
 4 = 2427 MHz
 5 = 2432 MHz
 6 = 2437 MHz
 7 = 2442 MHz
 8 = 2447 MHz
 9 = 2452 MHz
 10 = 2457 MHz
 11 = 2462 MHz

Mode[A] Channels:
 36 = 5180 MHz
 40 = 5200 MHz
 44 = 5220 MHz
 48 = 5240 MHz
 149 = 5745 MHz
 153 = 5765 MHz
 157 = 5785 MHz
 161 = 5805 MHz
 165 = 5825 MHz

Mode[B] Channels:
 1 = 2412 MHz
 2 = 2417 MHz
 3 = 2422 MHz
 4 = 2427 MHz
 5 = 2432 MHz
 6 = 2437 MHz
 7 = 2442 MHz
 8 = 2447 MHz
 9 = 2452 MHz
 10 = 2457 MHz
 11 = 2462 MHz

--- p2p
Selected interface 'wlan0'
FAIL
--- tdls
Selected interface 'wlan0'
FAIL
--- erp
Selected interface 'wlan0'
FAIL
--- fips
Selected interface 'wlan0'
FAIL
--- drivers
Selected interface 'wlan0'
FAIL
[root@kobo ~]#
```
