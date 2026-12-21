# 2026-12-21 `pstore` Availability Check

> Context: Read-only root-shell check after `debug_momoji.sh` logged `(no pstore)` on two consecutive runs (see [crash-repro sleep-cycle](2026-12-21_debug-momoji_crash-repro-sleep-cycle.md)).
> Device/FW: Kobo Clara BW N365, FW 4.46.23852 (firmware not printed in output).
> Scope: `/sys/fs/pstore` existence, `/proc/mounts` pstore entries, and `/proc/config.gz` `CONFIG_PSTORE`/`RAMOOPS` settings.
> Authority: [Hardware SSOT](../kobo-clara-bw.md); this file keeps raw evidence only.
> Cleaning: Verbatim output; no MACs, keys, or private data.

## Raw transcript

```text
[root@kobo ~]# ls -ld /sys/fs/pstore; grep -i pstore /proc/mounts
ls: /sys/fs/pstore: No such file or directory
[root@kobo ~]# zcat /proc/config.gz | grep -E 'PSTORE|RAMOOPS'
# CONFIG_PSTORE is not set
[root@kobo ~]#
```

## Summary

- `/sys/fs/pstore` does not exist (`No such file or directory`), and no pstore filesystem is mounted.
- `/proc/config.gz` shows `# CONFIG_PSTORE is not set` (no `RAMOOPS` lines).
- Matches `(no pstore)` in the black-box logs: post-reboot kernel crash logs cannot be recovered via `pstore`.
