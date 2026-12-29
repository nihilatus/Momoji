use super::{KoboRuntimePlatform, RuntimePlatform, RuntimeTimings};
use crate::app::{ExitReason, TeardownReason, WriterApp};
use crate::display::{DisplayBackend, DrawGrayRequest, EinkDisplay, Waveform};
use crate::hardware::{HardwareBackend, KoboHardware};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

pub fn run_shutdown(
    app: WriterApp,
    fb: &EinkDisplay,
    hw: &mut KoboHardware,
    running: &AtomicBool,
) -> i32 {
    let mut platform = KoboRuntimePlatform;
    run_shutdown_with(app, fb, hw, running, &mut platform, RuntimeTimings::KOBO)
}

pub fn run_shutdown_with<D: DisplayBackend, H: HardwareBackend, P: RuntimePlatform>(
    mut app: WriterApp,
    fb: &D,
    hw: &mut H,
    running: &AtomicBool,
    platform: &mut P,
    timings: RuntimeTimings,
) -> i32 {
    if app.exit_reason().is_none() {
        app.request_exit(ExitReason::ReturnToKobo);
    }

    // Clean shutdown: tear down transient modes and quiesce Bluetooth before stopping its worker.
    running.store(false, Ordering::SeqCst);
    let _ = app.teardown_transient_modes(TeardownReason::Shutdown);
    let shutdown_flush = app.flush_and_save_draft_result(false);
    let mut final_shutdown_flush = shutdown_flush.clone();
    if !final_shutdown_flush.manuscript_saved() {
        // Critical persistence is bounded: one initial attempt plus two short retries.
        for attempt in 1..=2 {
            if !timings.shutdown_retry_delay.is_zero() {
                thread::sleep(timings.shutdown_retry_delay);
            }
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
    app.drafts_mut().flush_index_best_effort();
    let caps = platform.capabilities();
    if caps.has_bluetooth {
        app.bt_mut().shutdown(platform.bt_suspend_ack_timeout());
    }
    hw.restore_initial_frontlight();

    let exit_reason = app.exit_reason().unwrap_or(ExitReason::ReturnToKobo);
    let low_battery_manuscript_saved =
        matches!(exit_reason, ExitReason::LowBattery) && final_shutdown_flush.manuscript_saved();
    let (status, exit_code) = match exit_reason {
        ExitReason::LowBattery if low_battery_manuscript_saved => (
            crate::locale::active::STATUS_LOW_BATTERY_SAVED.to_string(),
            42,
        ),
        ExitReason::LowBattery => (
            crate::locale::active::STATUS_LOW_BATTERY_SAVE_FAILED.to_string(),
            42,
        ),
        ExitReason::ReturnToKobo => (
            crate::locale::active::format_returning_to_home(caps.device_name),
            0,
        ),
    };
    eprintln!(
        "[momoji] Exit reason={:?}, Bluetooth activated={}",
        exit_reason,
        app.bt().was_activated()
    );
    eprintln!("[momoji] {}", status.replace('\n', " "));
    let status_pixels = app.render_status_screen(&status);
    let (fb_w, fb_h) = (fb.width(), fb.height());
    let expected_pixels = usize::from(fb_w) * usize::from(fb_h);
    if status_pixels.len() == expected_pixels {
        if let Err(error) = fb.draw_gray(DrawGrayRequest::full_screen(
            &status_pixels,
            fb_w,
            fb_h,
            Waveform::Gc16,
            true,
        )) {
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
    // Run destructors explicitly: callers may end in `std::process::exit`,
    // which skips `Drop`.
    drop(app);
    platform.sync_filesystem();
    if !timings.shutdown_sync_settle.is_zero() {
        thread::sleep(timings.shutdown_sync_settle);
    }
    exit_code
}
