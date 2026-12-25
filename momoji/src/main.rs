use momoji::app::perf::{
    classify_stroke_for_perf, format_perf_key_summary, log_frame_perf, LoopPerfInput,
    PerfIdleMonitor,
};
use momoji::app::{ExitReason, RefreshMode, WriterApp};
use momoji::assets::{AssetId, ASSETS_SUBDIR, FONTS_SUBDIR};
use momoji::bluetooth::mtk::MtkBluedroidBackend;
use momoji::bluetooth::{bt_power_off_on_suspend_enabled, BluetoothService, BtCommand, SuspendAck};
use momoji::config::AppConfig;
use momoji::display::{EinkDisplay, Waveform};
use momoji::hardware::{self, KoboHardware};
use momoji::ime::{
    JapaneseImeController, KkcDictionary, MozcMmapDictionary, UserDictionaryStore, ViterbiKkcEngine,
};
use momoji::input::{
    find_existing_keyboard, print_input_probe_report, spawn_input_watchers, InputEvent,
    SysfsHidProbe,
};
use momoji::kernel::HidProbe;
use momoji::render::SwashFontEngine;
use momoji::sys_util::{self, duration_us, perf_debug_enabled, perf_us_display, PerfMs};
use momoji::writer::DraftRepository;
use std::env;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

const DEFAULT_BASE_DIR: &str = "/mnt/onboard/.adds/momoji";
const BATTERY_POLL_INTERVAL: Duration = Duration::from_secs(30);
const MAIN_LOOP_ACTIVE_TIMEOUT: Duration = Duration::from_millis(80);
const MAIN_LOOP_IDLE_TIMEOUT: Duration = Duration::from_millis(500);
const SOFT_SLEEP_RETRY_SECS: &[u64] = &[15, 30, 60];
const SOFT_SLEEP_BATTERY_CHECK_INTERVAL: Duration = Duration::from_secs(30);
const WAKE_COOLDOWN: Duration = Duration::from_millis(1200);
const BT_SUSPEND_ACK_TIMEOUT: Duration = Duration::from_secs(4);
const BT_SUSPEND_POWER_OFF_ACK_TIMEOUT: Duration = Duration::from_secs(6);
static TERMINATION_REQUESTED: AtomicBool = AtomicBool::new(false);

fn bt_suspend_ack_timeout_for(power_off_on_suspend: bool) -> Duration {
    if power_off_on_suspend {
        BT_SUSPEND_POWER_OFF_ACK_TIMEOUT
    } else {
        BT_SUSPEND_ACK_TIMEOUT
    }
}

fn bt_suspend_ack_timeout() -> Duration {
    bt_suspend_ack_timeout_for(bt_power_off_on_suspend_enabled())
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BaseDirRequirement {
    DefaultAllowed,
    IsolatedWalProbe,
}

fn normalize_probe_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => normalized.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    normalized
}

fn resolve_base_dir_from_value(
    value: Option<&str>,
    requirement: BaseDirRequirement,
) -> Result<PathBuf, String> {
    let Some(value) = value else {
        return match requirement {
            BaseDirRequirement::DefaultAllowed => Ok(PathBuf::from(DEFAULT_BASE_DIR)),
            BaseDirRequirement::IsolatedWalProbe => Err(format!(
                "--probe-wal requires {} to name an isolated absolute directory; refusing the production default {}",
                sys_util::ENV_HOME,
                DEFAULT_BASE_DIR
            )),
        };
    };
    if value.trim().is_empty() {
        return Err(format!(
            "{} is set but empty; refusing to fall back to {}",
            sys_util::ENV_HOME,
            DEFAULT_BASE_DIR
        ));
    }

    let path = PathBuf::from(value);
    if requirement == BaseDirRequirement::DefaultAllowed {
        return Ok(path);
    }
    if !path.is_absolute() {
        return Err(format!(
            "--probe-wal requires an absolute {}; got {value:?}",
            sys_util::ENV_HOME
        ));
    }
    let normalized = normalize_probe_path(&path);
    if normalized == Path::new("/") {
        return Err(format!(
            "--probe-wal refuses the filesystem root as {}",
            sys_util::ENV_HOME
        ));
    }
    if normalized.starts_with(DEFAULT_BASE_DIR) {
        return Err(format!(
            "--probe-wal refuses the production {} or one of its descendants: {}",
            sys_util::ENV_HOME,
            normalized.display()
        ));
    }
    Ok(normalized)
}

