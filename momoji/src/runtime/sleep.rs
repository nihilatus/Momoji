use super::{termination_requested, KoboRuntimePlatform, RuntimePlatform, RuntimeTimings};
use crate::app::perf::{log_frame_perf, LoopPerfInput};
use crate::app::{ExitReason, RefreshMode, TeardownReason, WriterApp};
use crate::bluetooth::SuspendAck;
use crate::display::{DisplayBackend, DrawGrayRequest, EinkDisplay, Waveform};
use crate::hardware::{HardwareBackend, KoboHardware};
use crate::input::InputEvent;
use crate::sys_util::perf_debug_enabled;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

pub(crate) fn trim_tmp_log_if_needed(
    path: &Path,
    max_bytes: u64,
    keep_lines: usize,
) -> io::Result<()> {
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

/// Handles a single input event while holding in soft sleep.
/// Tracks keyboard attach/detach without issuing BT/UI side effects and returns
/// `true` when the power key requests waking up.
pub(crate) fn handle_soft_sleep_input_event(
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

pub fn run_sleep_cycle(
    app: &mut WriterApp,
    fb: &EinkDisplay,
    hw: &mut KoboHardware,
    input_rx: &mpsc::Receiver<InputEvent>,
    running: &AtomicBool,
) -> Instant {
    let mut platform = KoboRuntimePlatform;
    run_sleep_cycle_with(
        app,
        fb,
        hw,
        input_rx,
        running,
        &mut platform,
        RuntimeTimings::KOBO,
    )
}

pub(crate) fn run_sleep_cycle_with<D: DisplayBackend, H: HardwareBackend, P: RuntimePlatform>(
    app: &mut WriterApp,
    fb: &D,
    hw: &mut H,
    input_rx: &mpsc::Receiver<InputEvent>,
    running: &AtomicBool,
    platform: &mut P,
    timings: RuntimeTimings,
) -> Instant {
    eprintln!("[sleep] Entering Momoji sleep...");
    platform.trim_managed_log_if_needed();

    let _ = app.teardown_transient_modes(TeardownReason::Sleep);
    let sleep_flush = app.flush_and_save_draft_result(false);
    if !sleep_flush.manuscript_saved() {
        eprintln!(
            "[sleep] Manuscript flush failed ({:?}); aborting suspend to protect unsaved data",
            sleep_flush.manuscript
        );
        app.set_notice("保存失敗のため休眠を中止しました");
        app.render_and_flush(fb, RefreshMode::QualityGc16);
        return Instant::now() + timings.wake_cooldown;
    }

    let saved_fl = hw.suspend_frontlight();
    app.invalidate_display_state();
    let sleep_pixels = app.render_sleep_screen();
    let (fb_w, fb_h) = (fb.width(), fb.height());
    let expected_len = usize::from(fb_w) * usize::from(fb_h);
    if sleep_pixels.len() == expected_len {
        if let Err(error) = fb.draw_gray(DrawGrayRequest::full_screen(
            &sleep_pixels,
            fb_w,
            fb_h,
            Waveform::Gc16,
            true,
        )) {
            eprintln!("[sleep] Status screen update failed: {}", error);
        }
    } else {
        eprintln!(
            "[sleep] Status screen pixel length mismatch: expected {}, got {}",
            expected_len,
            sleep_pixels.len()
        );
    }
    if let Err(error) = fb.wait_for_complete() {
        eprintln!("[sleep] Display update did not complete cleanly: {}", error);
    }

    // Synchronously stop BT discovery / cancel any in-flight D-Bus ops before suspending SoC
    let suspend_ack = app
        .bt_mut()
        .prepare_suspend(platform.bt_suspend_ack_timeout());
    app.reset_pairing_modal_state();
    if suspend_ack != SuspendAck::Acked {
        eprintln!(
            "[bt-suspend] Proceeding to sleep without full ACK ({:?}); wake will reconcile state",
            suspend_ack
        );
    }

    platform.sync_filesystem();
    if !timings.pre_suspend_settle.is_zero() {
        thread::sleep(timings.pre_suspend_settle);
    }

    match hw.suspend_to_ram() {
        Ok(()) => {
            eprintln!("[sleep] Woke from kernel suspend-to-RAM");
        }
        Err(e) => {
            eprintln!(
                "[sleep] Kernel suspend-to-RAM unavailable ({}), holding in soft sleep",
                e
            );
            hold_soft_sleep(app, hw, input_rx, running, timings);
        }
    }

    if termination_requested() || !running.load(Ordering::Relaxed) || app.exit_requested() {
        return Instant::now() + timings.wake_cooldown;
    }

    if !timings.post_wake_settle.is_zero() {
        thread::sleep(timings.post_wake_settle);
    }
    // Give the input hotplug watcher one bounded pass to re-register real readers, then discard
    // pre-sleep / teardown input events so disconnect noise does not trigger a spurious retry.
    if !timings.post_wake_hotplug_wait.is_zero() {
        thread::sleep(timings.post_wake_hotplug_wait);
    }
    while input_rx.try_recv().is_ok() {}

    let existing_keyboard = platform.find_existing_keyboard(fb_w, fb_h);
    app.set_active_keyboard_name(existing_keyboard.as_ref().map(|(name, _)| name.clone()));
    app.clear_transient_notice();
    app.reset_pairing_modal_state();

    platform.sync_kernel_timezone("wake");
    app.set_device_state(hw.read_state());
    if app.device_state().is_low_battery_exit() {
        eprintln!(
            "[battery] Low battery on wake ({}%, not charging) — exiting...",
            app.device_state().battery_pct
        );
        app.request_exit(ExitReason::LowBattery);
    } else {
        app.drafts_mut().reset_backup_cycle();
        hw.resume_frontlight(saved_fl);
        app.set_device_state(hw.read_state());
        let evdev_connected = existing_keyboard
            .as_ref()
            .map(|(_, is_uhid)| *is_uhid)
            .unwrap_or(false);
        eprintln!(
            "[wake] Post-wake keyboard probe: existing={existing_keyboard:?} evdev_connected={evdev_connected}"
        );
        app.bt_mut().notify_wake(evdev_connected);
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

    Instant::now() + timings.wake_cooldown
}

fn hold_soft_sleep<H: HardwareBackend>(
    app: &mut WriterApp,
    hw: &mut H,
    input_rx: &mpsc::Receiver<InputEvent>,
    running: &AtomicBool,
    timings: RuntimeTimings,
) {
    let mut last_battery_check = Instant::now();
    let mut retry_step = 1usize;
    let mut suspend_failures = 0usize;
    let initial_retry = timings.soft_sleep_retry_secs.first().copied().unwrap_or(15);
    let mut next_suspend_retry = Instant::now() + Duration::from_secs(initial_retry);
    while running.load(Ordering::Relaxed) && !termination_requested() && !app.exit_requested() {
        match input_rx.recv_timeout(timings.soft_sleep_poll_timeout) {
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

        if last_battery_check.elapsed() >= timings.soft_sleep_battery_check_interval {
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
            match hw.suspend_to_ram() {
                Ok(()) => {
                    eprintln!("[sleep] Woke from kernel suspend-to-RAM (after soft-sleep retry)");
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
                    let max_idx = timings.soft_sleep_retry_secs.len().saturating_sub(1);
                    let retry_secs = timings.soft_sleep_retry_secs[retry_step.min(max_idx)];
                    retry_step = (retry_step + 1).min(max_idx);
                    next_suspend_retry = Instant::now() + Duration::from_secs(retry_secs);
                }
            }
        }
    }
}
