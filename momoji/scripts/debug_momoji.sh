#!/bin/sh
# Kobo Clara BW - momoji 閒置重啟除錯黑盒子腳本（環境完全對齊 start_momoji.sh）
# 放置在 Kobo 的 /mnt/onboard/.adds/momoji/debug_momoji.sh
# 請以 UTF-8 (無 BOM) + Unix LF 換行儲存

MOMOJI_DIR="/mnt/onboard/.adds/momoji"
MOMOJI_BIN="$MOMOJI_DIR/momoji"
MOMOJI_ARGS=""
LOG="$MOMOJI_DIR/crash_repro.log"
PID_FILE="/tmp/momoji.pid"

# 抓完 EXIT 與 dmesg 後的動作：reboot（比照正式版重開／RC=42 關機）或 none（保留現場）
ON_EXIT_ACTION="reboot"
HB_INTERVAL=15

trap '' HUP
mkdir -p "$MOMOJI_DIR"

if [ "${MOMOJI_DEBUG_DETACHED:-0}" != "1" ]; then
    exec setsid env MOMOJI_DEBUG_DETACHED=1 /bin/sh "$0" "$@" </dev/null >>"$LOG" 2>&1
fi

# Keep Nickel alive when required assets are unavailable, including direct
# debug-script launches outside the NickelMenu preflight chain.
if ! /bin/sh "$MOMOJI_DIR/start_momoji.sh" --check-assets; then
    echo "[assets] Required assets are unavailable; leaving Nickel untouched" >>"$LOG"
    exit 1
fi

BIN_NAME=$(basename "$MOMOJI_BIN")

read_bl() {
    LEDA=$(cat /sys/class/backlight/lm3630a_leda/brightness /sys/class/leds/lm3630a_leda/brightness 2>/dev/null | head -n 1)
    LEDB=$(cat /sys/class/backlight/lm3630a_ledb/brightness /sys/class/leds/lm3630a_ledb/brightness 2>/dev/null | head -n 1)
    echo "leda=${LEDA:-?} ledb=${LEDB:-?}"
}

dump_mem() {
    grep -E '^(MemTotal|MemFree|MemAvailable|Buffers|Cached|SwapTotal|SwapFree):' /proc/meminfo 2>/dev/null
}

disable_wifi() {
    killall udhcpc 2>/dev/null
    killall wpa_supplicant 2>/dev/null
    /sbin/ifconfig wlan0 down 2>/dev/null
    /sbin/ifconfig eth0 down 2>/dev/null
    if [ -w /dev/wmtWifi ]; then
        echo 0 > /dev/wmtWifi 2>/dev/null
    fi
}

process_alive() {
    killall -0 "$1" 2>/dev/null
}

stop_process_now() {
    PROCESS_NAME="$1"
    if ! process_alive "$PROCESS_NAME"; then
        return 0
    fi
    killall -TERM "$PROCESS_NAME" 2>/dev/null
    WAITED=0
    while process_alive "$PROCESS_NAME" && [ "$WAITED" -lt 5 ]; do
        sleep 0.1
        WAITED=$((WAITED + 1))
    done
    if process_alive "$PROCESS_NAME"; then
        killall -KILL "$PROCESS_NAME" 2>/dev/null
        WAITED=0
        while process_alive "$PROCESS_NAME" && [ "$WAITED" -lt 10 ]; do
            sleep 0.1
            WAITED=$((WAITED + 1))
        done
    fi
}

sickel_alive() {
    process_alive sickel || process_alive sickel-launcher || process_alive sickel-launcher.sh
}

stop_sickel() {
    stop_process_now sickel-launcher
    stop_process_now sickel-launcher.sh
    stop_process_now sickel
}

stop_native() {
    # Signal nickel and watchdogs together so nickel cannot linger and re-activate
    # sickel over the session bus during serial sleep gaps.
    for PROC in sickel-launcher sickel-launcher.sh sickel fickel hindenburg nickel; do
        killall -TERM "$PROC" 2>/dev/null
    done

    WAITED=0
    while (process_alive nickel || process_alive hindenburg || process_alive fickel) && [ "$WAITED" -lt 30 ]; do
        if [ "$WAITED" -eq 5 ]; then
            for PROC in sickel-launcher sickel-launcher.sh sickel fickel hindenburg; do
                killall -KILL "$PROC" 2>/dev/null
            done
        fi
        sleep 0.1
        WAITED=$((WAITED + 1))
    done

    for PROC in fickel hindenburg nickel; do
        if process_alive "$PROC"; then
            killall -KILL "$PROC" 2>/dev/null
            KILL_WAIT=0
            while process_alive "$PROC" && [ "$KILL_WAIT" -lt 20 ]; do
                sleep 0.1
                KILL_WAIT=$((KILL_WAIT + 1))
            done
        fi
    done

    # Allow any in-flight com.kobo.watchdog.Sickel D-Bus activation emitted as
    # nickel exited to settle, then sweep sickel/sickel-launcher if present.
    SWEEP=0
    while [ "$SWEEP" -lt 3 ]; do
        if sickel_alive; then
            echo "[debug] Stopping lingering/respawned sickel (pass $((SWEEP + 1)))" >>"$LOG"
            stop_sickel
        fi
        sleep 0.5
        if ! sickel_alive; then
            break
        fi
        SWEEP=$((SWEEP + 1))
    done
    if sickel_alive; then
        echo "[debug] WARNING: sickel still alive after post-nickel sweep" >>"$LOG"
        stop_sickel
    fi
}