fn resolve_base_dir(requirement: BaseDirRequirement) -> Result<PathBuf, String> {
    match env::var(sys_util::ENV_HOME) {
        Ok(value) => resolve_base_dir_from_value(Some(&value), requirement),
        Err(env::VarError::NotPresent) => resolve_base_dir_from_value(None, requirement),
        Err(env::VarError::NotUnicode(_)) => Err(format!(
            "{} must be valid UTF-8 when set",
            sys_util::ENV_HOME
        )),
    }
}

fn base_dir_or_exit(requirement: BaseDirRequirement) -> PathBuf {
    resolve_base_dir(requirement).unwrap_or_else(|error| {
        eprintln!("[env] {error}");
        std::process::exit(1);
    })
}

fn load_dictionary(base_dir: &Path) -> io::Result<Box<dyn KkcDictionary + Send + Sync>> {
    let dict_path = AssetId::MozcDict.path_under_base(base_dir);
    let conn_path = AssetId::MozcConn.path_under_base(base_dir);
    let dict = MozcMmapDictionary::open(&dict_path, &conn_path).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!(
                "required Mozc assets {} and {}: {e}",
                dict_path.display(),
                conn_path.display()
            ),
        )
    })?;
    eprintln!(
        "[ime] mmap-loaded Mozc dictionary ({} POS entries)",
        dict.pos_count()
    );
    Ok(Box::new(dict))
}

fn exit_missing_required_asset(error: &io::Error) -> ! {
    eprintln!("[assets] Cannot start Momoji: {error}");
    eprintln!("[assets] Install the full momoji-release package; no asset fallback is allowed");
    std::process::exit(1);
}

