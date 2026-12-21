# 2026-12-21 USB Gadget / RNDIS Probe

> Context: Batches 1–3 are read-only on-device root-shell checks of configfs, UDC, kernel config, modules, and stock udev USB scripts (`g1` appears by Batch 3). Batch 4 is a Windows PowerShell `ping`/`ssh` test against a pre-configured `192.168.7.x` link (RNDIS is dev/debug-only; no USB HID keyboard planned).
> Device/FW: Kobo Clara BW N365, FW 4.46.23852 (archive date used; firmware/capture date not printed in output).
> Scope: Batch 1 configfs/modules/UDC/kernel config/`ip link`; Batch 2 `lsmod`/udev `usb` grep/TCP listeners; Batch 3 `g1`, `android_usb`, `dmesg` tail, `/usr/local/Kobo/udev/usb` lines 85–135 (`mtk_usb()`); Batch 4 Windows `ping`/`ssh` check.
> Authority: [Hardware SSOT](../kobo-clara-bw.md); this file keeps raw evidence only.
> Cleaning: Verbatim outputs; 3 ether MACs, IP last octets (`192.168.7.XX`, `192.168.0.XX`), and SSH host-key fingerprint redacted. Batch 3 timestamps (Dec 21 20:44–20:46, uptime ~139–160 s) differ from Batch 1. Only `# CONFIG_USB_NET_RNDIS_WLAN is not set` overlaps [wifi-ap-mode-check](2026-12-21_root-shell_wifi-ap-mode-check.md); Batch 2 `lsmod` matches its Batch 6.

## Raw transcript (Batch 1)

```text
[root@kobo ~]# ls -la /sys/kernel/config/usb_gadget 2>/dev/null || echo "no configfs usb_gadget"
total 0
drwxr-xr-x    2 root     root             0 Jan  1  1970 .
drwxr-xr-x    4 root     root             0 Jan  1  1970 ..
[root@kobo ~]# find /lib/modules/$(uname -r) -name "*ether*" -o -name "*rndis*" -o -name "*composite*" 2>/dev/null
[root@kobo ~]# ls /sys/class/udc
11211000.usb
[root@kobo ~]# zcat /proc/config.gz 2>/dev/null | grep -E "USB_CONFIGFS|USB_ETH|USB_G_ETHER|RNDIS"
# CONFIG_USB_NET_RNDIS_HOST is not set
# CONFIG_USB_NET_RNDIS_WLAN is not set
CONFIG_USB_F_RNDIS=y
CONFIG_USB_CONFIGFS=y
CONFIG_USB_CONFIGFS_SERIAL=y
CONFIG_USB_CONFIGFS_ACM=y
# CONFIG_USB_CONFIGFS_OBEX is not set
# CONFIG_USB_CONFIGFS_NCM is not set
# CONFIG_USB_CONFIGFS_ECM is not set
# CONFIG_USB_CONFIGFS_ECM_SUBSET is not set
CONFIG_USB_CONFIGFS_RNDIS=y
# CONFIG_USB_CONFIGFS_EEM is not set
CONFIG_USB_CONFIGFS_MASS_STORAGE=y
# CONFIG_USB_CONFIGFS_F_LB_SS is not set
CONFIG_USB_CONFIGFS_F_FS=y
CONFIG_USB_CONFIGFS_F_MTP=y
CONFIG_USB_CONFIGFS_F_PTP=y
CONFIG_USB_CONFIGFS_F_ACC=y
CONFIG_USB_CONFIGFS_F_AUDIO_SRC=y
CONFIG_USB_CONFIGFS_UEVENT=y
# CONFIG_USB_CONFIGFS_F_UAC1 is not set
# CONFIG_USB_CONFIGFS_F_UAC2 is not set
CONFIG_USB_CONFIGFS_F_MIDI=y
CONFIG_USB_CONFIGFS_F_HID=y
# CONFIG_USB_CONFIGFS_F_UVC is not set
# CONFIG_USB_CONFIGFS_F_PRINTER is not set
[root@kobo ~]#
[root@kobo ~]# find /sys/kernel/config/usb_gadget -maxdepth 4 2>/dev/null
/sys/kernel/config/usb_gadget
[root@kobo ~]# ip link show
1: lo: <LOOPBACK> mtu 65536 qdisc noop qlen 1
    link/loopback 00:00:00:00:00:00 brd 00:00:00:00:00:00
2: ifb0: <BROADCAST,NOARP> mtu 1500 qdisc noop qlen 32
    link/ether XX:XX:XX:XX:XX:XX brd ff:ff:ff:ff:ff:ff
3: ifb1: <BROADCAST,NOARP> mtu 1500 qdisc noop qlen 32
    link/ether XX:XX:XX:XX:XX:XX brd ff:ff:ff:ff:ff:ff
4: tunl0@NONE: <NOARP> mtu 1480 qdisc noop qlen 1
    link/ipip 0.0.0.0 brd 0.0.0.0
5: sit0@NONE: <NOARP> mtu 1480 qdisc noop qlen 1
    link/sit 0.0.0.0 brd 0.0.0.0
12: wlan0: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500 qdisc mq qlen 3000
    link/ether XX:XX:XX:XX:XX:XX brd ff:ff:ff:ff:ff:ff
[root@kobo ~]#
```

