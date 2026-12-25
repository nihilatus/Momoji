use super::super::sysfs::{enumerate_event_indices, read_sysfs_attribute, read_sysfs_target};
use super::super::{InputEvent, KeyboardLifecycle};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

struct ActiveKeyboardEntry {
    path: PathBuf,
    name: String,
    sysfs_target: String,
    generation: u64,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
pub(super) struct ActiveKeyboardRegistry {
    next_gen: u64,
    entries: Vec<ActiveKeyboardEntry>,
}

impl ActiveKeyboardRegistry {
    /// Returns `true` if `path` should be attached now.
    /// If `path` is already watched with the same `sysfs_target`, returns `false`.
    /// If `path` was replaced by a new kernel instance (`sysfs_target` changed),
    /// cancels and evicts the old watcher so the new one can take over immediately.
    pub(super) fn prepare_attach(&mut self, path: &Path, sysfs_target: &str) -> bool {
        if let Some(pos) = self.entries.iter().position(|e| e.path == path) {
            if self.entries[pos].sysfs_target == sysfs_target {
                return false;
            }
            let old = self.entries.remove(pos);
            old.cancel.store(true, Ordering::SeqCst);
            eprintln!(
                "[input] Replacing stale watcher on {} (gen={}, old_target={}, new_target={})",
                path.display(),
                old.generation,
                old.sysfs_target,
                sysfs_target
            );
        }
        true
    }

    pub(super) fn register(
        &mut self,
        path: PathBuf,
        name: String,
        sysfs_target: String,
        cancel: Arc<AtomicBool>,
    ) -> (u64, Option<String>) {
        self.next_gen = self.next_gen.saturating_add(1);
        let generation = self.next_gen;
        self.entries.push(ActiveKeyboardEntry {
            path,
            name,
            sysfs_target,
            generation,
            cancel,
        });
        (generation, self.primary_name())
    }

    pub(super) fn register_and_notify(
        &mut self,
        path: PathBuf,
        name: String,
        sysfs_target: String,
        cancel: Arc<AtomicBool>,
        tx: &mpsc::Sender<InputEvent>,
    ) -> u64 {
        let (generation, primary) = self.register(path, name, sysfs_target, cancel);
        let _ = tx.send(InputEvent::KeyboardLifecycleChanged {
            active_name: primary,
            lifecycle: KeyboardLifecycle::ReaderAttached,
        });
        generation
    }

    /// Removes the entry only if its generation matches, preventing a late-exiting
    /// old reader thread from clobbering a newly attached keyboard at the same path.
    pub(super) fn unregister_if_gen(
        &mut self,
        path: &Path,
        generation: u64,
    ) -> Option<Option<String>> {
        let before = self.entries.len();
        self.entries
            .retain(|e| !(e.path == path && e.generation == generation));
        if self.entries.len() != before {
            Some(self.primary_name())
        } else {
            None
        }
    }

    pub(super) fn unregister_if_gen_and_notify(
        &mut self,
        path: &Path,
        generation: u64,
        tx: &mpsc::Sender<InputEvent>,
    ) {
        if let Some(primary) = self.unregister_if_gen(path, generation) {
            let _ = tx.send(InputEvent::KeyboardLifecycleChanged {
                active_name: primary,
                lifecycle: KeyboardLifecycle::Disconnected,
            });
        }
    }

    pub(super) fn primary_name(&self) -> Option<String> {
        self.entries.first().map(|e| e.name.clone())
    }
}

#[derive(Debug, Clone)]
pub(super) struct HotplugScanPolicy {
    fallback_interval: Duration,
    initial_scan_done: bool,
    retry_open_pending: bool,
    last_scan_at: Option<Instant>,
}

impl HotplugScanPolicy {
    pub(super) fn new(fallback_interval: Duration) -> Self {
        Self {
            fallback_interval,
            initial_scan_done: false,
            retry_open_pending: false,
            last_scan_at: None,
        }
    }

    pub(super) fn should_scan(
        &self,
        topology_changed: bool,
        reader_exited: bool,
        now: Instant,
    ) -> bool {
        if !self.initial_scan_done || topology_changed || self.retry_open_pending || reader_exited {
            return true;
        }
        self.last_scan_at
            .map(|last| now.saturating_duration_since(last) >= self.fallback_interval)
            .unwrap_or(true)
    }

    pub(super) fn record_scan(&mut self, scanned_at: Instant, open_failed: bool) {
        self.initial_scan_done = true;
        self.retry_open_pending = open_failed;
        self.last_scan_at = Some(scanned_at);
    }
}

pub(super) fn diff_sysfs_snapshot<F>(
    logged_sysfs: &mut HashMap<usize, String>,
    current_events: &[(usize, Option<String>)],
    mut on_appeared: F,
) -> bool
where
    F: FnMut(usize, &str),
{
    let mut topology_changed = false;
    for &(idx, ref maybe_target) in current_events {
        match maybe_target {
            Some(target) => {
                let changed = logged_sysfs
                    .get(&idx)
                    .map(|prev| prev != target)
                    .unwrap_or(true);
                if changed {
                    topology_changed = true;
                    on_appeared(idx, target);
                    logged_sysfs.insert(idx, target.clone());
                }
            }
            None => {
                if let Some(prev_target) = logged_sysfs.remove(&idx) {
                    topology_changed = true;
                    eprintln!("[input] Sysfs event{} vanished (was {})", idx, prev_target);
                }
            }
        }
    }
    let vanished = logged_sysfs
        .keys()
        .copied()
        .filter(|idx| !current_events.iter().any(|(cur_idx, _)| cur_idx == idx))
        .collect::<Vec<_>>();
    for idx in vanished {
        if let Some(prev_target) = logged_sysfs.remove(&idx) {
            topology_changed = true;
            eprintln!("[input] Sysfs event{} vanished (was {})", idx, prev_target);
        }
    }
    topology_changed
}

pub(super) fn log_sysfs_changes(logged_sysfs: &mut HashMap<usize, String>) -> bool {
    let current_events = enumerate_event_indices(Path::new("/sys"))
        .into_iter()
        .map(|idx| (idx, read_sysfs_target(idx)))
        .collect::<Vec<_>>();
    diff_sysfs_snapshot(logged_sysfs, &current_events, |idx, target| {
        let name = read_sysfs_attribute(Path::new(&format!(
            "/sys/class/input/event{}/device/name",
            idx
        )))
        .unwrap_or_else(|| "?".to_string());
        let is_uhid = target.contains("uhid");
        let dev_exists = Path::new(&format!("/dev/input/event{}", idx)).exists();
        eprintln!(
            "[input] Sysfs event{} appeared: name=\"{}\" uhid={} dev_exists={} target={}",
            idx, name, is_uhid as u8, dev_exists as u8, target
        );
    })
}