/// Validates production assets without opening fbdev, input devices, D-Bus, or
/// any persistent user-data files. NickelMenu runs this before terminating Nickel.
#[deny(clippy::wildcard_enum_match_arm)]
fn validate_required_assets(base_dir: &Path) -> io::Result<()> {
    let mut mozc_ok = false;
    for id in AssetId::ALL.into_iter().filter(|id| id.spec().required) {
        match id {
            AssetId::FontMincho | AssetId::FontGothic | AssetId::FontKyokasho => {
                SwashFontEngine::validate_font_file(&id.path_under_base(base_dir))?;
            }
            AssetId::MozcDict | AssetId::MozcConn if !mozc_ok => {
                load_dictionary(base_dir)?;
                mozc_ok = true;
            }
            AssetId::MozcDict | AssetId::MozcConn => {}
        }
    }
    Ok(())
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

fn sync_and_log_kernel_timezone(context: &str) {
    match sys_util::sync_kernel_timezone_to_localtime() {
        sys_util::KernelTzSyncOutcome::AlreadyConsistent { minutes_west } => {
            eprintln!(
                "[time] Kernel timezone already matches localtime ({context}, minuteswest={minutes_west}, offset_secs={})",
                i64::from(minutes_west).saturating_mul(-60),
            );
        }
        sys_util::KernelTzSyncOutcome::Synced {
            previous_minutes_west,
            new_minutes_west,
            epoch_delta_secs,
        } => {
            eprintln!(
                "[time] Synced kernel timezone to localtime ({context}, minuteswest={previous_minutes_west}->{new_minutes_west}, offset_secs={}, epoch_delta={epoch_delta_secs}s)",
                i64::from(new_minutes_west).saturating_mul(-60),
            );
            if epoch_delta_secs.unsigned_abs() > 5 {
                eprintln!(
                    "[time] WARNING: CLOCK_REALTIME shifted by {epoch_delta_secs}s during kernel timezone sync"
                );
            }
        }
        sys_util::KernelTzSyncOutcome::ReadbackMismatch {
            target_minutes_west,
            actual_minutes_west,
            epoch_delta_secs,
        } => {
            eprintln!(
                "[time] WARNING: kernel timezone readback mismatch ({context}, target={target_minutes_west}, actual={actual_minutes_west:?}, epoch_delta={epoch_delta_secs}s)"
            );
        }
        sys_util::KernelTzSyncOutcome::Skipped { reason } => {
            eprintln!("[time] Skipped kernel timezone sync ({context}, reason={reason})");
        }
        sys_util::KernelTzSyncOutcome::Failed {
            stage,
            target_minutes_west,
            errno,
        } => {
            eprintln!(
                "[time] Failed to sync kernel timezone ({context}, stage={stage}, target={target_minutes_west}, errno={errno})"
            );
        }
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
    if sys_util::env_flag_enabled(sys_util::ENV_MANAGED_LAUNCHER) {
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

    sync_and_log_kernel_timezone("wake");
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
        if perf_debug_enabled() {
            log_frame_perf(
                &LoopPerfInput {
                    kind: "wake",
                    batch_len: 0,
                    key_summary: "-",
                    key_dur: Duration::ZERO,
                    touch_dur: Duration::ZERO,
                },
                None,
                app.take_last_frame_perf(),
            );
        }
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

#[expect(
    clippy::print_stdout,
    reason = "--probe-hw output intentionally uses stdout"
)]
fn main() {
    let args: Vec<String> = env::args().collect();
    if args.iter().any(|a| a == "--check-assets") {
        let base_dir = base_dir_or_exit(BaseDirRequirement::DefaultAllowed);
        if let Err(error) = validate_required_assets(&base_dir) {
            eprintln!(
                "[assets] Required asset validation failed for {}: {error}",
                base_dir.display()
            );
            eprintln!(
                "[assets] Install the full momoji-release package; momoji-update has no assets"
            );
            std::process::exit(1);
        }
        eprintln!("[assets] All required font and Mozc assets are valid");
        return;
    }
    if args.iter().any(|a| a == "--probe-wal") {
        let base_dir = base_dir_or_exit(BaseDirRequirement::IsolatedWalProbe);
        momoji::writer::wal::run_wal_io_probe(&base_dir.join("drafts"));
        return;
    }
    let probe_only = args.iter().any(|a| a == "--probe-hw");
    let perf_enabled = !probe_only && perf_debug_enabled();
    let startup_t0 = perf_enabled.then(Instant::now);

    let t_fb = perf_enabled.then(Instant::now);
    let fb = EinkDisplay::open().unwrap_or_else(|e| {
        eprintln!("[display] Failed to initialize framebuffer: {e}");
        std::process::exit(1);
    });
    let fb_open_us = t_fb.map(|t| duration_us(t.elapsed())).unwrap_or(0);

    let mut hw = KoboHardware::detect();
    if probe_only {
        println!("[probe] Display screen: {}x{}", fb.width, fb.height);
        fb.print_probe_info();
        hw.print_probe_report();
        print_input_probe_report(fb.width, fb.height);
        let time_layout = sys_util::time_layout_snapshot();
        let fmt_opt =
            |v: Option<i64>| v.map_or_else(|| "unavailable".to_string(), |x| x.to_string());
        let libc_wall = time_layout.libc_wall.map_or_else(
            || "unavailable".into(),
            |w| {
                format!(
                    "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
                    w.year, w.month, w.day, w.hour, w.minute, w.second
                )
            },
        );
        println!(
            "[probe-time] epoch_secs={} epoch_nanos={} libc_offset_secs={} libc_wall={} kernel_tz_minuteswest={} kernel_offset_secs={} tz_env={} etc_localtime={} diagnosis={}",
            time_layout.epoch_secs,
            time_layout.epoch_nanos,
            fmt_opt(time_layout.libc_offset_secs),
            libc_wall,
            fmt_opt(time_layout.kernel_tz_minuteswest),
            fmt_opt(time_layout.kernel_offset_secs()),
            time_layout.tz_env.as_deref().unwrap_or("<unset>"),
            time_layout.etc_localtime,
            time_layout.diagnosis().as_str(),
        );
        return;
    }
    if perf_enabled {
        eprintln!("[perf] {} enabled", sys_util::ENV_PERF_DEBUG);
    }

    let base_dir = base_dir_or_exit(BaseDirRequirement::DefaultAllowed);
    eprintln!(
        "[momoji] Starting standalone Writer Deck (base={}, screen={}x{})",
        base_dir.display(),
        fb.width,
        fb.height
    );
    sync_and_log_kernel_timezone("startup");

    let running = Arc::new(AtomicBool::new(true));
    let (input_rx, existing_keyboard) =
        spawn_input_watchers(Arc::clone(&running), fb.width, fb.height);

    let config_path = base_dir.join("momoji.conf");
    let config = AppConfig::load_file(&config_path);
    if config.brightness.is_some() || config.warmth.is_some() {
        hw.set_frontlight(config.brightness, config.warmth);
    }
    let device_state = hw.read_state();

    let t_fonts = perf_enabled.then(Instant::now);
    let fonts_dir = base_dir.join(ASSETS_SUBDIR).join(FONTS_SUBDIR);
    let fonts = SwashFontEngine::load_from_dir_strict(&fonts_dir)
        .unwrap_or_else(|e| exit_missing_required_asset(&e));
    let fonts_us = t_fonts.map(|t| duration_us(t.elapsed())).unwrap_or(0);

    let t_dict = perf_enabled.then(Instant::now);
    let dict = load_dictionary(&base_dir).unwrap_or_else(|e| exit_missing_required_asset(&e));
    let dict_us = t_dict.map(|t| duration_us(t.elapsed())).unwrap_or(0);

    let t_user_dict = perf_enabled.then(Instant::now);
    let user_store = UserDictionaryStore::open(&base_dir.join("dict"));
    let user_dict_us = t_user_dict.map(|t| duration_us(t.elapsed())).unwrap_or(0);

    let ime = JapaneseImeController::new(ViterbiKkcEngine::new(dict, user_store));

    let t_drafts = perf_enabled.then(Instant::now);
    let drafts = DraftRepository::open(base_dir.join("drafts"));
    let drafts_open_us = t_drafts.map(|t| duration_us(t.elapsed())).unwrap_or(0);

    let t_bt = perf_enabled.then(Instant::now);
    let hid_probe: Arc<dyn HidProbe> = Arc::new(SysfsHidProbe);
    let backend = Box::new(MtkBluedroidBackend::new(Arc::clone(&hid_probe)));
    let bt = BluetoothService::spawn(backend, hid_probe);
    let bt_spawn_us = t_bt.map(|t| duration_us(t.elapsed())).unwrap_or(0);

    let initial_kb_name = existing_keyboard.as_ref().map(|(name, _)| name.clone());
    schedule_startup_bluetooth(&bt, &config, existing_keyboard);

    let t_app_new = perf_enabled.then(Instant::now);
    let (w, h) = (fb.width as usize, fb.height as usize);
    let mut app = WriterApp::new(
        config,
        config_path,
        ime,
        drafts,
        fonts,
        bt,
        device_state,
        w,
        h,
    );
    let app_new_us = t_app_new.map(|t| duration_us(t.elapsed())).unwrap_or(0);
    // Real device loop uses background autosave; tests keep sync determinism.
    app.enable_async_autosave();
    app.set_active_keyboard_name(initial_kb_name);

    // SAFETY: `request_termination` only performs an async-signal-safe atomic store.
    unsafe {
        let handler = request_termination as *const () as libc::sighandler_t;
        libc::signal(libc::SIGTERM, handler);
        libc::signal(libc::SIGINT, handler);
    }

    // Initial full-screen render
    let t_first = perf_enabled.then(Instant::now);
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    let first_frame_us = t_first.map(|t| duration_us(t.elapsed())).unwrap_or(0);

    if let Some(t0) = startup_t0 {
        eprintln!(
            "[perf][startup] total={} fb_open={} fonts={} dict={} user_dict={} drafts_open={} bt_spawn={} app_new={} first_frame={}",
            PerfMs(t0.elapsed()),
            perf_us_display(fb_open_us),
            perf_us_display(fonts_us),
            perf_us_display(dict_us),
            perf_us_display(user_dict_us),
            perf_us_display(drafts_open_us),
            perf_us_display(bt_spawn_us),
            perf_us_display(app_new_us),
            perf_us_display(first_frame_us),
        );
        log_frame_perf(
            &LoopPerfInput {
                kind: "startup",
                batch_len: 0,
                key_summary: "-",
                key_dur: Duration::ZERO,
                touch_dur: Duration::ZERO,
            },
            None,
            app.take_last_frame_perf(),
        );
    }

    let mut idle_monitor = perf_enabled.then(|| PerfIdleMonitor::new(&hw, app.device_state()));
    let mut last_battery_check = Instant::now();
    let mut wake_cooldown_until: Option<Instant> = None;

    while running.load(Ordering::Relaxed)
        && !app.exit_requested()
        && !TERMINATION_REQUESTED.load(Ordering::Relaxed)
    {
        let mut pending_refresh = RefreshMode::None;
        let mut batch_len = 0usize;
        let mut key_labels: Vec<&'static str> = Vec::new();
        let mut touch_count = 0usize;
        let mut key_dur = Duration::ZERO;
        let mut touch_dur = Duration::ZERO;

        // Wait up to 80ms when active work/timers are pending (500ms when idle),
        // then coalesce all queued events before one E-Ink flush.
        let recv_timeout = if app.needs_fast_timer_tick() {
            MAIN_LOOP_ACTIVE_TIMEOUT
        } else {
            MAIN_LOOP_IDLE_TIMEOUT
        };
        match input_rx.recv_timeout(recv_timeout) {
            Ok(first_ev) => {
                if let Some(mon) = idle_monitor.as_mut() {
                    mon.record_loop_tick(false);
                }
                let mut batch = vec![first_ev];
                while let Ok(more) = input_rx.try_recv() {
                    batch.push(more);
                }
                batch_len = batch.len();

                let mut sleep_requested = false;
                for ev in batch {
                    match ev {
                        InputEvent::KeyStroke(stroke) => {
                            if let Some(mon) = idle_monitor.as_mut() {
                                mon.note_input(Instant::now());
                            }
                            if perf_enabled {
                                key_labels.push(classify_stroke_for_perf(stroke));
                            }
                            let t_key = perf_enabled.then(Instant::now);
                            pending_refresh = pending_refresh.merge(app.handle_key_stroke(stroke));
                            if let Some(t) = t_key {
                                key_dur = key_dur.saturating_add(t.elapsed());
                            }
                        }
                        InputEvent::TouchTap { x, y } => {
                            if let Some(mon) = idle_monitor.as_mut() {
                                mon.note_input(Instant::now());
                            }
                            if perf_enabled {
                                touch_count = touch_count.saturating_add(1);
                            }
                            let t_touch = perf_enabled.then(Instant::now);
                            pending_refresh =
                                pending_refresh.merge(app.handle_touch_tap(x, y, &mut hw));
                            if let Some(t) = t_touch {
                                touch_dur = touch_dur.saturating_add(t.elapsed());
                            }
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
                            if let Some(mon) = idle_monitor.as_mut() {
                                mon.note_input(Instant::now());
                            }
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
                    if let Some(mon) = idle_monitor.as_mut() {
                        mon.log_event("sleep", &hw, app.device_state());
                    }
                    wake_cooldown_until =
                        Some(run_sleep_cycle(&mut app, &fb, &mut hw, &input_rx, &running));
                    if let Some(mon) = idle_monitor.as_mut() {
                        mon.reset_after_wake(&hw, app.device_state());
                    }
                    last_battery_check = Instant::now();
                    continue;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(mon) = idle_monitor.as_mut() {
                    mon.record_loop_tick(true);
                }
            }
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

        if perf_enabled {
            let tick_perf = app.take_last_tick_perf();
            let frame_perf = app.take_last_frame_perf();
            if batch_len > 0 || frame_perf.is_some() {
                let kind = if batch_len > 0 { "input" } else { "timer" };
                let key_summary = format_perf_key_summary(&key_labels, touch_count);
                log_frame_perf(
                    &LoopPerfInput {
                        kind,
                        batch_len,
                        key_summary: &key_summary,
                        key_dur,
                        touch_dur,
                    },
                    tick_perf,
                    frame_perf,
                );
            } else if let Some(tp) = tick_perf {
                if tp.refine_ran || tp.total_us >= 1_000 {
                    eprintln!(
                        "[perf][tick] tick={} refine={} ran={} rem={}",
                        perf_us_display(tp.total_us),
                        perf_us_display(tp.refine_us),
                        tp.refine_ran,
                        tp.refine_unmeasured_left,
                    );
                }
            }
            if let Some(mon) = idle_monitor.as_mut() {
                mon.maybe_sample(&hw, app.device_state());
            }
        }
    }

    if let Some(mon) = idle_monitor.as_mut() {
        mon.log_event("exit", &hw, app.device_state());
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
    let (status, exit_code) = match exit_reason {
        ExitReason::LowBattery if low_battery_manuscript_saved => {
            ("Low battery.\nDraft saved. Powering off...", 42)
        }
        ExitReason::LowBattery => ("Low battery.\nDraft save failed. Powering off...", 42),
        ExitReason::ReturnToKobo => ("Returning to Kobo...\n\nRebooting cleanly...", 0),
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
    // Run destructors explicitly: the path below ends in
    // `std::process::exit`, which skips `Drop`.
    drop(app);
    let _ = Command::new("sync").status();
    thread::sleep(Duration::from_millis(300));

    // `EinkDisplay` owns the real fbdev mapping; release it explicitly
    // because `std::process::exit` below skips `Drop`.
    drop(fb);

    // Power and persistent-log handling belong to the launcher scripts
    // (start_momoji.sh / debug_momoji.sh). The binary only reports its exit
    // code: 0 = return to Kobo (reboot), 42 = low-battery poweroff.
    std::process::exit(exit_code);
}

#[cfg(test)]
#[path = "main/tests.rs"]
mod tests;