## Batch 2: `lsmod`, udev USB grep, listening TCP ports

```text
[root@kobo ~]# lsmod

wlan_drv_gen4m 1908365 0 - Live 0xbf14a000 (O)
wmt_cdev_bt 16871 0 - Live 0xbf141000 (O)
wmt_chrdev_wifi 12825 1 wlan_drv_gen4m, Live 0xbf138000 (O)
wmt_drv 1059215 4 wlan_drv_gen4m,wmt_cdev_bt,wmt_chrdev_wifi, Live 0xbf000000 (O)
[root@kobo ~]# grep -rn "usb\|gadget\|storage\|udc" /etc/udev/ /usr/local/Kobo/udev/ 2>/dev/null
/usr/local/Kobo/udev/plug:16:echo usb plug $ACTION >> /tmp/nickel-hardware-status &
/usr/local/Kobo/udev/sd:7:MODULE_LOADED=`lsmod | grep -c g_file_storage`
/usr/local/Kobo/udev/ac:12:echo usb ac $ACTION >> /tmp/nickel-hardware-status &
/usr/local/Kobo/udev/usb:9:legacy_usb() {
/usr/local/Kobo/udev/usb:11:    MODULE_LOADED=`lsmod | grep -c -e g_file_storage -e g_mass_storage`
/usr/local/Kobo/udev/usb:27:            if [ -e /drivers/$PLATFORM/g_mass_storage.ko ]; then
/usr/local/Kobo/udev/usb:29:                    /sbin/insmod /drivers/$PLATFORM/g_mass_storage.ko file=$LUNS stall=0 removable=1 $PARAMS
/usr/local/Kobo/udev/usb:34:                            /sbin/insmod /drivers/$PLATFORM/usb/gadget/configfs.ko && /sbin/insmod /drivers/$PLATFORM/usb/gadget/libcomposite.ko && /sbin/insmod /drivers/$PLATFORM/usb/gadget/usb_f_mass_storage.ko
/usr/local/Kobo/udev/usb:37:                            /sbin/insmod /drivers/$PLATFORM/usb/gadget/arcotg_udc.ko
/usr/local/Kobo/udev/usb:41:                    /sbin/insmod /drivers/$PLATFORM/usb/gadget/g_file_storage.ko file=$LUNS stall=0 removable=1 $PARAMS
/usr/local/Kobo/udev/usb:51:            if [ -e /drivers/$PLATFORM/g_mass_storage.ko ]; then
/usr/local/Kobo/udev/usb:52:                    /sbin/rmmod g_mass_storage
/usr/local/Kobo/udev/usb:55:                    /sbin/rmmod g_file_storage
/usr/local/Kobo/udev/usb:57:                            /sbin/rmmod usb_f_mass_storage
/usr/local/Kobo/udev/usb:61:                            /sbin/rmmod arcotg_udc
/usr/local/Kobo/udev/usb:89:mtk_usb() {
/usr/local/Kobo/udev/usb:90:    mkdir -p /sys/kernel/config/usb_gadget/g1
/usr/local/Kobo/udev/usb:91:    mkdir -p /sys/kernel/config/usb_gadget/g1/strings/0x409
/usr/local/Kobo/udev/usb:99:            echo $VENDOR_ID > /sys/kernel/config/usb_gadget/g1/idVendor
/usr/local/Kobo/udev/usb:100:           echo $PRODUCT_ID > /sys/kernel/config/usb_gadget/g1/idProduct
/usr/local/Kobo/udev/usb:101:           echo "$SN" > /sys/kernel/config/usb_gadget/g1/strings/0x409/serialnumber
/usr/local/Kobo/udev/usb:102:           echo "Kobo" > /sys/kernel/config/usb_gadget/g1/strings/0x409/manufacturer
/usr/local/Kobo/udev/usb:103:           echo "eReader-$VERSION" > /sys/kernel/config/usb_gadget/g1/strings/0x409/product
/usr/local/Kobo/udev/usb:104:           mkdir -p /sys/kernel/config/usb_gadget/g1/configs/c.1/strings/0x409
/usr/local/Kobo/udev/usb:105:           echo "KOBOeReader" > /sys/kernel/config/usb_gadget/g1/configs/c.1/strings/0x409/configuration
/usr/local/Kobo/udev/usb:107:           mkdir -p /sys/kernel/config/usb_gadget/g1/functions/mass_storage.0/lun.0
/usr/local/Kobo/udev/usb:108:           echo $PARTITION > /sys/kernel/config/usb_gadget/g1/functions/mass_storage.0/lun.0/file
/usr/local/Kobo/udev/usb:109:           ln -s /sys/kernel/config/usb_gadget/g1/functions/mass_storage.0 /sys/kernel/config/usb_gadget/g1/configs/c.1
/usr/local/Kobo/udev/usb:110:           echo "11211000.usb" > /sys/kernel/config/usb_gadget/g1/UDC
/usr/local/Kobo/udev/usb:113:           echo "" > /sys/kernel/config/usb_gadget/g1/UDC
/usr/local/Kobo/udev/usb:131:   mt811*) mtk_usb;;
/usr/local/Kobo/udev/usb:132:   *) legacy_usb;;
[root@kobo ~]#
[root@kobo ~]# netstat -tlnp 2>/dev/null || ss -tlnp 2>/dev/null
Active Internet connections (only servers)
Proto Recv-Q Send-Q Local Address           Foreign Address         State       PID/Program name
tcp        0      0 0.0.0.0:22              0.0.0.0:*               LISTEN      349/sshd [listener]
tcp        0      0 :::22                   :::*                    LISTEN      349/sshd [listener]
```