finish() {
    if [ "$FINISHED" -eq 1 ]; then
        return
    fi
    FINISHED=1

    if [ -n "$HB_PID" ]; then
        kill "$HB_PID" 2>/dev/null
        wait "$HB_PID" 2>/dev/null
    fi

    {
        echo "=== EXIT code=$APP_RC $(date 2>/dev/null) ==="
        echo "--- UPTIME AFTER ---"
        uptime
        echo "--- BACKLIGHT AFTER ---"
        read_bl
        echo "--- MEM AFTER ---"
        dump_mem
        echo "--- PS AFTER EXIT ---"
        ps | grep -E 'nickel|sickel|fickel|hindenburg|on-animator|watchdog|momoji|bt' | grep -v grep
        echo "--- DMESG FILTERED ---"
        dmesg | grep -iE 'oom|kill|panic|watchdog|lm3630|hwtcon|epdc|bt|bluedroid|segfault|vfat|mmc' | tail -n 50
        echo "--- DMESG TAIL 60 ---"
        dmesg | tail -n 60
        echo "=== END CAPTURE (action=$ON_EXIT_ACTION) ==="
    } >> "$LOG" 2>&1

    rm -f "$PID_FILE"
    sync 2>/dev/null
    sleep 2

    if [ "$ON_EXIT_ACTION" = "reboot" ]; then
        if [ "$APP_RC" -eq 42 ]; then
            if ! /sbin/poweroff; then
                poweroff
            fi
        else
            if ! /sbin/reboot; then
                reboot
            fi
        fi
    fi
}

handle_signal() {
    if [ -n "$APP_PID" ]; then
        kill -TERM "$APP_PID" 2>/dev/null
        wait "$APP_PID"
        APP_RC=$?
    fi
    exit "$APP_RC"
}

if [ -f "$PID_FILE" ]; then
    OLD_PID=$(cat "$PID_FILE")
    if kill -0 "$OLD_PID" 2>/dev/null; then
        kill -TERM "$OLD_PID" 2>/dev/null
        exit 0
    fi
    rm -f "$PID_FILE"
fi

chmod +x "$MOMOJI_BIN" 2>/dev/null

{
    echo "========================================"
    echo "=== START $(date 2>/dev/null) ==="
    echo "--- UPTIME ---"
    uptime
    echo "--- PSTORE (前次 Kernel Crash 痕跡) ---"
    ls -la /sys/fs/pstore/ 2>/dev/null || echo "(no pstore)"
    echo "--- BACKLIGHT BEFORE ---"
    read_bl
    echo "--- MEM BEFORE ---"
    dump_mem
    echo "--- PS BEFORE ---"
    ps | grep -E 'nickel|sickel|fickel|hindenburg|on-animator|watchdog|momoji|bt' | grep -v grep
} >> "$LOG" 2>&1
sync 2>/dev/null

disable_wifi
stop_native
sync 2>/dev/null

{
    echo "--- PS AFTER STOP ---"
    ps | grep -E 'nickel|sickel|fickel|hindenburg|on-animator|watchdog|momoji|bt' | grep -v grep
    echo "--- LAUNCHING: $MOMOJI_BIN $MOMOJI_ARGS ---"
} >> "$LOG" 2>&1
sync 2>/dev/null

APP_RC=1
APP_PID=
HB_PID=
FINISHED=0
trap 'APP_RC=$?; finish' EXIT

export RUST_BACKTRACE=full
MOMOJI_HOME="$MOMOJI_DIR" MOMOJI_MANAGED_LAUNCHER=1 "$MOMOJI_BIN" $MOMOJI_ARGS >> "$LOG" 2>&1 &
APP_PID=$!
echo "$APP_PID" > "$PID_FILE"
trap 'handle_signal' INT TERM

# 背景心跳：每 15 秒寫入 uptime、momoji RSS、系統可用記憶體與背光並強制 sync
(
    while kill -0 "$APP_PID" 2>/dev/null; do
        MPID="$APP_PID"
        if [ ! -r "/proc/$MPID/status" ]; then
            MPID=$(pidof "$BIN_NAME" 2>/dev/null | awk '{print $1}')
            [ -z "$MPID" ] && MPID="$APP_PID"
        fi
        RSS=$(awk '/^VmRSS:/ {print $2$3}' "/proc/$MPID/status" 2>/dev/null)
        MEM=$(awk '/^(MemFree|MemAvailable):/ {printf "%s%s ", $1, $2}' /proc/meminfo 2>/dev/null)
        BL=$(read_bl)
        UP=$(awk '{print $1}' /proc/uptime 2>/dev/null)
        echo "[HB up=${UP}s pid=${MPID} rss=${RSS:-?} ${MEM}${BL}]" >> "$LOG"
        sync 2>/dev/null
        sleep "$HB_INTERVAL"
    done
) &
HB_PID=$!

wait "$APP_PID"
APP_RC=$?
exit "$APP_RC"
