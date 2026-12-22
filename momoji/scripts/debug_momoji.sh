#!/bin/sh
# 相容轉發入口：黑盒子除錯模式已整併至 start_momoji.sh --debug
# 放置在 Kobo 的 /mnt/onboard/.adds/momoji/debug_momoji.sh
# 請以 UTF-8 (無 BOM) + Unix LF 換行儲存

MOMOJI_DIR="/mnt/onboard/.adds/momoji"
exec /bin/sh "$MOMOJI_DIR/start_momoji.sh" --debug "$@"