## Batch 3: `g1` directory, `android_usb`, `dmesg` tail, `mtk_usb()`

```text
[root@kobo ~]# ls -la /sys/kernel/config/usb_gadget
total 0
drwxr-xr-x    3 root     root             0 Dec 21 20:44 .
drwxr-xr-x    4 root     root             0 Jan  1  1970 ..
drwxr-xr-x    6 root     root             0 Dec 21 20:45 g1
[root@kobo ~]# ls -la /sys/class/android_usb 2>/dev/null
total 0
drwxr-xr-x    2 root     root             0 Dec 21 20:44 .
drwxr-xr-x   60 root     root             0 Dec 21 20:44 ..
lrwxrwxrwx    1 root     root             0 Dec 21 20:46 android0 -> ../../devices/virtual/android_usb/android0
[root@kobo ~]# dmesg | tail -n 25
[  139.816605] .(0)[1264:main_thread][wlan][1264]nicTxFillDesc:(NIC INFO) Compose TXD by Msdu info
[  139.816689] .(0)[1265:hif_thread]padding for alignment
[  139.823455] .(0)[1264:main_thread][wlan][1264]wlanPktTxDone:(TX INFO) TX DONE, Type[ARP] Tag[0xd178bf00] WIDX:PID[1:19] Status[0], SeqNo: 18
[  141.922653] -(0)[1265:hif_thread]mtk_axi_interrupt: 21 callbacks suppressed
[  141.922665] -(0)[1265:hif_thread][wlan] In HIF ISR.
[  143.220212] .(0)[1264:main_thread][wlan][1264]qmHandleEventTxAddBa:(QM INFO) QM:Event +TxBa
[  143.220237] .(0)[1264:main_thread][wlan][1264]qmHandleEventTxAddBa:(QM INFO) QM:Event +TxBa bitmap[0x0] count[3] MaxLen[3839] MinLen[0]
[  144.222205] -(0)[42:kworker/0:1]connlog_ring_emi_to_cache: 3 callbacks suppressed
[  144.222221] .(0)[42:kworker/0:1]wifi_fw cache is full.
[  144.222237] .(0)[42:kworker/0:1]connlog_log_data_handler: 11 callbacks suppressed
[  144.222243] .(0)[42:kworker/0:1][connlog] bt_fw emi ring is empty!!
[  144.352666] -(0)[0:swapper/0]mtk_axi_interrupt: 24 callbacks suppressed
[  144.352684] -(0)[0:swapper/0][wlan] In HIF ISR.
[  144.496285] .(0)[42:kworker/0:1]bd71827-power bd_work_callback():soc(c=75,v=76,clamp_soc=75),vbat(stat=(32,2),v=3970400,vmin=3967800),vsys(v=3966800,vmin=3963600),curr=-78568(avg=-455952),cc=81919304,dcap=1658,fcap=1657
[  149.982447] -(0)[0:swapper/0]mtk_axi_interrupt: 2 callbacks suppressed
[  149.982461] -(0)[0:swapper/0][wlan] In HIF ISR.
[  152.030554] -(0)[0:swapper/0]mtk_axi_interrupt: 1 callbacks suppressed
[  152.030568] -(0)[0:swapper/0][wlan] In HIF ISR.
[  154.735987] .(0)[42:kworker/0:1]bd71827-power bd_work_callback():soc(c=75,v=76,clamp_soc=75),vbat(stat=(32,2),v=3968333,vmin=3965833),vsys(v=3964333,vmin=3961500),curr=-77924(avg=-455952),cc=81903384,dcap=1658,fcap=1657
[  155.308937] -(0)[0:swapper/0]mtk_axi_interrupt: 22 callbacks suppressed
[  155.308952] -(0)[0:swapper/0][wlan] In HIF ISR.
[  157.662730] -(0)[0:swapper/0]mtk_axi_interrupt: 18 callbacks suppressed
[  157.662749] -(0)[0:swapper/0][wlan] In HIF ISR.
[  160.106016] -(0)[0:swapper/0]mtk_axi_interrupt: 1 callbacks suppressed
[  160.106030] -(0)[0:swapper/0][wlan] In HIF ISR.
[root@kobo ~]# sed -n '85,135p' /usr/local/Kobo/udev/usb

        fi
}

mtk_usb() {
        mkdir -p /sys/kernel/config/usb_gadget/g1
        mkdir -p /sys/kernel/config/usb_gadget/g1/strings/0x409

        PARTITION=/dev/mmcblk0p12

        if [ $ACTION == add ]; then
                sync
                umount -l /mnt/onboard

                echo $VENDOR_ID > /sys/kernel/config/usb_gadget/g1/idVendor
                echo $PRODUCT_ID > /sys/kernel/config/usb_gadget/g1/idProduct
                echo "$SN" > /sys/kernel/config/usb_gadget/g1/strings/0x409/serialnumber
                echo "Kobo" > /sys/kernel/config/usb_gadget/g1/strings/0x409/manufacturer
                echo "eReader-$VERSION" > /sys/kernel/config/usb_gadget/g1/strings/0x409/product
                mkdir -p /sys/kernel/config/usb_gadget/g1/configs/c.1/strings/0x409
                echo "KOBOeReader" > /sys/kernel/config/usb_gadget/g1/configs/c.1/strings/0x409/configuration

                mkdir -p /sys/kernel/config/usb_gadget/g1/functions/mass_storage.0/lun.0
                echo $PARTITION > /sys/kernel/config/usb_gadget/g1/functions/mass_storage.0/lun.0/file
                ln -s /sys/kernel/config/usb_gadget/g1/functions/mass_storage.0 /sys/kernel/config/usb_gadget/g1/configs/c.1
                echo "11211000.usb" > /sys/kernel/config/usb_gadget/g1/UDC

        elif [ $ACTION == remove ]; then
                echo "" > /sys/kernel/config/usb_gadget/g1/UDC

                FS_CORRUPT=0
                dosfsck -a -w $PARTITION || dosfsck -a -w $PARTITION || dosfsck -a -w $PARTITION || dosfsck -a -w $PARTITION || FS_CORRUPT=1
                if [ $FS_CORRUPT == 1 ]; then
                        echo "Corruption detected on $PARTITION - rebooting..."
                        reboot
                fi
                mount -o $MOUNTARGS -t vfat $PARTITION /mnt/onboard

                ( sleep 1
                        rm -rf /mnt/onboard/fsck*
                        rm -rf /mnt/onboard/FSCK*
                ) &
        fi
}

case $PLATFORM in
        mt811*) mtk_usb;;
        *) legacy_usb;;
esac
[root@kobo ~]#
```

