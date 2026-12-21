# 2026-12-21 USB Gadget／RNDIS 唯讀查核

> 情境：維護者於實機 root shell 執行唯讀指令，未更動裝置或服務狀態。查核目的為確認 USB gadget（device mode）側的 configfs、UDC 與 RNDIS／ether 相關 kernel 組態及模組是否存在，以及目前是否已配置任何 gadget 網路介面。
> 裝置／韌體：Kobo Clara BW N365, FW 4.46.23852（同本資料夾慣例；指令輸出未印出韌體版號，擷取日期原始檔未記載，以封存日 2026-12-21 為檔名日期）。
> 範圍：第一批 `/sys/kernel/config/usb_gadget` 的內容（`ls -la` 與 `find -maxdepth 4`）、`/lib/modules/$(uname -r)` 下 ether／rndis／composite 模組是否存在、`/sys/class/udc`、`/proc/config.gz` 的 `USB_CONFIGFS`／`USB_ETH`／`USB_G_ETHER`／`RNDIS` 設定，以及 `ip link show` 的介面清單；第二批 `lsmod`、`/etc/udev/` 與 `/usr/local/Kobo/udev/` 的 `usb`／`gadget`／`storage`／`udc` 引用（grep 行號），以及 `netstat`／`ss` 的 TCP 監聽連接埠；第三批 `/sys/kernel/config/usb_gadget` 的 `g1` 殘留狀態、`/sys/class/android_usb`、`dmesg` 尾段，以及 `/usr/local/Kobo/udev/usb` 第 85–135 行（`mtk_usb()` 完整內容）；第四批自 Windows PowerShell 對 `192.168.7.X` 的 `ping` 與 `ssh root@` 登入驗證。
> 事實權威為[硬體 SSOT](../kobo-clara-bw.md)；本檔只保存原始證據，不重複定義事實。
> 整理：四批指令與輸出依維護者貼上原文照錄，未改寫，僅遮罩：第一批 `ip link show` 的三個 ether MAC 位址遮罩為 `XX:XX:XX:XX:XX:XX`、第四批兩處 IP 尾段遮罩為 `192.168.7.XX` 與 `192.168.0.XX`，SSH host key 指紋遮罩為 `XX`；其餘無密碼或金鑰內容，模組載入位址照原文保留。第三批節點時間戳為 Dec 21 20:44–20:46、`dmesg` 為開機後約 139–160 秒，與第一批擷取時點不同，不直接等同同一快照。與 [wifi-ap-mode-check](2026-12-21_root-shell_wifi-ap-mode-check.md) 重疊者僅 `# CONFIG_USB_NET_RNDIS_WLAN is not set` 一行（該檔為 Wi-Fi grep 順帶出現），第二批 `lsmod` 四模組與該檔第六批相同。

## 原始 transcript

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

## 補充 transcript（第二批：`lsmod`／udev usb 腳本 grep／監聽連接埠）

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

## 補充 transcript（第三批：`g1` 殘留狀態／`android_usb`／dmesg 尾段／`mtk_usb()` 全文）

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

## 補充 transcript（第四批：Windows 端 `ping`／`ssh` 驗證）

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

## 結果摘要

