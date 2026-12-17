#!/bin/sh
# Kobo Clara BW - momoji 閒置重啟除錯黑盒子腳本
# 請以 UTF-8 (無 BOM) + Unix LF 換行儲存

# 避免終止 nickel 時連帶收到 SIGHUP 導致記錄中斷
trap '' HUP

# === 依實機路徑調整以下參數 ===
MOMOJI_DIR="/mnt/onboard/.adds/momoji"
MOMOJI_BIN="$MOMOJI_DIR/momoji"
MOMOJI_ARGS=""
LOG="$MOMOJI_DIR/crash_repro.log"

# 若由本腳本負責終止 nickel，維持 1；若 MOMOJI_BIN 改指向你原本會自砍 nickel 的腳本，請改為 0
STOP_NICKEL=1
# 第一次復現建議維持 0（忠實還原現場並觀察 ps 是否殘留 sickel）；若硬重開且沒寫到 EXIT，再改 1 交叉驗證
STOP_SICKEL=0
# 抓完 EXIT 與 dmesg 後的動作：reboot（自動重開回系統避免畫面卡住）或 none（保留現場）
ON_EXIT_ACTION="reboot"
HB_INTERVAL=15
# ==============================

mkdir -p "$MOMOJI_DIR"
BIN_NAME=$(basename "$MOMOJI_BIN")

read_bl() {
    LEDA=$(cat /sys/class/backlight/lm3630a_leda/brightness /sys/class/leds/lm3630a_leda/brightness 2>/dev/null | head -n 1)
    LEDB=$(cat /sys/class/backlight/lm3630a_ledb/brightness /sys/class/leds/lm3630a_ledb/brightness 2>/dev/null | head -n 1)
    echo "leda=${LEDA:-?} ledb=${LEDB:-?}"
}

dump_mem() {
    grep -E '^(MemTotal|MemFree|MemAvailable|Buffers|Cached|SwapTotal|SwapFree):' /proc/meminfo 2>/dev/null
}

{
    echo "========================================"
    echo "=== START $(date) ==="
    echo "--- UPTIME ---"
    uptime
    echo "--- PSTORE (前次 Kernel Crash 痕跡) ---"
    ls -la /sys/fs/pstore/ 2>/dev/null || echo "(no pstore)"
    echo "--- BACKLIGHT BEFORE ---"
    read_bl
    echo "--- MEM BEFORE ---"
    dump_mem
    echo "--- PS BEFORE ---"
    ps | grep -E 'nickel|sickel|hindenburg|on-animator|watchdog|momoji|bt' | grep -v grep
} >> "$LOG" 2>&1
sync

# 讓 NickelMenu 先完成 spawn 回傳，再終止 nickel（而非 SIGSTOP）
if [ "$STOP_NICKEL" -eq 1