## Batch 4: Windows PowerShell `ping` / `ssh` verification

```text
PS C:\Users\catan> ping 192.168.7.XX

Pinging 192.168.7.XX with 32 bytes of data:
Reply from 192.168.7.XX: bytes=32 time=1ms TTL=64
Reply from 192.168.7.XX: bytes=32 time<1ms TTL=64
Reply from 192.168.7.XX: bytes=32 time<1ms TTL=64

192.168.7.XX 的 Ping 統計資料:
    封包: 已傳送 = 3，已收到 = 3, 已遺失 = 0 (0% 遺失)，
大約的來回時間 (毫秒):
    最小值 = 0ms，最大值 = 1ms，平均 = 0ms
Control-C
PS C:\Users\catan> ssh root@192.168.7.XX
The authenticity of host '192.168.7.XX (192.168.7.XX)' can't be established.
ED25519 key fingerprint is SHA256:XX.
This host key is known by the following other names/addresses:
    C:\Users\catan/.ssh/known_hosts:4: 192.168.0.XX
Are you sure you want to continue connecting (yes/no/[fingerprint])? yes
Warning: Permanently added '192.168.7.XX' (ED25519) to the list of known hosts.
root@192.168.7.XX's password:
[root@kobo ~]# exit
Connection to 192.168.7.XX closed.
```

