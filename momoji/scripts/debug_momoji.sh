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
if [ "$STOP_NICKEL" -eq 1 ]; then
    sleep 1
    killall -TERM nickel 2>/dev/null
    sleep 1
    killall -9 nickel 2>/dev/null
fi

if [ "$STOP_SICKEL" -eq 1 ]; then
    killall -TERM sickel 2>/dev/null
    sleep 1
    killall -9 sickel 2>/dev/null
fi

{
    echo "--- PS AFTER STOP ---"
    ps | grep -E 'nickel|sickel|hindenburg|on-animator|watchdog|momoji|bt' | grep -v grep
    echo "--- LAUNCHING: $MOMOJI_BIN $MOMOJI_ARGS ---"
} >> "$LOG" 2>&1
sync

# 啟動 momoji（開啟完整 Rust Backtrace）
export RUST_BACKTRACE=full
# 比照 start_momoji.sh: managed 模式下 Rust 只 exit(code)，由本腳本負責抓完 log 後再重啟/關機（避免 Rust 自行 reboot 搶斷 EXIT 抓取）
MOMOJI_HOME="$MOMOJI_DIR" MOMOJI_MANAGED_LAUNCHER=1 "$MOMOJI_BIN" $MOMOJI_ARGS >> "$LOG" 2>&1 &
APP_PID=$!

# 背景心跳：每 15 秒寫入 uptime、momoji RSS、系統可用記憶體與背光並強制 sync
(
    while kill -0 "$APP_PID" 2>/dev/null; do
        MPID=$(pidof "$BIN_NAME" 2>/dev/null | awk '{print $1}')
        [ -z "$MPID" ] && MPID="$APP_PID"
        RSS=$(awk '/^VmRSS:/ {print $2$3}' "/proc/$MPID/status" 2>/dev/null)
        MEM=$(awk '/^(MemFree|MemAvailable):/ {printf "%s%s ", $1, $2}' /proc/meminfo 2>/dev/null)
        BL=$(read_bl)
        UP=$(awk '{print $1}' /proc/uptime 2>/dev/null)
        echo "[HB up=${UP}s pid=${MPID} rss=${RSS:-?} ${MEM}${BL}]" >> "$LOG"
        sync
        sleep "$HB_INTERVAL"
    done
) &
HB_PID=$!

# 等待 momoji 結束並捕捉 Exit Code
wait "$APP_PID"
RC=$?

kill "$HB_PID" 2>/dev/null
wait "$HB_PID" 2>/dev/null

{
    echo "=== EXIT code=$RC $(date) ==="
    echo "--- UPTIME AFTER ---"
    uptime
    echo "--- BACKLIGHT AFTER ---"
    read_bl
    echo "--- MEM AFTER ---"
    dump_mem
    echo "--- PS AFTER EXIT ---"
    ps | grep -E 'nickel|sickel|hindenburg|on-animator|watchdog|momoji|bt' | grep -v grep
    echo "--- DMESG FILTERED ---"
    dmesg | grep -iE 'oom|kill|panic|watchdog|lm3630|hwtcon|epdc|bt|bluedroid|segfault|vfat|mmc' | tail -n 50
    echo "--- DMESG TAIL 60 ---"
    dmesg | tail -n 60
    echo "=== END CAPTURE (action=$ON_EXIT_ACTION) ==="
} >> "$LOG" 2>&1
sync
sleep 2

if [ "$ON_EXIT_ACTION" = "reboot" ]; then
    if [ "$RC" -eq 42 ]; then
        /sbin/poweroff
    else
        /sbin/reboot
    fi
fi
