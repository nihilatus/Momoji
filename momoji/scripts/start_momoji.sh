#!/bin/sh
# Momoji 單機版啟動腳本（供 NickelMenu 呼叫；傳入 --debug 啟用黑盒子除錯模式）
# 放置在 Kobo 的 /mnt/onboard/.adds/momoji/start_momoji.sh
# 請以 UTF-8 (無 BOM) + Unix LF 換行儲存

MOMOJI_DIR="/mnt/onboard/.adds/momoji"
APP_BIN="$MOMOJI_DIR/momoji"
LOG_FILE="/tmp/momoji.log"
PERSIST_LOG_FILE="$MOMOJI_DIR/momoji.log"
PREV_LOG_FILE="$MOMOJI_DIR/momoji.log.prev"
PID_FILE="/tmp/momoji.pid"
LOG_TAG="start"
DEBUG_MODE=0
# --debug 抓完 EXIT 與 dmesg 後的動作：reboot（比照正式版重開／RC=42 關機）或 none（保留現場）
ON_EXIT_ACTION="${ON_EXIT_ACTION:-reboot}"
HB_INTERVAL="${HB_INTERVAL:-15}"
MOMOJI_ARGS="${MOMOJI_ARGS:-}"

print_asset_help() {
    cat <<'EOF'
Momoji を起動できません。
必要なフォント／辞書がないか、互換性がありません。
完全版 momoji-release を上書きインストールしてください。
（momoji-update にはフォント・辞書が含まれていません）

インストール前に USB でバックアップ：
.adds/momoji/drafts/
.adds/momoji/dict/user_dict.tsv
.adds/momoji/dict/learned_freq.tsv
.adds/momoji/dict/learned_bigram.tsv

dict/ と drafts/ は削除しないでください。
EOF
}

check_assets() {
    if [ ! -f "$APP_BIN" ]; then
        echo "[assets] Missing executable: $APP_BIN" >>"$LOG_FILE"
        return 1
    fi
    chmod +x "$APP_BIN" 2>/dev/null
    MOMOJI_HOME="$MOMOJI_DIR" "$APP_BIN" --check-assets >>"$LOG_FILE" 2>&1
}

case "${1:-}" in
    --check-assets)
        check_assets
        exit $?
        ;;
    --show-asset-help)
        print_asset_help
        exit 0
        ;;
    --debug)
        DEBUG_MODE=1
        LOG_FILE="$MOMOJI_DIR/crash_repro.log"
        LOG_TAG="debug"
        ;;
esac

trap '' HUP

if [ "$DEBUG_MODE" -eq 1 ]; then
    mkdir -p "$MOMOJI_DIR"
fi

if [ "${MOMOJI_DETACHED:-0}" != "1" ]; then
    exec setsid env MOMOJI_DETACHED=1 /bin/sh "$0" "$@" </dev/null >>"$LOG_FILE" 2>&1
fi

# This second guard covers direct script launches. It runs before the PID
# handling, Wi-Fi shutdown, Nickel termination, and the rebooting EXIT trap.
if ! check_assets; then
    echo "[$LOG_TAG] Required assets are unavailable; leaving Nickel untouched" >>"$LOG_FILE"
    exit 1
fi

read_bl() {
    LEDA=$(cat /sys/class/backlight/lm3630a_leda/brightness /sys/class/leds/lm3630a_leda/brightness 2>/dev/null | head -n 1)
    LEDB=$(cat /sys/class/backlight/lm3630a_ledb/brightness /sys/class/leds/lm3630a_ledb/brightness 2>/dev/null | head -n 1)
    echo "leda=${LEDA:-?} ledb=${LEDB:-?}"
}

dump_mem() {
    grep -E '^(MemTotal|MemFree|MemAvailable|Buffers|Cached|SwapTotal|SwapFree):' /proc/meminfo 2>/dev/null
}

count_live_procs() {
    COUNT_NAME="$1"
    LIVE_COUNT=0
    for COMM_PATH in /proc/[0-9]*/comm; do
        [ -r "$COMM_PATH" ] || continue
        PROC_NAME=
        IFS= read -r PROC_NAME < "$COMM_PATH" 2>/dev/null || continue
        [ "$PROC_NAME" = "$COUNT_NAME" ] || continue

        PROC_DIR=${COMM_PATH%/comm}
        PROC_STAT=
        if [ -r "$PROC_DIR/stat" ]; then
            IFS= read -r PROC_STAT < "$PROC_DIR/stat" 2>/dev/null || PROC_STAT=
        fi
        PROC_STATE=${PROC_STAT##*) }
        case "$PROC_STATE" in
            Z*|X*|x*) continue ;;
        esac
        LIVE_COUNT=$((LIVE_COUNT + 1))
    done
    printf '%s\n' "$LIVE_COUNT"
}

