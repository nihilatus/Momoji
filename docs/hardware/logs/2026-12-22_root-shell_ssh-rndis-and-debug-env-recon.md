# 2026-12-22 RNDIS SSH and Live Debugging Environment Recon

> Context: Read-only SSH reconnaissance from WSL2 over USB RNDIS (`192.168.7.2`) using `ssh -T` stdin piping after discovering that `ssh -n ... 'cmd'` exited 0 with empty output.
> Device/FW: Kobo Clara BW N365, FW 4.46.23852 (firmware not printed in output).
> Scope: `sshd` `ForceCommand` (`initial_ssh_setup.sh`), `rndis0` interface and `UDC` binding, 5 idle `D`-state kernel threads behind `load average ~5`, `CONFIG_HZ=100`, `CONFIG_PANIC_ON_OOPS=1` / `CONFIG_PANIC_TIMEOUT=1`, `watchdog0` (`10007000.toprgu`), `sickel-launcher.sh`, deploy/debug CLI availability matrix, `/dev/kmsg` read check, and `df -h`.
> Authority: [Hardware SSOT](../kobo-clara-bw.md); operational guide in [rndis-ssh-debugging.md](../../rndis-ssh-debugging.md).
> Cleaning: Verbatim output; `authorized_keys` checked for option prefix/key type only (`plain-key:ssh-rsa`), no key material, passwords, or MAC addresses printed.

## Raw transcript

### Batch 1 — Environment, `sshd_config`, `rndis0`, `D`-state threads, kernel config, tools

```text
=== 1. SSHD & SHELL ===
lrwxrwxrwx    1 root     root             7 Dec  8 23:17 /bin/sh -> busybox
-rwxr-xr-x    1 root     root       9815160 Feb  5  2025 /usr/sbin/sshd
/etc/ssh/sshd_config:AuthorizedKeysFile	.ssh/authorized_keys
/etc/ssh/sshd_config:ChallengeResponseAuthentication no
/etc/ssh/sshd_config:Compression no
/etc/ssh/sshd_config:ClientAliveInterval 15
/etc/ssh/sshd_config:ClientAliveCountMax 4
/etc/ssh/sshd_config:Subsystem	sftp	/usr/libexec/sftp-server
/etc/ssh/sshd_config:Match User root
/etc/ssh/sshd_config:	ForceCommand /etc/ssh/initial_ssh_setup.sh
/etc/ssh/sshd_config:PermitRootLogin yes
/etc/ssh/sshd_config:PermitEmptyPasswords yes
plain-key:ssh-rsa
  349 root      0:00 sshd: /usr/sbin/sshd [listener] 0 of 10-100 startups
 2291 root      0:00 sshd: root@notty
=== 2. RNDIS IFACE & UDC ===
11211000.usb
rndis012: rndis0    inet 192.168.7.2/24 scope global rndis0\       valid_lft forever preferred_lft forever
=== 3. D-STATE THREADS (LOAD AVG ~5) ===
112 (feeding_thread) state=D
119 (dispatch_mdp) state=D
121 (cfa_color_mappi) state=D
122 (cfa_color_mappi) state=D
141 (touch_boost) state=D
=== 4. WATCHDOG & CONFIG_HZ ===
crw-rw----    1 root     root       10, 130 May 15  2025 /dev/watchdog
crw-rw----    1 root     root      248,   0 May 15  2025 /dev/watchdog0

/sys/class/watchdog/:
total 0
drwxr-xr-x    2 root     root             0 Dec 21 23:37 .
drwxr-xr-x   60 root     root             0 Dec 21 23:37 ..
lrwxrwxrwx    1 root     root             0 Dec 21 23:37 watchdog0 -> ../../devices/platform/10007000.toprgu/watchdog/watchdog0
CONFIG_PREEMPT_RCU=y
CONFIG_PREEMPT=y
CONFIG_PREEMPT_COUNT=y
CONFIG_HZ_FIXED=0
CONFIG_HZ_100=y
CONFIG_HZ=100
CONFIG_WATCHDOG=y
CONFIG_WATCHDOG_CORE=y
CONFIG_PANIC_ON_OOPS=y
CONFIG_PANIC_ON_OOPS_VALUE=1
CONFIG_PANIC_TIMEOUT=1
1
1
cat: can't open '/proc/sys/kernel/hung_task_timeout_secs': No such file or directory
=== 5. SICKEL LAUNCHER ===
#!/bin/sh
LD_LIBRARY_PATH=/usr/local/Kobo /usr/local/Kobo/sickel -platform kobo:noscreen $@
=== 6. DEPLOY & DEBUG TOOLS ===
scp          MISSING
sftp         MISSING
sftp-server  MISSING
rsync        MISSING
strace       MISSING
lsof         /usr/bin/lsof
gdb          MISSING
top          /usr/bin/top
free         /usr/bin/free
timeout      /usr/bin/timeout
setsid       /usr/bin/setsid
nohup        /usr/bin/nohup
pidof        /bin/pidof
killall      /usr/bin/killall
mktemp       /usr/bin/mktemp
base64       /usr/bin/base64
gzip         /usr/bin/gzip
tar          /usr/bin/tar
md5sum       /usr/bin/md5sum
sha256sum    /usr/bin/sha256sum
stat         /usr/bin/stat
readlink     /usr/bin/readlink
nc           /usr/bin/nc
wget         /usr/bin/wget
curl         MISSING
dbus-send    /bin/dbus-send
dbus-monitor /bin/dbus-monitor
=== 7. KMSG & MOUNTS ===
6,2987,40764584,-;.(0)[1026:main_thread][wlan][1026]cnmDumpStaRec:(SW4 INFO) [31][0],[32][0],[33][0],[34][0/0],[35][0:0:0:0],[36][0/0],[37][0],[38][0/0],[39][0xff][0xff]
6,2988,40764589,-;.(0)[1026:main_thread][wlan][1026]cnmDumpStaRec:(SW4 INFO) ============= DUMP END ===========
6,2989,40764605,-;.(0)[1026:main_thread][wlan][1026]aisIndicationOfMediaStateToHost:(AIS INFO) [0] Current state: 7, connection state indicated: 1
Filesystem                Size      Used Available Use% Mounted on
/dev/root               975.9M    243.2M    716.7M  25% /
none                    219.2M         0    219.2M   0% /tmp
/dev/mmcblk0p12          12.5G    280.4M     12.2G   2% /mnt/onboard
none                     16.0K         0     16.0K   0% /var/log
none                     16.0K      4.0K     12.0K  25% /var/lib
none                    128.0K     24.0K    104.0K  19% /var/run
```

