use momoji::app::{ExitReason, RefreshMode, WriterApp};
use momoji::bluetooth::mtk::MtkBluedroidBackend;
use momoji::bluetooth::{BluetoothService, BtCommand, SuspendAck};
use momoji::config::AppConfig;
use momoji::display::{EinkDisplay, Waveform};
use momoji::hardware::{self, KoboHardware};
use momoji::ime::{
    EmptyKkcDictionary, JapaneseImeController, KkcDictionary, MozcMmapDictionary,
    UserDictionaryStore, ViterbiKkcEngine,
};
use momoji::input::{
    find_existing_keyboard, print_input_probe_report, spawn_input_watchers, InputEvent,
};
use momoji::render::SwashFontEngine;
use momoji::sys_util;
use momoji::writer::DraftRepository;
use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

const DEFAULT_BASE_DIR: &str = "/mnt/onboard/.adds/momoji";
const BATTERY_POLL_INTERVAL: Duration = Duration::from_secs(30);
const SOFT_SLEEP_RETRY_SECS: &[u64] = &[15, 30, 60];
const SOFT_SLEEP_BATTERY_CHECK_INTERVAL: Duration = Duration::from_secs(30);
const WAKE_COOLDOWN: Duration = Duration::from_millis(1200);
const BT_SUSPEND_ACK_TIMEOUT: Duration = Duration::from_secs(4);
const BT_SUSPEND_POWER_OFF_ACK_TIMEOUT: Duration = Duration::from_secs(6);
static TERMINATION_REQUESTED: AtomicBool = AtomicBool::new(false);

fn bt_suspend_ack_timeout() -> Duration {
    if sys_util::env_flag_enabled("MOMOJI_BT_POWER_OFF_ON_SUSPEND") {
        BT_SUSPEND_POWER_OFF_ACK_TIMEOUT
    } else {
        BT_SUSPEND_ACK_TIMEOUT
    }
}

fn trim_tmp_log_if_needed(path: &Path, max_bytes: u64, keep_lines: usize) -> std::io::Result<()> {
    if std::fs::metadata(path)?.len() <= max_bytes {
        return Ok(());
    }

    // Work on raw bytes: a single non-UTF-8 byte in the log must not
    // permanently prevent truncation. Keep the last `keep_lines`
    // `split_inclusive('\n')` lines, i.e. start just after the
    // (keep_lines + trailing_newline)-th `\n` counting from the end.
    let bytes = std::fs::read(path)?;
    if keep_lines == 0 {
        return std::fs::write(path, &[] as &[u8]);
    }
    let needed = keep_lines.saturating_add(usize::from(bytes.last() == Some(&b'\n')));
    let mut seen = 0usize;
    let mut start = 0usize;
    for idx in (0..bytes.len()).rev() {
        if bytes[idx] == b'\n' {
            seen += 1;
            if seen == needed {
                start = idx + 1;
                break;
            }
        }
    }
    std::fs::write(path, &bytes[start..])
}

extern "C" fn request_termination(_: libc::c_int) {
    TERMINATION_REQUESTED.store(true, Ordering::Relaxed);
}

