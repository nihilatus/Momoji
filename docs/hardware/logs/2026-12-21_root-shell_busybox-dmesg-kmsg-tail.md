# 2026-12-21 BusyBox `dmesg`, `/dev/kmsg`, and `tail` Capabilities Check

> Context: Read-only root-shell check over SSH to verify live kernel-log and file-tailing options for RNDIS debugging.
> Device/FW: Kobo Clara BW N365, FW 4.46.23852 (firmware not printed in output).
> Scope: BusyBox version (`v1.31.1.kobo`), `dmesg --help` flags, `/dev/kmsg` character device node, and `tail --help` flags.
> Authority: [Hardware SSOT](../kobo-clara-bw.md); this file keeps raw evidence only.
> Cleaning: Verbatim output; no MACs, keys, or private data.

## Raw transcript

```text
[root@kobo ~]# dmesg --help 2>&1
BusyBox v1.31.1.kobo (2020-04-22 11:41:43 EDT) multi-call binary.

Usage: dmesg [-c] [-n LEVEL] [-s SIZE]

Print or control the kernel ring buffer

        -c              Clear ring buffer after printing
        -n LEVEL        Set console logging level
        -s SIZE         Buffer size
        -r              Print raw message buffer
[root@kobo ~]# ls -l /dev/kmsg
crw-rw----    1 root     root        1,  11 May 15  2025 /dev/kmsg
[root@kobo ~]# tail --help 2>&1
BusyBox v1.31.1.kobo (2020-04-22 11:41:43 EDT) multi-call binary.

Usage: tail [OPTIONS] [FILE]...

Print last 10 lines of each FILE (or stdin) to stdout.
With more than one FILE, precede each with a filename header.

        -f              Print data as file grows
        -c [+]N[kbm]    Print last N bytes
        -n N[kbm]       Print last N lines
        -n +N[kbm]      Start on Nth line and print the rest
        -q              Never print headers
        -s SECONDS      Wait SECONDS between reads with -f
        -v              Always print headers
        -F              Same as -f, but keep retrying

N may be suffixed by k (x1024), b (x512), or m (x1024^2).
[root@kobo ~]#
```

## Summary

- BusyBox `v1.31.1.kobo (2020-04-22 11:41:43 EDT)`.
- `dmesg` supports `-c`, `-n`, `-s`, `-r` only (no `-w` follow mode).
- `/dev/kmsg` exists (`crw-rw---- 1 root root 1, 11`), enabling blocking live kernel-log streaming without clearing the ring buffer.
- `tail` supports `-f`, `-F` (retry across file recreation), and `-s SECONDS`.