### Batch 2 — `initial_ssh_setup.sh`, missing `scp`/`sftp-server`, `watchdog0` sysfs

```text
=== initial_ssh_setup.sh ===
source /etc/profile

PASS_SET=/.login_pass_set
if [ ! -f "${PASS_SET}" ]; then
        echo "Welcome, please set your password"

        while
		passwd
                if [ $? -eq 0 ]; then
                        touch ${PASS_SET}
                        break
                fi
                [ $? -eq 0 ]
        do :; done
fi

exec /bin/sh
=== sftp-server & scp check ===
ls: /usr/libexec/sftp-server: No such file or directory
ls: /usr/bin/scp: No such file or directory
ls: /usr/local/bin/scp: No such file or directory
=== watchdog0 sysfs ===
dev: 248:0
uevent: MAJOR=248
MINOR=0
DEVNAME=watchdog0
=== watchdogd proc & open fds ===
total 0
dr-x------    2 root     root             0 Dec 22 00:55 .
dr-xr-xr-x    9 root     root             0 Dec 21 23:37 ..
   44 root      0:00 [watchdogd]
  110 root      0:00 [mdp_wdt_wq]
```

## Summary

- **`sshd` `ForceCommand` trap:** `/etc/ssh/sshd_config` sets `ForceCommand /etc/ssh/initial_ssh_setup.sh` for `Match User root`, ending in `exec /bin/sh` (ignoring `$SSH_ORIGINAL_COMMAND`). Passing a command argument to `ssh` either hangs waiting for stdin or exits `0` silently with `-n`; non-interactive commands must pipe into `ssh -T` stdin ending with `exit`.
- **`ClientAliveInterval 15` × `ClientAliveCountMax 4` (60 s):** SSH connections drop after ~60 s in deep `mem` suspend.
- **No `scp` / `sftp` / `sftp-server` / `rsync` / `curl` / `strace` / `gdb`:** Use `ssh -T` with `base64`, `tar`/`gzip`, and `sha256sum`/`md5sum` for transfers.
- **RNDIS interface name is `rndis0`** (`192.168.7.2/24`, UDC `11211000.usb`) — neither `usb0` nor `eth0`, so `start_momoji.sh`'s `disable_wifi()` leaves it up.
- **`load average ≈ 5.00` is idle baseline:** 5 kernel threads (`feeding_thread`, `dispatch_mdp`, 2×`cfa_color_mappi`, `touch_boost`) sit permanently in `D` state.
- **`CONFIG_HZ=100`:** 100 CPU ticks/s = 100% single-core utilization.
- **`CONFIG_PANIC_ON_OOPS=1` & `CONFIG_PANIC_TIMEOUT=1`:** any kernel oops triggers an immediate panic and hard reboot 1 s later (with no `pstore`).
- **`/dev/watchdog` / `/dev/watchdog0`** map to `10007000.toprgu` (`[watchdogd]` PID 44); do not open during read-only debugging.
- **`sickel-launcher.sh`** is a single-line wrapper with no respawn loop.
- **`/dev/kmsg`** is directly readable (`head -n 3 /dev/kmsg` succeeded).