- **第一批 configfs gadget 目錄存在但未配置任何 gadget**：`/sys/kernel/config/usb_gadget` 的 `ls -la` 僅有 `.` 與 `..`（`total 0`），`find -maxdepth 4` 僅回傳目錄本身，無子 gadget、function 或 configuration（第三批同路徑已出現 `g1`，見下）。
- **無 ether／rndis／composite 模組檔**：`/lib/modules/$(uname -r)` 下以 `*ether*`、`*rndis*`、`*composite*` 搜尋無任何輸出。
- **UDC 已註冊**：`/sys/class/udc` 僅含 `11211000.usb` 一個項目，與裝置樹 `usb@11211000` 對應。
- **Kernel config 顯示 configfs 與 RNDIS function 為內建（`=y`）**：`CONFIG_USB_CONFIGFS=y`、`CONFIG_USB_F_RNDIS=y`、`CONFIG_USB_CONFIGFS_RNDIS=y`，另有 `SERIAL`、`ACM`、`MASS_STORAGE`、`F_FS`、`F_MTP`、`F_PTP`、`F_ACC`、`F_AUDIO_SRC`、`F_MIDI`、`F_HID` 等 configfs function 為 `=y`；`ECM`、`NCM`、`EEM`、`OBEX` 為未設定。`USB_ETH`、`USB_G_ETHER` 模式無回傳行。host 側的 `CONFIG_USB_NET_RNDIS_HOST`、`CONFIG_USB_NET_RNDIS_WLAN` 均未設定。
- **`ip link show` 無 gadget 網路介面**：僅 `lo`、`ifb0`、`ifb1`、`tunl0`、`sit0`、`wlan0`，無 `usb0` 或其他 ether gadget 介面，與未配置 gadget 的 configfs 狀態一致。
- **第二批 `lsmod` 無 gadget 相關模組已載入**：僅 `wlan_drv_gen4m`、`wmt_drv`、`wmt_chrdev_wifi`、`wmt_cdev_bt` 四個 MTK combo 模組（位址與 [wifi-ap-mode-check](2026-12-21_root-shell_wifi-ap-mode-check.md) 第六批相同），無 `g_mass_storage`、`g_file_storage`、`libcomposite`、`usb_f_*` 或 rndis 模組在列。
- **Stock udev USB 腳本走 mass-storage gadget，非 RNDIS**：grep 命中全在 `/usr/local/Kobo/udev/`（`/etc/udev/` 無命中），主檔 `usb` 含 `legacy_usb()`（`insmod` `g_mass_storage.ko` 或 fallback 的 `configfs.ko`＋`libcomposite.ko`＋`usb_f_mass_storage.ko`＋`arcotg_udc.ko`、`g_file_storage.ko`，卸載走對應 `rmmod`）與 `mtk_usb()`（`mt811*` 平台經 configfs 建立 gadget `g1`：`idVendor`／`idProduct`、`serialnumber`、`manufacturer=Kobo`、`product=eReader-$VERSION`、`configuration=KOBOeReader`、function 僅 `mass_storage.0` 的 `lun.0/file` 指向 `$PARTITION`，最後將 `11211000.usb` 寫入 `UDC` 綁定，移除時寫空解綁）。命中行中無 rndis function 的建立字串。
- **TCP 監聽僅 sshd**：`netstat`／`ss` 僅顯示 `349/sshd` 在 `0.0.0.0:22` 與 `:::22` 監聽，無其他 TCP 服務。
- **第三批 `g1` 已存在（與第一批空目錄不同）**：Dec 21 20:45 的 `ls -la /sys/kernel/config/usb_gadget` 顯示子目錄 `g1`（`total 0` 但目錄項計數為 3）。本批僅列到頂層，未讀取 `g1/UDC`、`g1/functions/` 或 `g1/configs/` 內容，g1 是殘留未綁定還是作用中，單憑本批不足以定論；成因（經歷插拔或 `mtk_usb` 建立後未清）亦未由本批證據判定。
- **`android_usb` 類別存在**：`/sys/class/android_usb/android0` 存在，指向 `../../devices/virtual/android_usb/android0`（Dec 21 20:46）。
- **第三批 dmesg 尾段（開機後約 139–160 秒）無 USB 訊息**：`tail -n 25` 僅見 wlan HIF 中斷、`connlog` 與 `bd71827-power` 電池週期行（`soc=75`），無 gadget／UDC／mass-storage 增刪或列舉行；此尾段切片不涵蓋開機早期，USB 事件是否出現在更早時間戳未由本批回答。
- **`mtk_usb()` 全文補齊觸發與還原流程（sed 第 85–135 行）**：`PARTITION` 在函式內固定為 `/dev/mmcblk0p12`。`$ACTION == add` 時先 `sync` 並 `umount -l /mnt/onboard`，再寫入 vendor／product／serial／manufacturer／product 字串、`configs/c.1`（`configuration=KOBOeReader`，function 僅 `mass_storage.0` 且 `lun.0/file` 指向 `$PARTITION`）並綁定 `11211000.usb`。`$ACTION == remove` 時先寫空 `UDC` 解綁，再對 `$PARTITION` 連試四次 `dosfsck -a -w`（皆失敗標記 `FS_CORRUPT=1` 並 `reboot`），成功後以 vfat 掛回 `/mnt/onboard` 並背景清理 `fsck*`／`FSCK*` 殘檔。分派仍為 `mt811*` 走 `mtk_usb`、其餘走 `legacy_usb`。
- **第四批 Windows 端 ping／SSH 驗證通過**：`ping 192.168.7.XX` 封包 3 傳 3 收、0% 遺失，`TTL=64`、來回時間 0–1 ms（`Control-C` 中止，未跑滿預設次數）。隨後 `ssh root@192.168.7.XX` 的 host key 指紋與 `known_hosts` 中另一位址 `192.168.0.XX` 的既有項目相同（OpenSSH 提示 known by the following other names），接受連線後以密碼登入成功，進入 `[root@kobo ~]#` shell，`exit` 後連線正常關閉。維護者述明本批結案（確認可以），本檔摘要僅就 transcript 證據範圍記載。
- **限制**：第一至三批為唯讀探測、第四批為 Windows 端連線驗證，未在本檔內實際建立 gadget（RNDIS function 組態）、綁定 UDC 或對主機列舉的 Kobo 端紀錄；第四批證明 `192.168.7.XX` 網路路徑可達且 sshd 可登入，但 Kobo 端對應介面名稱與鏈路類型（USB gadget 網路或其他路徑）未在本批擷取，不能僅憑本批定論介面身分。第二批的觸發疑問已由第三批全文部分回答（`add`／`remove` 分支、還原掛載流程），但 `$VENDOR_ID`、`$PRODUCT_ID`、`$SN`、`$VERSION`、`$MOUNTARGS` 的來源在第 85 行以前未擷取，實機插拔的實際列舉與第三批 `g1` 的綁定狀態未測試。
