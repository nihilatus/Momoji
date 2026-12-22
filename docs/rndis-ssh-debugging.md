# RNDIS SSH 連線、除錯與遠端部署踩坑指南

> **對象：** 透過 USB RNDIS（`192.168.7.2`）連進 Kobo Clara BW N365 的開發者與未來 AI 代理。
>
> **定位：** 本文件專收 **SSH 連線、除錯工具、判讀誤區與檔案傳輸陷阱**；不重複 [硬體 SSOT](hardware/kobo-clara-bw.md) 的核心硬體規格。本頁所有結論的原始實測紀錄歸檔於 [2026-12-22_root-shell_ssh-rndis-and-debug-env-recon.md](hardware/logs/2026-12-22_root-shell_ssh-rndis-and-debug-env-recon.md)。

---

## 1. 最大陷阱：`sshd` 的 `ForceCommand`（非互動指令必須走 `ssh -T` + `stdin`）

Kobo 原廠 `/etc/ssh/sshd_config` 對 `root` 設了：

```text
Match User root
    ForceCommand /etc/ssh/initial_ssh_setup.sh
```

而 `/etc/ssh/initial_ssh_setup.sh` 的最後一行是直接 `exec /bin/sh`，**完全忽略 `$SSH_ORIGINAL_COMMAND`**。因此：

| 寫法 | 實際行為 | 結論 |
| :--- | :--- | :--- |
| `ssh root@192.168.7.2 'cmd'` | 遠端開出互動 `/bin/sh` 一直等 `stdin` | **永遠卡死** |
| `ssh -n root@192.168.7.2 'cmd'` | 收到 EOF 立即 `exit 0` | **假成功（完全沒執行指令、輸出空白）** |
| `printf '%s\n' 'cmd' 'exit' \| ssh -T ... root@192.168.7.2` | 關閉 PTY，由 `stdin` 餵給 `/bin/sh` 並正常退出 | **唯一正解** |

**標準非互動範本（Bash / WSL2）：**

```bash
printf '%s\n' \
  'uname -a' \
  'uptime' \
  'exit' | ssh -T -o BatchMode=yes -o ConnectTimeout=5 root@192.168.7.2
```

- **私鑰權限：** WSL2 若出現 `Permissions 0644 ... are too open`，請先執行 `chmod 600 ~/.ssh/id_rsa`。
- **休眠斷線：** `sshd_config` 設為 `ClientAliveInterval 15` × `ClientAliveCountMax 4`（約 **60 秒**），進入深度 `mem` 休眠超過 60 秒後連線會斷開；清醒、打字、閒置、軟休眠期間都會保持連線。
- **提醒：** 遠端 `ForceCommand` 也同時攔截任何 `sftp` / `scp` subsystem。

---

## 2. 檔案上下傳與部署（無 `scp` / `sftp` / `rsync`）

實測機器上不存在 `scp`、`sftp`、`/usr/libexec/sftp-server`、`rsync`、`curl`。請改用內建的 `base64` + `sha256sum` 搭配 `ssh -T`（先寫 `.tmp` 再 `mv`，寫 `/mnt/onboard` 時務必補 `sync`）：

**上傳單檔（WSL2 → Kobo）：**

```bash
LOCAL="./my_file"
REMOTE="/tmp/my_file"
sha256sum "$LOCAL"
{
  printf 'base64 -d > %s.tmp <<'\''__EOF__'\''\n' "$REMOTE"
  base64 "$LOCAL"
  printf '__EOF__\n'
  printf 'mv -f %s.tmp %s && sha256sum %s && sync\n' "$REMOTE" "$REMOTE" "$REMOTE"
  printf 'exit\n'
} | ssh -T -o BatchMode=yes -o ConnectTimeout=5 root@192.168.7.2
```

**下載單檔（Kobo → WSL2）：**

```bash
printf 'base64 /tmp/momoji.log\nexit\n' \
  | ssh -T -o BatchMode=yes root@192.168.7.2 \
  | base64 -d > ./momoji.log
```

---

## 3. RNDIS 網卡名稱與 `start_momoji.sh` 相容性