disable_wifi() {
    killall udhcpc 2>/dev/null
    killall wpa_supplicant 2>/dev/null
    /sbin/ifconfig wlan0 down 2>/dev/null
    /sbin/ifconfig eth0 down 2>/dev/null
    if [ -w /dev/wmtWifi ]; then
        WMT_COUNT=$(count_live_procs wmt_launcher)
        if [ "$WMT_COUNT" -gt 1 ]; then
            echo "[$LOG_TAG] WARNING: duplicate wmt_launcher ($WMT_COUNT); skipping /dev/wmtWifi write 0" >>"$LOG_FILE"
        else
            echo 0 > /dev/wmtWifi 2>/dev/null
        fi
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
            echo "[$LOG_TAG] Stopping lingering/respawned sickel (pass $((SWEEP + 1)))" >>"$LOG_FILE"
            stop_sickel
        fi
        sleep 0.5
        if ! sickel_alive; then
            break
        fi
        SWEEP=$((SWEEP + 1))
    done
    if sickel_alive; then
        echo "[$LOG_TAG] WARNING: sickel still alive after post-nickel sweep" >>"$LOG_FILE"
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

    if [ "$DEBUG_MODE" -eq 1 ]; then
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
        } >> "$LOG_FILE" 2>&1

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
        return
    fi

    echo "[exit] rc=$APP_RC $(date 2>/dev/null)" >> "$LOG_FILE" 2>/dev/null

    if [ -f "$LOG_FILE" ]; then
        if tail -n 1000 "$LOG_FILE" > "$LOG_FILE.restore" 2>/dev/null; then
            if [ -f "$LOG_FILE.restore" ]; then
                if [ -f "$PERSIST_LOG_FILE" ]; then
                    mv -f "$PERSIST_LOG_FILE" "$PREV_LOG_FILE" 2>/dev/null || cp -f "$PERSIST_LOG_FILE" "$PREV_LOG_FILE" 2>/dev/null
                fi
                cat "$LOG_FILE.restore" > "$PERSIST_LOG_FILE" 2>/dev/null
                rm -f "$LOG_FILE.restore"
            fi
        fi
    fi
    rm -f "$PID_FILE"
    sync 2>/dev/null
    sleep 1

    if [ "$APP_RC" -eq 42 ]; then
        if ! /sbin/poweroff; then
            poweroff
        fi
    else
        if ! /sbin/reboot; then
            reboot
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

# `/proc/<pid>/comm` is compared with `basename "$APP_BIN"` ("momoji", 6
# bytes <= 15 = Linux TASK_COMM_LEN - 1); the Rust binary does not call
# prctl(PR_SET_NAME), so comm stays the executable basename.
STALE_PID_NOTE=
if [ -f "$PID_FILE" ]; then
    OLD_PID=$(cat "$PID_FILE" 2>/dev/null) || OLD_PID=
    case "$OLD_PID" in
        ''|0*|*[!0-9]*)
            STALE_PID_NOTE="[$LOG_TAG] Ignoring stale PID file with invalid PID '$OLD_PID'"
            rm -f "$PID_FILE"
            ;;
        *)
            if kill -0 "$OLD_PID" 2>/dev/null; then
                OLD_COMM=
                if [ -r "/proc/$OLD_PID/comm" ]; then
                    IFS= read -r OLD_COMM 2>/dev/null < "/proc/$OLD_PID/comm" || true
                fi
                if [ "$OLD_COMM" = "$(basename "$APP_BIN")" ]; then
                    kill -TERM "$OLD_PID" 2>/dev/null
                    exit 0
                fi
                STALE_PID_NOTE="[$LOG_TAG] Ignoring stale PID file: pid $OLD_PID belongs to '${OLD_COMM:-unknown}', not $(basename "$APP_BIN")"
            fi
            rm -f "$PID_FILE"
            ;;
    esac
fi

chmod +x "$APP_BIN" 2>/dev/null
if [ "$DEBUG_MODE" -eq 1 ]; then
    BIN_NAME=$(basename "$APP_BIN")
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
    } >> "$LOG_FILE" 2>&1
    sync 2>/dev/null
else
    echo "[start] launching standalone momoji $(date 2>/dev/null)" > "$LOG_FILE"
fi
if [ -n "$STALE_PID_NOTE" ]; then
    echo "$STALE_PID_NOTE" >> "$LOG_FILE"
fi

disable_wifi
stop_native
sync 2>/dev/null

if [ "$DEBUG_MODE" -eq 1 ]; then
    {
        echo "--- PS AFTER STOP ---"
        ps | grep -E 'nickel|sickel|fickel|hindenburg|on-animator|watchdog|momoji|bt' | grep -v grep
        echo "--- LAUNCHING: $APP_BIN $MOMOJI_ARGS ---"
    } >> "$LOG_FILE" 2>&1
    sync 2>/dev/null
fi

APP_RC=1
APP_PID=
HB_PID=
FINISHED=0
trap 'APP_RC=$?; finish' EXIT

if [ "$DEBUG_MODE" -eq 1 ]; then
    export RUST_BACKTRACE=full
    MOMOJI_HOME="$MOMOJI_DIR" MOMOJI_MANAGED_LAUNCHER=1 "$APP_BIN" $MOMOJI_ARGS >>"$LOG_FILE" 2>&1 &
else
    RUST_BACKTRACE=1 MOMOJI_HOME="$MOMOJI_DIR" MOMOJI_MANAGED_LAUNCHER=1 "$APP_BIN" >>"$LOG_FILE" 2>&1 &
fi
APP_PID=$!
echo "$APP_PID" > "$PID_FILE"
trap 'handle_signal' INT TERM

if [ "$DEBUG_MODE" -eq 1 ]; then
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
            echo "[HB up=${UP}s pid=${MPID} rss=${RSS:-?} ${MEM}${BL}]" >> "$LOG_FILE"
            sync 2>/dev/null
            sleep "$HB_INTERVAL"
        done
    ) &
    HB_PID=$!
fi

wait "$APP_PID"
APP_RC=$?
exit "$APP_RC"
