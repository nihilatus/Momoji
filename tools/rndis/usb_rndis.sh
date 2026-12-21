#!/bin/sh
G="/sys/kernel/config/usb_gadget/g_rndis"
UDC_DEV="11211000.usb"
IP_ADDR="192.168.7.2/24"
# 本地管理單播 MAC（兩者須不同，首字節尾碼須為 2/6/A/E）
HOST_MAC="02:11:22:33:44:55"
DEV_MAC="02:11:22:33:44:56"

cleanup_gadget() {
    local_g="$1"
    [ -d "$local_g" ] || return 0

    # 若為 RNDIS，先關閉網卡介面再解綁 UDC
    for iffile in "$local_g"/functions/rndis.*/ifname; do
        [ -f "$iffile" ] || continue
        iface=$(cat "$iffile" 2>/dev/null)
        if [ -n "$iface" ]; then
            ip link set "$iface" down 2>/dev/null
            ip addr flush dev "$iface" 2>/dev/null
        fi
    done

    # 解綁 UDC
    echo "" > "$local_g/UDC" 2>/dev/null

    # 若為 mass_storage（例如原廠殘留的 g1），先釋放 backing file
    for lunfile in "$local_g"/functions/mass_storage.*/lun.*/file; do
        [ -f "$lunfile" ] || continue
        echo "" > "$lunfile" 2>/dev/null
    done

    # 移除 os_desc 裡的軟連結
    for link in "$local_g"/os_desc/*; do
        [ -L "$link" ] && rm -f "$link"
    done

    # 移除 configs 內的軟連結、strings 與 config 目錄
    for cfg in "$local_g"/configs/*; do
        [ -d "$cfg" ] || continue
        for link in "$cfg"/*; do
            [ -L "$link" ] && rm -f "$link"
        done
        for s in "$cfg"/strings/*; do
            [ -d "$s" ] && rmdir "$s" 2>/dev/null
        done
        rmdir "$cfg" 2>/dev/null
    done

    # 移除 functions、gadget strings 與 gadget 本身
    for fn in "$local_g"/functions/*; do
        [ -d "$fn" ] && rmdir "$fn" 2>/dev/null
    done
    for s in "$local_g"/strings/*; do
        [ -d "$s" ] && rmdir "$s" 2>/dev/null
    done
    rmdir "$local_g" 2>/dev/null

    [ ! -d "$local_g" ]
}

teardown() {
    if [ ! -d "$G" ]; then
        echo "USB RNDIS 原本就未啟動"
        return 0
    fi
    if cleanup_gadget "$G"; then
        echo "USB RNDIS 已解除，USB 已還給系統"
        return 0
    else
        echo "警告：USB RNDIS 未完全清除，建議重開機"
        return 1
    fi
}

setup() {
    if [ ! -e "/sys/class/udc/$UDC_DEV" ]; then
        echo "失敗：找不到 UDC ($UDC_DEV)"
        exit 1
    fi

    # 處理既有 gadget：
    # - 若其他 gadget 正佔用 UDC（例如 USB 儲存裝置連線中），直接中止
    # - 若只是斷線後殘留的閒置骨架（例如原廠 g1），先清乾淨以釋放 android0
    for gadget_dir in /sys/kernel/config/usb_gadget/*; do
        [ -d "$gadget_dir" ] || continue
        gname="${gadget_dir##*/}"
        val=$(cat "$gadget_dir/UDC" 2>/dev/null)
        if [ -n "$val" ] && [ "$gadget_dir" != "$G" ]; then
            echo "失敗：UDC 正被 $gname 佔用 ($val)"
            exit 1
        fi
        if ! cleanup_gadget "$gadget_dir"; then
            echo "失敗：無法清除殘留的 $gname"
            exit 1
        fi
    done

    mkdir -p "$G" || { echo "失敗：無法建立 configfs 目錄"; exit 1; }
    echo 0x1d6b > "$G/idVendor"
    echo 0x0104 > "$G/idProduct"
    echo 0x0100 > "$G/bcdDevice"
    echo 0x0200 > "$G/bcdUSB"
    echo 0xEF   > "$G/bDeviceClass"
    echo 0x02   > "$G/bDeviceSubClass"
    echo 0x01   > "$G/bDeviceProtocol"

    mkdir -p "$G/strings/0x409"
    printf '%s' "kobo-rndis-01" > "$G/strings/0x409/serialnumber"
    printf '%s' "Kobo"          > "$G/strings/0x409/manufacturer"
    printf '%s' "RNDIS"         > "$G/strings/0x409/product"

    mkdir -p "$G/configs/c.1/strings/0x409"
    printf '%s' "RNDIS" > "$G/configs/c.1/strings/0x409/configuration"
    echo 500 > "$G/configs/c.1/MaxPower"

    if ! mkdir -p "$G/functions/rndis.usb0"; then
        echo "失敗：無法建立 rndis.usb0"
        cleanup_gadget "$G" >/dev/null
        exit 1
    fi

    echo "$HOST_MAC" > "$G/functions/rndis.usb0/host_addr"
    echo "$DEV_MAC"  > "$G/functions/rndis.usb0/dev_addr"

    echo 1    > "$G/os_desc/use"
    echo 0xcd > "$G/os_desc/b_vendor_code"
    printf '%s' "MSFT100" > "$G/os_desc/qw_sign"
    if [ -d "$G/functions/rndis.usb0/os_desc/interface.rndis" ]; then
        printf '%s' "RNDIS"   > "$G/functions/rndis.usb0/os_desc/interface.rndis/compatible_id"
        printf '%s' "5162001" > "$G/functions/rndis.usb0/os_desc/interface.rndis/sub_compatible_id"
    fi

    if ! ln -s "$G/functions/rndis.usb0" "$G/configs/c.1/"; then
        echo "失敗：無法連結 rndis.usb0"
        cleanup_gadget "$G" >/dev/null
        exit 1
    fi
    ln -s "$G/configs/c.1" "$G/os_desc/"

    ERR=$( (echo "$UDC_DEV" > "$G/UDC") 2>&1 )
    if [ $? -ne 0 ]; then
        echo "失敗：無法綁定 $UDC_DEV ($ERR)"
        cleanup_gadget "$G" >/dev/null
        exit 1
    fi

    IFACE=$(cat "$G/functions/rndis.usb0/ifname" 2>/dev/null)
    if [ -z "$IFACE" ]; then
        echo "失敗：找不到 RNDIS 網卡介面"
        cleanup_gadget "$G" >/dev/null
        exit 1
    fi

    ip addr flush dev "$IFACE" 2>/dev/null
    if ! ip addr add "$IP_ADDR" dev "$IFACE" || ! ip link set "$IFACE" up; then
        echo "失敗：設定 $IFACE IP 失敗"
        cleanup_gadget "$G" >/dev/null
        exit 1
    fi

    echo "USB RNDIS 已啟動 ($IFACE: $IP_ADDR)"
}

case "$1" in
    on)  setup ;;
    off) teardown ;;
    *)   echo "用法: $0 {on|off}" ;;
esac
