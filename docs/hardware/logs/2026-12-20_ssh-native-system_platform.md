# 2026-12-20 Native System SSH Platform Snapshot

> Context: Stock system (Nickel) running; captured over SSH.
> Device/FW: Kobo Clara BW N365, FW 4.46.23852 (`.kobo/version` is printed at the end of the transcript; device serial redacted as `N365-REDACTED`).
> Scope: Kernel, CPU topology, memory, mounts, and SSH startup context.
> Authority: [Hardware SSOT](../kobo-clara-bw.md); this file keeps raw evidence only.

## Raw transcript

```text
[root@kobo ~]# uname -a
Linux kobo 4.9.77 #1 SMP PREEMPT e5649aba8-20251107T154948-B1107155140 armv7l GNU/Linux
[root@kobo ~]# grep -E 'model name|Hardware|Features' /proc/cpuinfo | head -n 6
model name      : ARMv7 Processor rev 4 (v7l)
Features        : half thumb fastmult vfp edsp neon vfpv3 tls vfpv4 idiva idivt vfpd32 lpae evtstrm aes pmull sha1 sha2 crc32
Hardware        : MediaTek MT8110 board

[root@kobo ~]# grep processor /proc/cpuinfo
processor       : 0
[root@kobo ~]# head -n 2 /sys/devices/system/cpu/online /sys/devices/system/cpu/offline /sys/devices/system/cpu/present
==> /sys/devices/system/cpu/online <==
0

==> /sys/devices/system/cpu/offline <==

==> /sys/devices/system/cpu/present <==
0
[root@kobo ~]# grep -E 'MemTotal|MemAvailable|SwapTotal' /proc/meminfo
MemTotal:         448932 kB
MemAvailable:     314136 kB
SwapTotal:             0 kB
[root@kobo ~]# df -h / /mnt/onboard /tmp /var/lib /var/log /var/run
Filesystem                Size      Used Available Use% Mounted on
/dev/root               975.9M    243.1M    716.8M  25% /
/dev/mmcblk0p12          12.5G    280.7M     12.2G   2% /mnt/onboard
none                    219.2M         0    219.2M   0% /tmp
none                     16.0K      4.0K     12.0K  25% /var/lib
none                     16.0K         0     16.0K   0% /var/log
none                    128.0K     28.0K    100.0K  22% /var/run
[root@kobo ~]# mount | grep -E ' on (/|/mnt/onboard|/sys/kernel/debug) '
/dev/root on / type ext4 (rw,noatime,nodiratime,data=ordered)
none on /sys/kernel/debug type debugfs (rw,relatime)
/dev/mmcblk0p12 on /mnt/onboard type vfat (rw,noatime,nodiratime,fmask=0022,dmask=0022,codepage=437,iocharset=iso8859-1,shortname=mixed,utf8,errors=remount-ro)
[root@kobo ~]# ls -la /etc/init.d/ssh /mnt/onboard/.kobo/ssh-enabled
-rwxr-xr-x    1 root     root          1268 Apr 12  2025 /etc/init.d/ssh
-rwxr-xr-x    1 root     root           105 Dec  9 07:17 /mnt/onboard/.kobo/ssh-enabled

[root@kobo ~]# cat /proc/cpuinfo
processor       : 0
Processor       : ARMv7 Processor rev 4 (v7l)
model name      : ARMv7 Processor rev 4 (v7l)
BogoMIPS        : 15.60
Features        : half thumb fastmult vfp edsp neon vfpv3 tls vfpv4 idiva idivt vfpd32 lpae evtstrm aes pmull sha1 sha2 crc32
CPU implementer : 0x41
CPU architecture: 7
CPU variant     : 0x0
CPU part        : 0xd03
CPU revision    : 4

Hardware        : MediaTek MT8110 board
Revision        : 0000
Serial          : 1234567890ABCDEF
[root@kobo ~]# tr '\0' '\n' < /proc/device-tree/compatible; echo
mediatek,mt8110
mediatek,mt8512

[root@kobo ~]# tr '\0' '\n' < /proc/device-tree/model 2>/dev/null; echo
MediaTek MT8110 board

[root@kobo ~]# mount
/dev/root on / type ext4 (rw,noatime,nodiratime,data=ordered)
devtmpfs on /dev type devtmpfs (rw,relatime,size=223952k,nr_inodes=55988,mode=755)
none on /proc type proc (rw,relatime)
none on /tmp type tmpfs (rw,relatime)
none on /dev type tmpfs (rw,relatime)
none on /var/lib type tmpfs (rw,relatime,size=16k)
none on /var/log type tmpfs (rw,relatime,size=16k)
none on /var/run type tmpfs (rw,relatime,size=128k)
none on /sys type sysfs (rw,relatime)
none on /sys/kernel/config type configfs (rw,relatime)
none on /sys/kernel/debug type debugfs (rw,relatime)
/dev/mmcblk0p8 on /data/init_bin type ext4 (ro,relatime,data=ordered)
/dev/mmcblk0p12 on /mnt/onboard type vfat (rw,noatime,nodiratime,fmask=0022,dmask=0022,codepage=437,iocharset=iso8859-1,shortname=mixed,utf8,errors=remount-ro)
none on /dev/pts type devpts (rw,relatime,mode=622,ptmxmode=000)
[root@kobo ~]# cat /etc/init.d/ssh
#!/bin/sh

ONBOARD_PARTITION=$1
SSH_ENABLED_FILE=/mnt/onboard/.kobo/ssh-enabled
SSH_DISABLED_FILE=/mnt/onboard/.kobo/ssh-disabled
PASS_SET=/.login_pass_set

if [ -e ${SSH_ENABLED_FILE} ]; then
        echo "Starting sshd"
else
        if [ ! -e ${SSH_DISABLED_FILE} ]; then
                touch ${SSH_DISABLED_FILE}
                echo "To enable ssh:" >> ${SSH_DISABLED_FILE}
                echo "- Rename this file to ssh-enabled" >> ${SSH_DISABLED_FILE}
                echo "- Reboot the device" >> ${SSH_DISABLED_FILE}
                echo "- Connect via: ssh root@<device_ip>" >> ${SSH_DISABLED_FILE}
        fi
        if [ -f ${PASS_SET} ]; then
                rm ${PASS_SET}
        fi
        echo "NOT starting sshd (disabled)"
        exit 0
fi

if [ ! -d /var/empty ]; then
        mkdir -p /var/empty
        chmod 755 /var/empty                                                                                            
fi
[ ! -d /dev/pts ] && mkdir -p /dev/pts
/bin/mount -t devpts none /dev/pts -o mode=0622
if ! grep '^sshd:' /etc/group > /dev/null 2>&1; then
        addgroup --gid 999 sshd
fi

ROOT_PASS_EXISTS=`grep '^root:' /etc/passwd | awk -F: '{print $2}'`
if [ ! -f "${PASS_SET}" ] && [ ! -z "${ROOT_PASS_EXISTS}" ]; then
        passwd -d root >/dev/null 2>&1
fi

/usr/sbin/sshd
[root@kobo ~]# sed 's/^\(....\)[^,]*/\1-REDACTED/' /mnt/onboard/.kobo/version; echo
N365-REDACTED,4.9.77,4.46.23852,4.9.77,4.9.77,00000000-0000-0000-0000-000000000391
[root@kobo ~]#
```