## Summary

- **No loadable gadget modules:** `/lib/modules/$(uname -r)` has no `*ether*`, `*rndis*`, or `*composite*` `.ko` files; `lsmod` shows only the 4 MTK combo modules.
- **Built-in configfs gadgets (`=y`):** `CONFIG_USB_CONFIGFS=y`, `CONFIG_USB_F_RNDIS=y`, `CONFIG_USB_CONFIGFS_RNDIS=y`, `CONFIG_USB_CONFIGFS_MASS_STORAGE=y` (plus `SERIAL`/`ACM`/`F_FS`/`F_MTP`/`F_PTP`/`F_ACC`/`F_AUDIO_SRC`/`F_MIDI`/`F_HID`). **`ECM`, `NCM`, `EEM`, `OBEX` are NOT set.** Host `CONFIG_USB_NET_RNDIS_HOST`/`WLAN` are not set.
- **Single UDC shared with stock mass storage:** `/sys/class/udc` contains only `11211000.usb`. `/usr/local/Kobo/udev/usb` `mtk_usb()` (lines 85–135) manages `g1` (`mass_storage.0` -> `/dev/mmcblk0p12`): on `add`, `sync` + `umount -l /mnt/onboard` + bind `11211000.usb`; on `remove`, unbind + up to 4× `dosfsck -a -w` (reboot on fail) + remount vfat.
- **State evolution:** Batch 1 had empty `/sys/kernel/config/usb_gadget` and no `usb0` in `ip link` (TCP listener: `sshd` on port 22 only). Batch 3 showed `g1` present (contents/UDC binding not read) and `/sys/class/android_usb/android0` present; `dmesg` tail had no USB events.
- **Batch 4 reachability:** Windows `ping 192.168.7.XX` got 3/3 replies (0–1 ms, TTL 64), and `ssh root@192.168.7.XX` matched the existing Kobo host key and logged in.
- **Limits:** Batch 4 did not capture the Kobo-side network interface name or UDC binding, so the transcript alone proves reachability/SSH to Kobo on `192.168.7.XX` (maintainer confirmed it was RNDIS). Variables `$VENDOR_ID`/`$PRODUCT_ID`/`$SN`/`$VERSION`/`$MOUNTARGS` before line 85 were not captured.