- 實測 RNDIS 網卡介面名稱為 **`rndis0`**（`192.168.7.2/24`，UDC `11211000.usb`）——**不是 `usb0`，也不是 `eth0`**。
- [start_momoji.sh](../momoji/scripts/start_momoji.sh)（[debug_momoji.sh](../momoji/scripts/debug_momoji.sh) 已縮為轉發至 `start_momoji.sh --debug` 的相容入口）的 `disable_wifi()` 只會關閉 `wlan0` 和 `eth0`，且不會動到 `sshd`，因此**開著 RNDIS SSH 進入 Momoji 不會斷線**。
- 另已實測 `/usr/local/Kobo/sickel-launcher.sh` **本身**雖為單行包裝（無重生迴圈），但 `/usr/share/dbus-1/services/com.kobo.watchdog.Sickel.service` 會由 **session bus**（`/bin/dbus-daemon --session`）按需啟動它（`sickel-launcher` 的 `PPid` 為 `1`）。只要 `nickel` 還活著，其 `SickelProxy::Ping()` / `ScopedSickelDisable` 就可能把剛殺掉的 `sickel` 重新拉起，並於 ~80 秒後直接呼叫 `reboot(2)`（繞過 launcher 的 `EXIT` trap）。[start_momoji.sh](../momoji/scripts/start_momoji.sh)（含 `--debug`／[debug_momoji.sh](../momoji/scripts/debug_momoji.sh)）已改為同步終止 `nickel` 與各看門狗，並在 `nickel` 死亡後緩衝並補清 `sickel` / `sickel-launcher`（詳見 [硬體 SSOT §6](hardware/kobo-clara-bw.md#6-runtime--integration-guardrails)）。

---

## 4. 除錯判讀四大誤判陷阱

1. **`load average ≈ 5.00` 是正常閒置值**
   實測系統常駐 5 條 `D` state（uninterruptible sleep）核心執行緒：`feeding_thread`、`dispatch_mdp`、`cfa_color_mappi`（×2）、`touch_boost`。不要把 `load average 5.00` 誤判成單核 CPU 滿載；請改看 `/proc/<pid>/stat` 第 14+15 欄 ticks 的差值。
2. **`CONFIG_HZ = 100`**
   CPU ticks 換算率為 **100 ticks/秒 = 100% 單核 CPU**。每 2 秒取樣時，正常閒置差值應為 `0~2`；若接近 `+200` 才是真的滿核自旋（例如異常的 `btservice`）。
3. **`panic_on_oops = 1`、`panic = 1`（1 秒硬重開）**
   實測核心設定 `CONFIG_PANIC_ON_OOPS=y` 與 `CONFIG_PANIC_TIMEOUT=1`。任何驅動 oops 都會立刻升級為 panic 並於 **1 秒後強制重開**，加上沒有 `pstore`（見 [硬體 SSOT §1](hardware/kobo-clara-bw.md#1-platform-os--filesystem)），在機器上會表現成「無遺言的瞬間硬重啟」。只有靠 SSH 即時串流到 PC 端才留得住最後幾行。
4. **切勿開啟 `/dev/watchdog` 或 `/dev/watchdog0`**
   它們對應 MTK `10007000.toprgu` 硬體看門狗（由 `[watchdogd]` PID 44 管理）。唯讀除錯時不要 `cat` / 開關這些節點，以免誤觸硬體重置。

---

## 5. Kobo 端常用工具速查（實測）

| 類別 | 可用 | 缺失（勿依賴） |
| :--- | :--- | :--- |
| 傳輸 | `base64`、`tar`、`gzip`、`nc`、`wget`、`md5sum`、`sha256sum` | `scp`、`sftp`、`sftp-server`、`rsync`、`curl` |
| 除錯／行程 | `lsof`、`top`、`free`、`timeout`、`setsid`、`nohup`、`pidof`、`killall`、`mktemp`、`stat`、`readlink` | `strace`、`gdb` |
| D-Bus | `dbus-send`、`dbus-monitor` | — |
| 日誌（BusyBox `v1.31.1.kobo`） | `/dev/kmsg`（直接阻塞讀取）、`dmesg [-c\|-n\|-s\|-r]`、`tail [-f\|-F\|-s]` | `dmesg -w` |

---

## 6. 抓「瞬間硬重啟」的三通道即時監看（`ssh -T` 正確版）

因為 `ForceCommand` 的關係，**千萬不要寫 `ssh root@192.168.7.2 'cat /dev/kmsg'`**（會卡死或空輸出）；請一律用下列 `ssh -T` 寫法（先開好三個視窗，再從 Kobo 進 Momoji 即可）。

### 視窗 1：即時核心訊息（`/dev/kmsg`，不需加 `exit`，用 Ctrl+C 結束）

**Bash / WSL2：**

```bash
printf 'cat /dev/kmsg\n' | ssh -T -o BatchMode=yes root@192.168.7.2 | tee ./kobo_kmsg.log
```

**Windows PowerShell：**

```powershell
"cat /dev/kmsg`n" | ssh -T -o BatchMode=yes root@192.168.7.2 | Tee-Object -FilePath .\kobo_kmsg.log
```

### 視窗 2：每 2 秒取樣系統與關鍵行程（抓 `btservice` 自旋／OOM／電壓異常）

**Bash / WSL2：**

```bash
ssh -T -o BatchMode=yes root@192.168.7.2 <<'EOF' | tee ./kobo_proc.log
while true; do
  up=$(awk '{print $1}' /proc/uptime)
  la=$(awk '{print $1,$2,$3}' /proc/loadavg)
  mem=$(awk '/^(MemFree|MemAvailable):/ {printf "%s%s ",$1,$2}' /proc/meminfo)
  bat=$(cat /sys/class/power_supply/bd71827_bat/capacity 2>/dev/null)
  uv=$(cat /sys/class/power_supply/bd71827_bat/voltage_now 2>/dev/null)
  line="up=${up}s la=[${la}] ${mem}bat=${bat}% uv=${uv}"
  for n in momoji mtkbtd btservice wmt_launcher sickel; do
    for d in /proc/[0-9]*; do
      [ "$(cat "$d/comm" 2>/dev/null)" = "$n" ] || continue
      p=${d#/proc/}
      tk=$(awk '{print $14+$15}' "$d/stat" 2>/dev/null)
      st=$(awk '{print $3}' "$d/stat" 2>/dev/null)
      rss=$(awk '/^VmRSS:/ {print $2}' "$d/status" 2>/dev/null)
      line="$line | $n($p,$st,tk=$tk,rss=${rss:-0}k)"
    done
  done
  echo "$line"
  sleep 2
done
EOF
```

### 視窗 3：即時追 Momoji 輸出（`tail -F` 支援啟動前先開著等重建）

**Bash / WSL2：**

```bash
printf 'tail -F /tmp/momoji.log\n' | ssh -T -o BatchMode=yes root@192.168.7.2 | tee ./kobo_momoji.log
```

**Windows PowerShell：**

```powershell
"tail -F /tmp/momoji.log`n" | ssh -T -o BatchMode=yes root@192.168.7.2 | Tee-Object -FilePath .\kobo_momoji.log
```
