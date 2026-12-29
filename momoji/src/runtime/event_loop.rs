use super::perf::{
    classify_stroke_for_perf, format_perf_key_summary, log_frame_perf, LoopPerfInput,
    PerfIdleMonitor,
};
use super::sleep::run_sleep_cycle_with;
use super::{termination_requested, KoboRuntimePlatform, RuntimePlatform, RuntimeTimings};
use crate::app::{ExitReason, RefreshMode, WriterApp};
use crate::display::{DisplayBackend, EinkDisplay};
use crate::hardware::{HardwareBackend, KoboHardware};
use crate::input::InputEvent;
use crate::sys_util::perf_us_display;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub struct EventLoopConfig {
    pub timings: RuntimeTimings,
    pub perf_enabled: bool,
}

pub fn run_event_loop(
    app: &mut WriterApp,
    fb: &EinkDisplay,
    hw: &mut KoboHardware,
    input_rx: &mpsc::Receiver<InputEvent>,
    running: &AtomicBool,
    perf_enabled: bool,
) {
    let mut platform = KoboRuntimePlatform;
    run_event_loop_with(
        app,
        fb,
        hw,
        input_rx,
        running,
        &mut platform,
        EventLoopConfig {
            timings: RuntimeTimings::KOBO,
            perf_enabled,
        },
    );
}

pub fn run_event_loop_with<D: DisplayBackend, H: HardwareBackend, P: RuntimePlatform>(
    app: &mut WriterApp,
    fb: &D,
    hw: &mut H,
    input_rx: &mpsc::Receiver<InputEvent>,
    running: &AtomicBool,
    platform: &mut P,
    config: EventLoopConfig,
) {
    let EventLoopConfig {
        timings,
        perf_enabled,
    } = config;
    let mut idle_monitor = perf_enabled.then(|| PerfIdleMonitor::new(hw, app.device_state()));
    let mut last_battery_check = Instant::now();
    let mut wake_cooldown_until: Option<Instant> = None;

    while running.load(Ordering::Relaxed) && !app.exit_requested() && !termination_requested() {
        let mut pending_refresh = RefreshMode::None;
        let mut batch_len = 0usize;
        let mut key_labels: Vec<&'static str> = Vec::new();
        let mut touch_count = 0usize;
        let mut key_dur = Duration::ZERO;
        let mut touch_dur = Duration::ZERO;

        // Wait up to 80ms when active work/timers are pending (500ms when idle),
        // then coalesce all queued events before one E-Ink flush.
        let recv_timeout = if app.needs_fast_timer_tick() {
            timings.main_loop_active_timeout
        } else {
            timings.main_loop_idle_timeout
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
                            pending_refresh =
                                pending_refresh.merge(app.handle_key_stroke_with_hw(stroke, hw));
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
                            pending_refresh = pending_refresh.merge(app.handle_touch_tap(x, y, hw));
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
                        mon.log_event("sleep", hw, app.device_state());
                    }
                    wake_cooldown_until = Some(run_sleep_cycle_with(
                        app, fb, hw, input_rx, running, platform, timings,
                    ));
                    if let Some(mon) = idle_monitor.as_mut() {
                        mon.reset_after_wake(hw, app.device_state());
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

        if last_battery_check.elapsed() >= timings.battery_poll_interval {
            let new_state = hw.read_state();
            if new_state != app.device_state() {
                app.set_device_state(new_state);
                pending_refresh = pending_refresh.merge(RefreshMode::QualityGc16);
            }
            if app
                .device_state()
                .is_low_battery_exit_below(platform.capabilities().low_battery_exit_pct)
            {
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
            app.render_and_flush(fb, pending_refresh);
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
                mon.maybe_sample(hw, app.device_state());
            }
        }
    }

    if let Some(mon) = idle_monitor.as_mut() {
        mon.log_event("exit", hw, app.device_state());
    }
}
