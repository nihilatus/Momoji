use super::format::crc32_ieee;
use super::storage::sync_file_data;
use super::{wal_dir_path, WAL_DATA_OFFSET};
use crate::sys_util::sync_dir;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::Instant;

/// On-device WAL storage benchmark for `--probe-wal` (Kobo SSH safe:
/// writes only under `<drafts_dir>/.wal/.probe_tmp`, always removes
/// that directory afterwards, never touches real drafts). All output
/// goes through `eprintln!("[wal-probe] ...")`.
pub fn run_wal_io_probe(drafts_dir: &Path) -> io::Result<()> {
    let wal_root = wal_dir_path(drafts_dir);
    let probe_dir = wal_root.join(".probe_tmp");
    let result = run_wal_io_probe_inner(&wal_root, &probe_dir);
    let _ = fs::remove_dir_all(&probe_dir);
    if wal_root.is_dir() {
        let _ = sync_dir(&wal_root);
    }
    match &result {
        Ok(()) => eprintln!("[wal-probe] probe finished"),
        Err(err) => eprintln!("[wal-probe] probe FAILED: {}", err),
    }
    result
}

fn probe_stats_ms(durations: &[std::time::Duration]) -> (f64, f64, f64) {
    if durations.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let mut min = f64::MAX;
    let mut max = 0.0f64;
    let mut total = 0.0f64;
    for duration in durations {
        let ms = duration.as_secs_f64() * 1000.0;
        min = min.min(ms);
        max = max.max(ms);
        total += ms;
    }
    (min, total / durations.len() as f64, max)
}

fn run_wal_io_probe_inner(wal_root: &Path, probe_dir: &Path) -> io::Result<()> {
    fs::create_dir_all(wal_root)?;
    fs::create_dir_all(probe_dir)?;
    let _ = sync_dir(wal_root);
    let slab_path = probe_dir.join("probe.wal");

    // 1. Create a fully-allocated 128 KiB slab + sync_all + sync_dir.
    let slab_capacity: usize = 128 * 1024;
    let started = Instant::now();
    {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&slab_path)?;
        let zero_chunk = [0u8; 16 * 1024];
        let mut remaining = slab_capacity;
        while remaining > 0 {
            let n = remaining.min(zero_chunk.len());
            file.write_all(&zero_chunk[..n])?;
            remaining -= n;
        }
        file.sync_all()?;
    }
    sync_dir(probe_dir)?;
    eprintln!(
        "[wal-probe] slab create 128KiB + sync_all + sync_dir: {:.3} ms",
        started.elapsed().as_secs_f64() * 1000.0
    );

    let mut file = OpenOptions::new().read(true).write(true).open(&slab_path)?;

    // 2. Ten 1 KiB in-place overwrites + fdatasync (with degradation
    // detection on the first call), then read back and verify.
    let mut sync_data_durations: Vec<std::time::Duration> = Vec::new();
    let mut sync_data_native: Option<bool> = None;
    let mut last_pattern = [0u8; 1024];
    for i in 0..10u8 {
        last_pattern = [i; 1024];
        let started = Instant::now();
        file.seek(SeekFrom::Start(WAL_DATA_OFFSET))?;
        file.write_all(&last_pattern)?;
        if sync_data_native.is_none() {
            match file.sync_data() {
                Ok(()) => sync_data_native = Some(true),
                Err(err)
                    if err.kind() == io::ErrorKind::InvalidInput
                        || err.kind() == io::ErrorKind::Unsupported =>
                {
                    sync_data_native = Some(false);
                    file.sync_all()?;
                }
                Err(err) => return Err(err),
            }
        } else {
            sync_file_data(&file)?;
        }
        sync_data_durations.push(started.elapsed());
    }
    let (d_min, d_avg, d_max) = probe_stats_ms(&sync_data_durations);
    eprintln!(
        "[wal-probe] 10x 1KiB slab overwrite + sync_data: min {:.3} ms / avg {:.3} ms / max {:.3} ms (sync_data native: {})",
        d_min,
        d_avg,
        d_max,
        if sync_data_native.unwrap_or(false) {
            "yes"
        } else {
            "no (degraded to sync_all)"
        }
    );
    file.seek(SeekFrom::Start(WAL_DATA_OFFSET))?;
    let mut read_back = [0u8; 1024];
    file.read_exact(&mut read_back)?;
    let content_ok = read_back == last_pattern;
    let crc_ok = crc32_ieee(&read_back) == crc32_ieee(&last_pattern);
    eprintln!(
        "[wal-probe] readback verify: content {} / crc32 {}",
        if content_ok { "OK" } else { "MISMATCH" },
        if crc_ok { "OK" } else { "MISMATCH" }
    );
    if !content_ok || !crc_ok {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("readback verify failed: content_ok={content_ok}, crc_ok={crc_ok}"),
        ));
    }

    // 3. Ten 1 KiB in-place overwrites + sync_all for contrast.
    let mut sync_all_durations: Vec<std::time::Duration> = Vec::new();
    for i in 0..10u8 {
        let pattern = [100u8.wrapping_add(i); 1024];
        let started = Instant::now();
        file.seek(SeekFrom::Start(2048))?;
        file.write_all(&pattern)?;
        file.sync_all()?;
        sync_all_durations.push(started.elapsed());
    }
    let (a_min, a_avg, a_max) = probe_stats_ms(&sync_all_durations);
    eprintln!(
        "[wal-probe] 10x 1KiB slab overwrite + sync_all:  min {:.3} ms / avg {:.3} ms / max {:.3} ms",
        a_min, a_avg, a_max
    );
    drop(file);

    // 4. Three 1 MiB whole-file atomic rewrites (staging + sync_all +
    // rename + sync_dir) as the compaction baseline.
    let atomic_data: Vec<u8> = (0..1024 * 1024).map(|i| (i % 251) as u8).collect();
    let atomic_target = probe_dir.join("atomic.bin");
    let atomic_staging = crate::sys_util::append_path_suffix(&atomic_target, ".tmp.save");
    let mut atomic_durations: Vec<std::time::Duration> = Vec::new();
    for _ in 0..3 {
        let started = Instant::now();
        {
            let mut staging = File::create(&atomic_staging)?;
            staging.write_all(&atomic_data)?;
            staging.sync_all()?;
        }
        fs::rename(&atomic_staging, &atomic_target)?;
        sync_dir(probe_dir)?;
        atomic_durations.push(started.elapsed());
    }
    let (_t_min, t_avg, _t_max) = probe_stats_ms(&atomic_durations);
    let speedup = if d_avg > 0.0 { t_avg / d_avg } else { 0.0 };
    eprintln!(
        "[wal-probe] 3x 1MiB atomic rewrite avg {:.3} ms; estimated write amplification atomic-vs-slab-sync_data = {:.0}x bytes, latency speedup ~{:.1}x",
        t_avg,
        (atomic_data.len() as f64) / 1024.0,
        speedup
    );
    Ok(())
}
