# 2026-12-21 `/sys/power/state-extended` Read-Only Check

> Context: Three read-only root-shell commands on device; no writes or suspend performed. Confirms presence of the NTX vendor suspend-flag sysfs node and kernel handlers.
> Device/FW: Kobo Clara BW N365, FW 4.46.23852 (firmware not printed in output).
> Scope: `/sys/power/state-extended` existence, mode, current value, and `/proc/kallsyms` entries for `state_extended_store`/`state_extended_show`.
> Authority: [Hardware SSOT](../kobo-clara-bw.md); this file keeps raw evidence only.
> Cleaning: Verbatim output; no MACs, keys, or private data. Follow-up note: the sleep/wake `dmesg` check that was pending when this snapshot was taken was subsequently captured in [crash-repro sleep-cycle](2026-12-21_debug-momoji_crash-repro-sleep-cycle.md).

## Raw transcript

```text
[root@kobo ~]# ls -l /sys/power/state-extended
-rw-r--r--    1 root     root          4096 Dec 21 12:44 /sys/power/state-extended
[root@kobo ~]# cat /sys/power/state-extended
0
[root@kobo ~]# grep state_extended /proc/kallsyms
c01889c4 t state_extended_store
c0188c70 t state_extended_show
```

## Summary

- `/sys/power/state-extended` exists with mode `-rw-r--r-- root:root` and reads `0` while awake.
- `/proc/kallsyms` lists both `state_extended_store` and `state_extended_show`.
- Subsequent capture: [crash-repro sleep-cycle](2026-12-21_debug-momoji_crash-repro-sleep-cycle.md) confirms `cyttsp5` consumes the flag (`gSleep_Mode_Suspend:1` on resume). Other MT8110 consumers remain unverified.
