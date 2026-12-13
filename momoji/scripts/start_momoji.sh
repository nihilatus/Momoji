#!/bin/sh
# Momoji 單機版一鍵啟動腳本（供 NickelMenu 呼叫）
# 放置在 Kobo 的 /mnt/onboard/.adds/momoji/start_momoji.sh

MOMOJI_DIR="/mnt/onboard/.adds/momoji"
APP_BIN="$MOMOJI_DIR/momoji"
LOG_FILE="/tmp/momoji.log"
PERSIST_LOG_FILE="$MOMOJI_DIR/momoji.log"
PID_FILE="/tmp/momoji.pid"

RESTORED=0

disable_wifi() {
    killall udhcpc 2>/dev/null
    killall wpa_supplicant 2>/dev/null
    /sbin/ifconfig wlan0 down 2>/dev/null
    /sbin/ifconfig eth0 down 2>/dev/null
    if [ -w /dev/wmtWifi ]; then
        echo 0 > /dev/wmtWifi 2>/dev/null
    fi
}

pause_native() {
    # 先暫停 Kobo 看門狗 sickel（否則凍結 nickel 約 30 秒後 sickel 會強制重開機）
    killall -STOP sickel 2>/dev/null
    killall -STOP fickel 2>/dev/null
    killall -STOP hindenburg 2>/dev/null
    # 再暫停 Nickel 避免搶觸控與背景重繪
    killall -STOP nickel 2>/dev/null
}

restore_native() {
    if [ "$RESTORED" -eq 1 ]; then
        return
    fi
    RESTORED=1
    if [ -f "$LOG_FILE" ]; then
        tail -n 500 "$LOG_FILE" > "$LOG_FILE.restore" 2>/dev/null
        if [ -f "$LOG_FILE.restore" ]; then
            cat "$LOG_FILE.restore" > "$PERSIST_LOG_FILE" 2>/dev/null
            rm -f "$LOG_FILE.restore"
        fi
    fi
    rm -f "$PID_FILE"
    sync 2>/dev/null
    # 先恢復 Nickel 並等 1 秒讓其重新回應，再恢復 sickel 避免誤判超時重啟
    killall -CONT nickel 2>/dev/null
    killall -CONT hindenburg 2>/dev/null
    sleep 1
    killall -CONT fickel 2>/dev/null
    killall -CONT sickel 2>/dev/null
}

# 若已在執行中，則停止並恢復原生系統
if [ -f "$PID_FILE" ]; then
    OLD_PID=$(cat "$PID_FILE")
    if kill -0 "$OLD_PID" 2>/dev/null; then
        kill "$OLD_PID" 2>/dev/null
        while kill -0 "$OLD_PID" 2>/dev/null; do
            sleep 1
        done
        # The original launcher restores the native system in its EXIT trap.
        exit 0
    fi
    rm -f "$PID_FILE"
fi

chmod +x "$APP_BIN" 2>/dev/null
echo "[start] launching standalone momoji $(date 2>/dev/null)" > "$LOG_FILE"

# 單機版全程免 Wi-Fi，主動關閉以極大化續航
disable_wifi

trap 'restore_native' INT TERM EXIT
pause_native

sync 2>/dev/null
MOMOJI_HOME="$MOMOJI_DIR" "$APP_BIN" >>"$LOG_FILE" 2>&1 &
APP_PID=$!
echo "$APP_PID" > "$PID_FILE"

wait "$APP_PID"