fn resolve_base_dir() -> PathBuf {
    env::var("MOMOJI_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_BASE_DIR))
}

fn load_dictionary(ime_dir: &Path) -> Box<dyn KkcDictionary + Send + Sync> {
    let dict_path = ime_dir.join("momoji_mozc.bin");
    let conn_path = ime_dir.join("momoji_conn.bin");
    match MozcMmapDictionary::open(&dict_path, &conn_path) {
        Ok(dict) => {
            eprintln!(
                "[ime] mmap-loaded Mozc dictionary ({} POS entries)",
                dict.pos_count()
            );
            Box::new(dict)
        }
        Err(e) => {
            eprintln!(
                "[ime] Warning: could not load Mozc dictionary from {:?}: {} (running with empty system dict)",
                ime_dir, e
            );
            Box::new(EmptyKkcDictionary)
        }
    }
}

/// Handles a single input event while holding in soft sleep.
/// Tracks keyboard attach/detach without issuing BT/UI side effects and returns
/// `true` when the power key requests waking up.
fn handle_soft_sleep_input_event(
    active_keyboard_name: &mut Option<String>,
    ev: InputEvent,
) -> bool {
    match ev {
        InputEvent::PowerKey => true,
        InputEvent::KeyboardLifecycleChanged { active_name, .. } => {
            *active_keyboard_name = active_name;
            false
        }
        InputEvent::TouchTap { .. } | InputEvent::KeyStroke(_) => false,
    }
}

fn run_sleep_cycle(
    app: &mut WriterApp,
    fb: &EinkDisplay,
    hw: &mut KoboHardware,
    input_rx: &mpsc::Receiver<InputEvent>,
    running: &AtomicBool,
) -> Instant {
    eprintln!("[sleep] Entering Momoji sleep...");
    if sys_util::env_flag_enabled("MOMOJI_MANAGED_LAUNCHER") {
        if let Err(e) = trim_tmp_log_if_needed(Path::new("/tmp/momoji.log"), 2 * 1024 * 1024, 1000)
        {
            eprintln!("[sleep] Could not trim /tmp/momoji.log: {}", e);
        }
    }
    let sleep_flush = app.flush_and_save_draft_result(false);
    if !sleep_flush.manuscript_saved() {
        eprintln!(
            "[sleep] Manuscript flush failed ({:?}); aborting suspend to protect unsaved data",
            sleep_flush.manuscript
        );
        app.set_notice("保存失敗のため休眠を中止しました");
        app.render_and_flush(fb, RefreshMode::QualityGc16);
        return Instant::now() + WAKE_COOLDOWN;
    }
    let saved_fl = hw.suspend_frontlight();
    app.invalidate_display_state();
    let sleep_pixels = app.render_sleep_screen();
    if sleep_pixels.len() == (fb.width as usize) * (fb.height as usize) {
        if let Err(error) = fb.draw_gray(
            &sleep_pixels,
            fb.width,
            fb.height,
            0,
            0,
            Waveform::Gc16,
            true,
        ) {
            eprintln!("[sleep] Status screen update failed: {}", error);
        }
    } else {
        eprintln!(
            "[sleep] Status screen pixel length mismatch: expected {}, got {}",
            (fb.width as usize) * (fb.height as usize),
            sleep_pixels.len()
        );
    }
    if let Err(error) = fb.wait_for_complete() {
        eprintln!("[sleep] Display update did not complete cleanly: {}", error);
    }

    // Synchronously stop BT discovery / cancel any in-flight D-Bus ops before suspending SoC
    let suspend_ack = app.bt.prepare_suspend(bt_suspend_ack_timeout());
    app.reset_pairing_modal_state();
    if suspend_ack != SuspendAck::Acked {
        eprintln!(
            "[bt-suspend] Proceeding to sleep without full ACK ({:?}); wake will reconcile state",
            suspend_ack
        );
    }

    let _ = Command::new("sync").status();
    thread::sleep(Duration::from_millis(400));

    match hardware::suspend_to_ram() {
        Ok(()) => {
            eprintln!("[sleep] Woke from kernel suspend-to-RAM");
        }
        Err(e) => {
            eprintln!(
                "[sleep] Kernel suspend-to-RAM unavailable ({}), holding in soft sleep",
                e
            );
            let mut last_battery_check = Instant::now();
            let mut retry_step = 1usize;
            let mut suspend_failures = 0usize;
            let mut next_suspend_retry =
                Instant::now() + Duration::from_secs(SOFT_SLEEP_RETRY_SECS[0]);
            while running.load(Ordering::Relaxed)
                && !TERMINATION_REQUESTED.load(Ordering::Relaxed)
                && !app.exit_requested()
            {
                match input_rx.recv_timeout(Duration::from_millis(150)) {
                    Ok(ev) => {
                        let mut kb_name = app.active_keyboard_name().map(str::to_string);
                        let wake = handle_soft_sleep_input_event(&mut kb_name, ev);
                        app.set_active_keyboard_name(kb_name);
                        if wake {
                            eprintln!("[sleep] Waking from soft sleep on PowerKey");
                            break;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }

                if last_battery_check.elapsed() >= SOFT_SLEEP_BATTERY_CHECK_INTERVAL {
                    app.set_device_state(hw.read_state());
                    last_battery_check = Instant::now();
                    if app.device_state().is_low_battery_exit() {
                        eprintln!(
                            "[sleep] Low battery during soft sleep ({}%, not charging) — exiting...",
                            app.device_state().battery_pct
                        );
                        app.request_exit(ExitReason::LowBattery);
                        break;
                    }
                }

                if Instant::now() >= next_suspend_retry {
                    match hardware::suspend_to_ram() {
                        Ok(()) => {
                            eprintln!(
                                "[sleep] Woke from kernel suspend-to-RAM (after soft-sleep retry)"
                            );
                            break;
                        }
                        Err(retry_err) => {
                            suspend_failures += 1;
                            if suspend_failures <= 3 || suspend_failures.is_multiple_of(10) {
                                eprintln!(
                                    "[sleep] suspend-to-RAM retry {} failed ({}); remaining in soft sleep",
                                    suspend_failures, retry_err
                                );
                            }
                            let retry_secs = SOFT_SLEEP_RETRY_SECS
                                [retry_step.min(SOFT_SLEEP_RETRY_SECS.len() - 1)];
                            retry_step = (retry_step + 1).min(SOFT_SLEEP_RETRY_SECS.len() - 1);
                            next_suspend_retry = Instant::now() + Duration::from_secs(retry_secs);
                        }
                    }
                }
            }
        }
    }

    if TERMINATION_REQUESTED.load(Ordering::Relaxed)
        || !running.load(Ordering::Relaxed)
        || app.exit_requested()
    {
        return Instant::now() + WAKE_COOLDOWN;
    }

    thread::sleep(Duration::from_millis(300));

    // Give the input hotplug watcher one bounded pass to re-register real readers, then discard
    // pre-sleep / teardown input events so disconnect noise does not trigger a spurious retry.
    thread::sleep(Duration::from_millis(500));
    while input_rx.try_recv().is_ok() {}

    let existing_keyboard = find_existing_keyboard(fb.width, fb.height);
    app.set_active_keyboard_name(existing_keyboard.as_ref().map(|(name, _)| name.clone()));
    app.clear_transient_notice();
    app.reset_pairing_modal_state();

    app.set_device_state(hw.read_state());
    if app.device_state().is_low_battery_exit() {
        eprintln!(
            "[battery] Low battery on wake ({}%, not charging) — exiting...",
            app.device_state().battery_pct
        );
        app.request_exit(ExitReason::LowBattery);
    } else {
        app.drafts.reset_backup_cycle();
        hw.resume_frontlight(saved_fl);
        app.set_device_state(hw.read_state());
        let evdev_connected = existing_keyboard
            .as_ref()
            .map(|(_, is_uhid)| *is_uhid)
            .unwrap_or(false);
        eprintln!(
            "[wake] Post-wake keyboard probe: existing={existing_keyboard:?} evdev_connected={evdev_connected}"
        );
        app.bt.notify_wake(evdev_connected);
        app.render_and_flush(fb, RefreshMode::ForceFull);
    }

    Instant::now() + WAKE_COOLDOWN
}

/// Schedules startup Bluetooth reconciliation:
/// - If a live `uhid` keyboard is already attached, adopt its paired D-Bus identity via
///   read-only `Refresh` instead of racing `AutoReconnect` against a possibly stale saved MAC.
/// - Otherwise, run `AutoReconnect` when enabled and a remembered MAC exists.
fn schedule_startup_bluetooth(
    bt: &BluetoothService,
    config: &AppConfig,
    existing_keyboard: Option<(String, bool)>,
) {
    if let Some((existing_name, true)) = existing_keyboard {
        eprintln!(
            "[bt] Existing uhid keyboard detected at startup (\"{}\"); adopting live BT device",
            existing_name
        );
        bt.send(BtCommand::SetReconnectTarget {
            mac: config.bt_last_mac.clone(),
            name: Some(existing_name),
            prefer_live_adoption: true,
        });
        bt.send(BtCommand::NotifyEvdevState { connected: true });
        bt.send(BtCommand::Refresh);
    } else if config.bt_auto_connect {
        if let Some(ref mac) = config.bt_last_mac {
            eprintln!("[bt] Auto-reconnecting remembered keyboard {}...", mac);
            bt.send(BtCommand::AutoReconnect {
                mac: mac.clone(),
                fallback_name: config.bt_last_name.clone(),
            });
        }
    }
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.iter().any(|a| a == "--probe-wal") {
        momoji::writer::wal::run_wal_io_probe(&resolve_base_dir().join("drafts"));
        return;
    }
    let probe_only = args.iter().any(|a| a == "--probe-hw");

    let fb = match EinkDisplay::open() {
        Ok(f) => f,
        Err(error) => {
            eprintln!("[display] Failed to initialize framebuffer: {}", error);
            std::process::exit(1);
        }
    };

    let mut hw = KoboHardware::detect();
    if probe_only {
        println!("[probe] Display screen: {}x{}", fb.width, fb.height);
        fb.print_probe_info();
        hw.print_probe_report();
        print_input_probe_report(fb.width, fb.height);
        return;
    }

    let base_dir = resolve_base_dir();
    eprintln!(
        "[momoji] Starting standalone Writer Deck (base={}, screen={}x{})",
        base_dir.display(),
        fb.width,
        fb.height
    );

    let running = Arc::new(AtomicBool::new(true));
    let (input_rx, existing_keyboard) =
        spawn_input_watchers(Arc::clone(&running), fb.width, fb.height);

    let config_path = base_dir.join("momoji.conf");
    let config = AppConfig::load_file(&config_path);
    if config.brightness.is_some() || config.warmth.is_some() {
        hw.set_frontlight(config.brightness, config.warmth);
    }
    let device_state = hw.read_state();

    let fonts = SwashFontEngine::load_from_dir(&base_dir.join("assets/fonts"));
    let dict = load_dictionary(&base_dir.join("assets/ime"));
    let user_store = UserDictionaryStore::open(&base_dir.join("dict"));
    let ime = JapaneseImeController::new(ViterbiKkcEngine::new(dict, user_store));
    let drafts = DraftRepository::open(base_dir.join("drafts"));
    let bt = BluetoothService::spawn(Box::new(MtkBluedroidBackend::new()));

    let initial_kb_name = existing_keyboard.as_ref().map(|(name, _)| name.clone());
    schedule_startup_bluetooth(&bt, &config, existing_keyboard);

    let mut app = WriterApp::new(
        config,
        config_path,
        ime,
        drafts,
        fonts,
        bt,
        device_state,
        fb.width as usize,
        fb.height as usize,
    );
    // Real device loop uses background autosave; tests keep sync determinism.
    app.enable_async_autosave();
    app.set_active_keyboard_name(initial_kb_name);

    // SAFETY: `request_termination` is an `extern "C"` signal handler whose body only
    // performs an async-signal-safe atomic store on `TERMINATION_REQUESTED`.
    unsafe {
        libc::signal(
            libc::SIGTERM,
            request_termination as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGINT,
            request_termination as *const () as libc::sighandler_t,
        );
    }

    // Initial full-screen render
    app.render_and_flush(&fb, RefreshMode::ForceFull);

    let mut last_battery_check = Instant::now();
    let mut wake_cooldown_until: Option<Instant> = None;

    while running.load(Ordering::Relaxed)
        && !app.exit_requested()
        && !TERMINATION_REQUESTED.load(Ordering::Relaxed)
    {
        let mut pending_refresh = RefreshMode::None;

        // Wait up to 80ms for the first event, then coalesce all queued events before one E-Ink flush
        match input_rx.recv_timeout(Duration::from_millis(80)) {
            Ok(first_ev) => {
                let mut batch = vec![first_ev];
                while let Ok(more) = input_rx.try_recv() {
                    batch.push(more);
                }

                let mut sleep_requested = false;
                for ev in batch {
                    match ev {
                        InputEvent::KeyStroke(stroke) => {
                            pending_refresh = pending_refresh.merge(app.handle_key_stroke(stroke));
                        }
                        InputEvent::TouchTap { x, y } => {
                            pending_refresh =
                                pending_refresh.merge(app.handle_touch_tap(x, y, &mut hw));
                        }
                        InputEvent::KeyboardLifecycleChanged {
                            active_name,
                            lifecycle,
                        } => {
                            pending_refresh = pending_refresh.merge(
                                app.handle_keyboard_lifecycle_changed(active_name, lifecycle),
                            );
                        }
                        InputEvent::PowerKey => {
                            let in_cooldown = wake_cooldown_until
                                .map(|until| Instant::now() < until)
                                .unwrap_or(false);
                            if !in_cooldown {
                                sleep_requested = true;
                            } else {
                                eprintln!("[power] PowerKey ignored (wake cooldown)");
                            }
                        }
                    }
                    if app.exit_requested() {
                        break;
                    }
                }

                if sleep_requested && !app.exit_requested() {
                    wake_cooldown_until =
                        Some(run_sleep_cycle(&mut app, &fb, &mut hw, &input_rx, &running));
                    last_battery_check = Instant::now();
                    continue;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        pending_refresh = pending_refresh.merge(app.tick_timers());

        if last_battery_check.elapsed() >= BATTERY_POLL_INTERVAL {
            let new_state = hw.read_state();
            if new_state != app.device_state() {
                app.set_device_state(new_state);
                pending_refresh = pending_refresh.merge(RefreshMode::QualityGc16);
            }
            if app.device_state().is_low_battery_exit() {
                eprintln!(
                    "[battery] Low battery ({}%, not charging) — saving and exiting...",
                    app.device_state().battery_pct
                );
                app.request_exit(ExitReason::LowBattery);
                break;
            }
            last_battery_check = Instant::now();
        }

        if !app.exit_requested() && pending_refresh != RefreshMode::None {
            app.render_and_flush(&fb, pending_refresh);
        }
    }

    if app.exit_reason().is_none() {
        app.request_exit(ExitReason::ReturnToKobo);
    }

    // Clean shutdown: quiesce Bluetooth before stopping its worker.
    running.store(false, Ordering::SeqCst);
    let shutdown_flush = app.flush_and_save_draft_result(false);
    let mut final_shutdown_flush = shutdown_flush.clone();
    if !final_shutdown_flush.manuscript_saved() {
        // Critical persistence is bounded: one initial attempt plus two short retries.
        for attempt in 1..=2 {
            thread::sleep(Duration::from_millis(150));
            final_shutdown_flush = app.flush_and_save_draft_result(false);
            eprintln!(
                "[shutdown] Manuscript persistence retry {}: {:?}",
                attempt, final_shutdown_flush.manuscript
            );
            if final_shutdown_flush.manuscript_saved() {
                break;
            }
        }
    }
    eprintln!(
        "[shutdown] Final persistence outcome: manuscript={:?}, configuration={:?}, ime_learning={:?}",
        final_shutdown_flush.manuscript,
        final_shutdown_flush.configuration,
        final_shutdown_flush.ime_learning
    );
    app.shutdown_save_worker();
    app.drafts.flush_index_best_effort();
    app.bt.shutdown(bt_suspend_ack_timeout());
    hw.restore_initial_frontlight();

    let exit_reason = app.exit_reason().unwrap_or(ExitReason::ReturnToKobo);
    let low_battery_manuscript_saved =
        matches!(exit_reason, ExitReason::LowBattery) && final_shutdown_flush.manuscript_saved();
    let (status, exit_code, command, fallback) = match exit_reason {
        ExitReason::LowBattery if low_battery_manuscript_saved => (
            "Low battery.\nDraft saved. Powering off...",
            42,
            "/sbin/poweroff",
            "poweroff",
        ),
        ExitReason::LowBattery => (
            "Low battery.\nDraft save failed. Powering off...",
            42,
            "/sbin/poweroff",
            "poweroff",
        ),
        ExitReason::ReturnToKobo => (
            "Returning to Kobo...\n\nRebooting cleanly...",
            0,
            "/sbin/reboot",
            "reboot",
        ),
    };
    eprintln!(
        "[momoji] Exit reason={:?}, Bluetooth activated={}",
        exit_reason,
        app.bt.was_activated()
    );
    eprintln!("[momoji] {}", status.replace('\n', " "));
    let status_pixels = app.render_status_screen(status);
    let expected_pixels = (fb.width as usize) * (fb.height as usize);
    if status_pixels.len() == expected_pixels {
        if let Err(error) = fb.draw_gray(
            &status_pixels,
            fb.width,
            fb.height,
            0,
            0,
            Waveform::Gc16,
            true,
        ) {
            eprintln!("[shutdown] Status screen update failed: {}", error);
        }
    } else {
        eprintln!(
            "[momoji] Status screen pixel length mismatch: expected {}, got {}",
            expected_pixels,
            status_pixels.len()
        );
    }
    if let Err(error) = fb.wait_for_complete() {
        eprintln!(
            "[shutdown] Display update did not complete cleanly: {}",
            error
        );
    }
    // Run destructors explicitly: the paths below end in
    // `std::process::exit`, which skips `Drop`.
    drop(app);
    let _ = Command::new("sync").status();
    thread::sleep(Duration::from_millis(300));

    // On Linux `EinkDisplay` owns the real fbdev mapping and must be
    // released explicitly; the non-Linux stub does not implement `Drop`.
    #[cfg_attr(not(target_os = "linux"), allow(clippy::drop_non_drop))]
    drop(fb);

    if sys_util::env_flag_enabled("MOMOJI_MANAGED_LAUNCHER") {
        std::process::exit(exit_code);
    }

    let succeeded = Command::new(command)
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    if !succeeded {
        let _ = Command::new(fallback).status();
    }
    std::process::exit(exit_code);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_log_path() -> PathBuf {
        env::temp_dir().join(format!(
            "momoji-log-trim-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn trim_tmp_log_keeps_small_files_and_exact_tail_lines() {
        let path = temp_log_path();
        std::fs::write(&path, "small\nfile\n").unwrap();
        trim_tmp_log_if_needed(&path, 100, 1).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "small\nfile\n");

        let contents = "line1\nline2\nline3\nline4\nline5\n";
        std::fs::write(&path, contents).unwrap();
        trim_tmp_log_if_needed(&path, 1, 3).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "line3\nline4\nline5\n"
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn trim_tmp_log_handles_non_utf8_bytes() {
        let path = temp_log_path();
        let mut contents = vec![0xFFu8, 0xFE];
        contents.extend_from_slice(b"broken\nline2\nline3\nline4\n");
        std::fs::write(&path, &contents).unwrap();
        trim_tmp_log_if_needed(&path, 1, 2).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"line3\nline4\n");

        // No trailing newline: the partial last line still counts.
        let mut contents = vec![0xFFu8];
        contents.extend_from_slice(b"broken\nline2\npartial-tail");
        std::fs::write(&path, &contents).unwrap();
        trim_tmp_log_if_needed(&path, 1, 2).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"line2\npartial-tail");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn soft_sleep_tracks_keyboard_lifecycle_and_wakes_only_on_power_key() {
        use momoji::ime::{HardwareKeyStroke, KeyCode};
        use momoji::input::KeyboardLifecycle;

        let mut active_keyboard_name = None;

        assert!(!handle_soft_sleep_input_event(
            &mut active_keyboard_name,
            InputEvent::KeyboardLifecycleChanged {
                active_name: Some("WriterDeck KB".into()),
                lifecycle: KeyboardLifecycle::ReaderAttached,
            },
        ));
        assert_eq!(active_keyboard_name.as_deref(), Some("WriterDeck KB"));

        assert!(!handle_soft_sleep_input_event(
            &mut active_keyboard_name,
            InputEvent::KeyboardLifecycleChanged {
                active_name: Some("WriterDeck KB".into()),
                lifecycle: KeyboardLifecycle::InputObserved,
            },
        ));
        assert_eq!(active_keyboard_name.as_deref(), Some("WriterDeck KB"));

        assert!(!handle_soft_sleep_input_event(
            &mut active_keyboard_name,
            InputEvent::TouchTap { x: 100, y: 200 },
        ));
        assert!(!handle_soft_sleep_input_event(
            &mut active_keyboard_name,
            InputEvent::KeyStroke(HardwareKeyStroke::simple(KeyCode::A)),
        ));
        assert_eq!(active_keyboard_name.as_deref(), Some("WriterDeck KB"));

        assert!(!handle_soft_sleep_input_event(
            &mut active_keyboard_name,
            InputEvent::KeyboardLifecycleChanged {
                active_name: None,
                lifecycle: KeyboardLifecycle::Disconnected,
            },
        ));
        assert_eq!(active_keyboard_name, None);

        assert!(handle_soft_sleep_input_event(
            &mut active_keyboard_name,
            InputEvent::PowerKey,
        ));
        assert_eq!(active_keyboard_name, None);
    }

    type ReconnectTargetSlot = Arc<std::sync::Mutex<Option<(String, Option<String>)>>>;

    struct StartupTestBackend {
        refresh_calls: Arc<std::sync::atomic::AtomicUsize>,
        reconnect_calls: Arc<std::sync::atomic::AtomicUsize>,
        reconnect_target: ReconnectTargetSlot,
        devices: Vec<momoji::bluetooth::BtDeviceRow>,
    }

    impl momoji::bluetooth::BluetoothBackend for StartupTestBackend {
        fn refresh_status(&mut self) -> momoji::bluetooth::BtStatusSnapshot {
            self.refresh_calls.fetch_add(1, Ordering::SeqCst);
            momoji::bluetooth::BtStatusSnapshot {
                powered: true,
                devices: self.devices.clone(),
                ..momoji::bluetooth::BtStatusSnapshot::default()
            }
        }

        fn set_powered(&mut self, _: bool) -> Result<(), String> {
            Ok(())
        }

        fn set_scanning(&mut self, _: bool) -> Result<(), String> {
            Ok(())
        }

        fn connect_device(
            &mut self,
            mac: &str,
        ) -> Result<momoji::bluetooth::ConnectOutcome, String> {
            Ok(momoji::bluetooth::ConnectOutcome {
                mac: mac.to_string(),
                name: None,
                paired: true,
            })
        }

        fn auto_reconnect_device(
            &mut self,
            mac: &str,
            fallback_name: Option<&str>,
        ) -> momoji::bluetooth::AutoReconnectOutcome {
            self.reconnect_calls.fetch_add(1, Ordering::SeqCst);
            *self.reconnect_target.lock().unwrap() =
                Some((mac.to_string(), fallback_name.map(str::to_string)));
            momoji::bluetooth::AutoReconnectOutcome::AlreadyActive
        }

        fn disconnect_device(&mut self, _: &str) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn startup_bluetooth_adopts_existing_uhid_keyboard_without_auto_reconnect() {
        use momoji::bluetooth::BtDeviceRow;
        use momoji::bluetooth::BtEvent;
        use momoji::input::SysfsKeyboardNode;
        use std::sync::atomic::AtomicUsize;
        use std::sync::Mutex;

        let refresh_calls = Arc::new(AtomicUsize::new(0));
        let reconnect_calls = Arc::new(AtomicUsize::new(0));
        let reconnect_target = Arc::new(Mutex::new(None));
        let backend = StartupTestBackend {
            refresh_calls: Arc::clone(&refresh_calls),
            reconnect_calls: Arc::clone(&reconnect_calls),
            reconnect_target,
            devices: vec![
                BtDeviceRow {
                    mac: "11:22:33:44:55:66".into(),
                    name: "WriterDeck KB".into(),
                    paired: true,
                    connected: true,
                    is_hid_candidate: true,
                    is_keyboard_hint: true,
                },
                BtDeviceRow {
                    mac: "22:33:44:55:66:77".into(),
                    name: "WriterDeck KB".into(),
                    paired: true,
                    connected: false,
                    is_hid_candidate: true,
                    is_keyboard_hint: true,
                },
            ],
        };
        let mut bt = BluetoothService::spawn_with_keyboard_nodes(Box::new(backend), || {
            vec![SysfsKeyboardNode {
                name: "WriterDeck KB".into(),
                uniq: None,
                phys: None,
                sysfs_path: PathBuf::from("/sys/devices/virtual/misc/uhid/input/input3/event3"),
            }]
        });
        let config = AppConfig {
            bt_auto_connect: true,
            bt_last_mac: Some("AA:BB:CC:DD:EE:FF".into()),
            bt_last_name: Some("Old KB".into()),
            ..AppConfig::default()
        };

        schedule_startup_bluetooth(&bt, &config, Some(("WriterDeck KB".into(), true)));

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut connected = None;
        while Instant::now() < deadline && connected.is_none() {
            for ev in bt.poll_events() {
                if let BtEvent::DeviceConnected { mac, name, paired } = ev {
                    connected = Some((mac, name, paired));
                    break;
                }
            }
            thread::sleep(Duration::from_millis(10));
        }

        assert_eq!(
            connected,
            Some((
                "11:22:33:44:55:66".to_string(),
                "WriterDeck KB".to_string(),
                true
            ))
        );
        assert!(refresh_calls.load(Ordering::SeqCst) >= 1);
        assert_eq!(reconnect_calls.load(Ordering::SeqCst), 0);

        bt.shutdown(Duration::from_secs(2));
    }

    #[test]
    fn startup_bluetooth_auto_reconnects_when_no_uhid_keyboard_is_present() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::Mutex;

        let config = AppConfig {
            bt_auto_connect: true,
            bt_last_mac: Some("AA:BB:CC:DD:EE:FF".into()),
            bt_last_name: Some("Remembered KB".into()),
            ..AppConfig::default()
        };

        for existing in [None, Some(("Built-in KB".to_string(), false))] {
            let refresh_calls = Arc::new(AtomicUsize::new(0));
            let reconnect_calls = Arc::new(AtomicUsize::new(0));
            let reconnect_target = Arc::new(Mutex::new(None));
            let backend = StartupTestBackend {
                refresh_calls,
                reconnect_calls: Arc::clone(&reconnect_calls),
                reconnect_target: Arc::clone(&reconnect_target),
                devices: Vec::new(),
            };
            let mut bt = BluetoothService::spawn_with_keyboard_nodes(Box::new(backend), Vec::new);

            schedule_startup_bluetooth(&bt, &config, existing);

            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline && reconnect_calls.load(Ordering::SeqCst) == 0 {
                thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(reconnect_calls.load(Ordering::SeqCst), 1);
            assert_eq!(
                *reconnect_target.lock().unwrap(),
                Some((
                    "AA:BB:CC:DD:EE:FF".to_string(),
                    Some("Remembered KB".to_string())
                ))
            );
            bt.shutdown(Duration::from_secs(2));
        }
    }
}
