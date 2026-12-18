use momoji::app::{ExitReason, FramePerfBreakdown, RefreshMode, TickPerfBreakdown, WriterApp};
use momoji::bluetooth::mtk::MtkBluedroidBackend;
use momoji::bluetooth::{BluetoothService, BtCommand, SuspendAck};
use momoji::config::AppConfig;
use momoji::display::{EinkDisplay, Waveform};
use momoji::hardware::{self, BatteryTelemetry, DeviceState, KoboHardware};
use momoji::ime::{
    HardwareKeyStroke, JapaneseImeController, KeyCode, KkcDictionary, MozcMmapDictionary,
    UserDictionaryStore, ViterbiKkcEngine,
};
use momoji::input::{
    find_existing_keyboard, print_input_probe_report, spawn_input_watchers, InputEvent,
};
use momoji::render::SwashFontEngine;
use momoji::sys_util::{self, duration_us, perf_debug_enabled, perf_us_display, PerfMs};
use momoji::writer::DraftRepository;
use std::env;
use std::fmt::Write as _;
use std::io;
use std::path::{Component, Path, PathBuf};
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
const PERF_IDLE_SAMPLE_INTERVAL: Duration = Duration::from_secs(60);
static TERMINATION_REQUESTED: AtomicBool = AtomicBool::new(false);

fn bt_suspend_ack_timeout() -> Duration {
    if sys_util::env_flag_enabled(sys_util::ENV_BT_POWER_OFF_ON_SUSPEND) {
        BT_SUSPEND_POWER_OFF_ACK_TIMEOUT
    } else {
        BT_SUSPEND_ACK_TIMEOUT
    }
}

fn classify_stroke_for_perf(stroke: HardwareKeyStroke) -> &'static str {
    if stroke.ctrl || stroke.alt {
        return "shortcut";
    }
    match stroke.key {
        KeyCode::Up => "Up",
        KeyCode::Down => "Down",
        KeyCode::Left => "Left",
        KeyCode::Right => "Right",
        KeyCode::Home => "Home",
        KeyCode::End => "End",
        KeyCode::PageUp => "PageUp",
        KeyCode::PageDown => "PageDown",
        KeyCode::Backspace => "Backspace",
        KeyCode::ForwardDelete => "ForwardDelete",
        KeyCode::Enter => "Enter",
        KeyCode::Tab => "Tab",
        KeyCode::Space => "Space",
        KeyCode::Escape
        | KeyCode::F6
        | KeyCode::F7
        | KeyCode::F8
        | KeyCode::F9
        | KeyCode::F10
        | KeyCode::ZenkakuHankaku
        | KeyCode::Eisu
        | KeyCode::Muhenkan
        | KeyCode::Henkan
        | KeyCode::KatakanaHiragana
        | KeyCode::Kana => "ime_ctrl",
        _ => "char",
    }
}

fn format_perf_key_summary(labels: &[&'static str], touch_count: usize) -> String {
    if labels.is_empty() {
        return if touch_count > 0 {
            if touch_count == 1 {
                "touch".to_string()
            } else {
                format!("touch*{}", touch_count)
            }
        } else {
            "-".to_string()
        };
    }
    let mut out = String::new();
    let mut idx = 0usize;
    let mut groups = 0usize;
    while idx < labels.len() {
        let label = labels[idx];
        let mut run = 1usize;
        while idx + run < labels.len() && labels[idx + run] == label {
            run += 1;
        }
        if groups >= 4 {
            let _ = write!(out, ",+{}", labels.len() - idx);
            break;
        }
        if !out.is_empty() {
            out.push(',');
        }
        if run > 1 {
            let _ = write!(out, "{}*{}", label, run);
        } else {
            out.push_str(label);
        }
        idx += run;
        groups += 1;
    }
    if touch_count > 0 {
        let _ = write!(out, ",touch*{}", touch_count);
    }
    out
}

struct LoopPerfInput<'a> {
    kind: &'a str,
    batch_len: usize,
    key_summary: &'a str,
    key_dur: Duration,
    touch_dur: Duration,
}

fn log_frame_perf(
    input: &LoopPerfInput<'_>,
    tick_perf: Option<TickPerfBreakdown>,
    frame_perf: Option<FramePerfBreakdown>,
) {
    let mut line = format!(
        "[perf][frame] kind={} batch={} keys={} handle_key={}",
        input.kind,
        input.batch_len,
        input.key_summary,
        PerfMs(input.key_dur),
    );
    if input.touch_dur > Duration::ZERO {
        let _ = write!(line, " touch={}", PerfMs(input.touch_dur));
    }
    if let Some(tp) = tick_perf {
        let _ = write!(
            line,
            " tick={} refine={} ran={} rem={}",
            perf_us_display(tp.total_us),
            perf_us_display(tp.refine_us),
            tp.refine_ran,
            tp.refine_unmeasured_left,
        );
    }
    if let Some(fp) = frame_perf {
        let _ = write!(
            line,
            " render={} body={}({}) project={} dirty={} extract={} draw={} (blit={},ioctl={}) rects={} px={} mode={:?} full={}",
            perf_us_display(fp.total_us),
            perf_us_display(fp.body_us),
            fp.body_calls,
            perf_us_display(fp.project_us),
            perf_us_display(fp.dirty_us),
            perf_us_display(fp.extract_us),
            perf_us_display(fp.draw_us),
            perf_us_display(fp.blit_us),
            perf_us_display(fp.ioctl_us),
            fp.rects,
            fp.pixels,
            fp.mode,
            fp.full_screen,
        );
        if let Some(preserve) = fp.preserve_inactive {
            let _ = write!(line, " preserve={}", preserve);
        }
    } else {
        line.push_str(" render=none");
    }
    eprintln!("{}", line);
}

fn parse_proc_interrupts(text: &str) -> (u64, u64) {
    let mut lines = text.lines();
    let Some(header) = lines.next() else {
        return (0, 0);
    };
    let cpu_cols = header
        .split_whitespace()
        .filter(|tok| {
            tok.strip_prefix("CPU")
                .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        })
        .count();
    if cpu_cols == 0 {
        return (0, 0);
    }
    let mut total_irqs = 0u64;
    let mut timer_irqs = 0u64;
    for line in lines {
        let mut cols = line.split_whitespace();
        let Some(irq_label) = cols.next() else {
            continue;
        };
        let label_trimmed = irq_label.trim_end_matches(':');
        if label_trimmed.eq_ignore_ascii_case("Err") || label_trimmed.eq_ignore_ascii_case("MIS") {
            continue;
        }
        let mut row_sum = 0u64;
        let mut parsed_cols = 0usize;
        for _ in 0..cpu_cols {
            let Some(tok) = cols.next() else {
                break;
            };
            if let Ok(val) = tok.parse::<u64>() {
                row_sum = row_sum.saturating_add(val);
                parsed_cols += 1;
            } else {
                break;
            }
        }
        if parsed_cols == 0 {
            continue;
        }
        total_irqs = total_irqs.saturating_add(row_sum);
        let line_lower = line.to_ascii_lowercase();
        if label_trimmed == "LOC" || line_lower.contains("timer") || line_lower.contains("tick") {
            timer_irqs = timer_irqs.saturating_add(row_sum);
        }
    }
    (total_irqs, timer_irqs)
}

fn parse_proc_status_ctxt_switches(text: &str) -> (u64, u64) {
    let mut vol = 0u64;
    let mut nonvol = 0u64;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("voluntary_ctxt_switches:") {
            if let Ok(v) = rest.trim().parse::<u64>() {
                vol = vol.saturating_add(v);
            }
        } else if let Some(rest) = line.strip_prefix("nonvoluntary_ctxt_switches:") {
            if let Ok(v) = rest.trim().parse::<u64>() {
                nonvol = nonvol.saturating_add(v);
            }
        }
    }
    (vol, nonvol)
}

fn parse_proc_stat_cpu_ticks(text: &str) -> Option<u64> {
    let (_, after_comm) = text.rsplit_once(')')?;
    let mut fields = after_comm.split_whitespace();
    let utime = fields.nth(11)?.parse::<u64>().ok()?;
    let stime = fields.next()?.parse::<u64>().ok()?;
    Some(utime.saturating_add(stime))
}

fn read_proc_interrupts() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/interrupts").ok()?;
    Some(parse_proc_interrupts(&text))
}

fn read_process_ctxt_switches() -> Option<(u64, u64)> {
    let mut vol_total = 0u64;
    let mut nonvol_total = 0u64;
    let mut count = 0usize;
    if let Ok(entries) = std::fs::read_dir("/proc/self/task") {
        for entry in entries.flatten() {
            if let Ok(text) = std::fs::read_to_string(entry.path().join("status")) {
                let (v, nv) = parse_proc_status_ctxt_switches(&text);
                vol_total = vol_total.saturating_add(v);
                nonvol_total = nonvol_total.saturating_add(nv);
                count += 1;
            }
        }
    }
    if count > 0 {
        return Some((vol_total, nonvol_total));
    }
    let text = std::fs::read_to_string("/proc/self/status").ok()?;
    Some(parse_proc_status_ctxt_switches(&text))
}

fn read_process_cpu_ticks() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/stat").ok()?;
    parse_proc_stat_cpu_ticks(&text)
}

fn clock_ticks_per_sec() -> u64 {
    // SAFETY: `libc::sysconf(_SC_CLK_TCK)` is a thread-safe query taking only an integer constant.
    let raw = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    u64::try_from(raw).ok().filter(|&n| n > 0).unwrap_or(100)
}

#[derive(Clone, Copy)]
struct PerfIdleSample {
    irqs: Option<(u64, u64)>,
    ctxt: Option<(u64, u64)>,
    cpu_ticks: Option<u64>,
    bat: BatteryTelemetry,
}

impl PerfIdleSample {
    fn capture(hw: &KoboHardware) -> Self {
        Self {
            irqs: read_proc_interrupts(),
            ctxt: read_process_ctxt_switches(),
            cpu_ticks: read_process_cpu_ticks(),
            bat: hw.read_battery_telemetry(),
        }
    }
}

struct PerfIdleMonitor {
    started_at: Instant,
    last_input_at: Instant,
    last_sample_at: Instant,
    baseline: PerfIdleSample,
    prev: PerfIdleSample,
    loop_ticks_window: u64,
    idle_timeouts_window: u64,
    clk_tck: u64,
}

impl PerfIdleMonitor {
    fn new(hw: &KoboHardware, device_state: DeviceState) -> Self {
        let now = Instant::now();
        let initial = PerfIdleSample::capture(hw);
        let mut monitor = Self {
            started_at: now,
            last_input_at: now,
            last_sample_at: now,
            baseline: initial,
            prev: initial,
            loop_ticks_window: 0,
            idle_timeouts_window: 0,
            clk_tck: clock_ticks_per_sec(),
        };
        monitor.emit_sample("baseline", now, initial, device_state);
        monitor
    }

    fn record_loop_tick(&mut self, is_timeout: bool) {
        self.loop_ticks_window = self.loop_ticks_window.saturating_add(1);
        if is_timeout {
            self.idle_timeouts_window = self.idle_timeouts_window.saturating_add(1);
        }
    }

    fn note_input(&mut self, now: Instant) {
        self.last_input_at = now;
    }

    fn maybe_sample(&mut self, hw: &KoboHardware, device_state: DeviceState) {
        let now = Instant::now();
        if now.duration_since(self.last_sample_at) >= PERF_IDLE_SAMPLE_INTERVAL {
            let cur = PerfIdleSample::capture(hw);
            self.emit_sample("tick", now, cur, device_state);
        }
    }

    fn log_event(&mut self, reason: &str, hw: &KoboHardware, device_state: DeviceState) {
        let now = Instant::now();
        let cur = PerfIdleSample::capture(hw);
        self.emit_sample(reason, now, cur, device_state);
    }

    fn reset_after_wake(&mut self, hw: &KoboHardware, device_state: DeviceState) {
        let now = Instant::now();
        let cur = PerfIdleSample::capture(hw);
        self.prev = cur;
        self.last_sample_at = now;
        self.last_input_at = now;
        self.loop_ticks_window = 0;
        self.idle_timeouts_window = 0;
        self.emit_sample("wake", now, cur, device_state);
    }

    fn emit_sample(
        &mut self,
        reason: &str,
        now: Instant,
        cur: PerfIdleSample,
        device_state: DeviceState,
    ) {
        let up_s = now.duration_since(self.started_at).as_secs_f64();
        let idle_s = now.duration_since(self.last_input_at).as_secs_f64();
        let dt_s = now.duration_since(self.last_sample_at).as_secs_f64();
        let loop_hz = if dt_s > 0.0 {
            self.loop_ticks_window as f64 / dt_s
        } else {
            0.0
        };

        let cs_str = match (cur.ctxt, self.prev.ctxt) {
            (Some((v1, nv1)), Some((v0, nv0))) => {
                let dv = v1.saturating_sub(v0);
                let dnv = nv1.saturating_sub(nv0);
                let hz = if dt_s > 0.0 {
                    dv.saturating_add(dnv) as f64 / dt_s
                } else {
                    0.0
                };
                format!("{:.1}(vol={},nonvol={})", hz, dv, dnv)
            }
            _ => "n/a(vol=n/a,nonvol=n/a)".to_string(),
        };

        let cpu_ms_str = match (cur.cpu_ticks, self.prev.cpu_ticks) {
            (Some(c1), Some(c0)) => {
                let ms = c1.saturating_sub(c0).saturating_mul(1000) / self.clk_tck.max(1);
                ms.to_string()
            }
            _ => "n/a".to_string(),
        };

        let (sys_irq_str, timer_irq_str) = match (cur.irqs, self.prev.irqs) {
            (Some((tot1, tim1)), Some((tot0, tim0))) => {
                if dt_s > 0.0 {
                    (
                        format!("{:.1}", tot1.saturating_sub(tot0) as f64 / dt_s),
                        format!("{:.1}", tim1.saturating_sub(tim0) as f64 / dt_s),
                    )
                } else {
                    ("0.0".to_string(), "0.0".to_string())
                }
            }
            _ => ("n/a".to_string(), "n/a".to_string()),
        };

        let bat_str = if cur.bat.capacity_pct == 0xFF {
            "n/a (d=n/a)".to_string()
        } else if self.baseline.bat.capacity_pct == 0xFF {
            format!("{}% (d=n/a)", cur.bat.capacity_pct)
        } else {
            let delta = i16::from(cur.bat.capacity_pct) - i16::from(self.baseline.bat.capacity_pct);
            format!("{}% (d={:+})", cur.bat.capacity_pct, delta)
        };

        let uv_str = match cur.bat.voltage_uv {
            Some(uv) => match self.baseline.bat.voltage_uv {
                Some(base_uv) => format!("{} (d={:+})", uv, uv.saturating_sub(base_uv)),
                None => format!("{} (d=n/a)", uv),
            },
            None => "n/a (d=n/a)".to_string(),
        };

        let ua_str = match cur.bat.current_ua {
            Some(ua) => ua.to_string(),
            None => "n/a".to_string(),
        };

        eprintln!(
            "[perf][idle] reason={} up={:.1}s idle_for={:.1}s dt={:.1}s loop_hz={:.1} timeouts={} cs_hz={} cpu_ms={} sys_irq_hz={} timer_irq_hz={} bat={} chg={} uv={} ua={} fl={}%/{}%",
            reason,
            up_s,
            idle_s,
            dt_s,
            loop_hz,
            self.idle_timeouts_window,
            cs_str,
            cpu_ms_str,
            sys_irq_str,
            timer_irq_str,
            bat_str,
            cur.bat.is_charging,
            uv_str,
            ua_str,
            device_state.brightness,
            device_state.warmth,
        );

        self.prev = cur;
        self.last_sample_at = now;
        self.loop_ticks_window = 0;
        self.idle_timeouts_window = 0;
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

fn load_dictionary(ime_dir: &Path) -> io::Result<Box<dyn KkcDictionary + Send + Sync>> {
    let dict_path = ime_dir.join("momoji_mozc.bin");
    let conn_path = ime_dir.join("momoji_conn.bin");
    let dict = MozcMmapDictionary::open(&dict_path, &conn_path).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "required Mozc assets {} and {}: {}",
                dict_path.display(),
                conn_path.display(),
                error
            ),
        )
    })?;
    eprintln!(
        "[ime] mmap-loaded Mozc dictionary ({} POS entries)",
        dict.pos_count()
    );
    Ok(Box::new(dict))
}

/// Validates production assets without opening fbdev, input devices, D-Bus, or
/// any persistent user-data files. NickelMenu runs this before terminating Nickel.
fn validate_required_assets(base_dir: &Path) -> io::Result<()> {
    SwashFontEngine::load_from_dir_strict(&base_dir.join("assets/fonts"))?;
    load_dictionary(&base_dir.join("assets/ime"))?;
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
                "[assets] Required asset validation failed for {}: {}",
                base_dir.display(),
                error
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
    let fb = match EinkDisplay::open() {
        Ok(f) => f,
        Err(error) => {
            eprintln!("[display] Failed to initialize framebuffer: {}", error);
            std::process::exit(1);
        }
    };
    let fb_open_us = t_fb.map(|t| duration_us(t.elapsed())).unwrap_or(0);

    let mut hw = KoboHardware::detect();
    if probe_only {
        println!("[probe] Display screen: {}x{}", fb.width, fb.height);
        fb.print_probe_info();
        hw.print_probe_report();
        print_input_probe_report(fb.width, fb.height);
        let time_layout = sys_util::time_layout_snapshot();
        let fmt_opt = |value: Option<i64>| {
            value
                .map(|v| v.to_string())
                .unwrap_or_else(|| "unavailable".to_string())
        };
        let libc_wall = time_layout
            .libc_wall
            .map(|wall| {
                format!(
                    "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
                    wall.year, wall.month, wall.day, wall.hour, wall.minute, wall.second
                )
            })
            .unwrap_or_else(|| "unavailable".to_string());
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
    let fonts = match SwashFontEngine::load_from_dir_strict(&base_dir.join("assets/fonts")) {
        Ok(fonts) => fonts,
        Err(error) => {
            eprintln!("[assets] Cannot start Momoji: {}", error);
            eprintln!(
                "[assets] Install the full momoji-release package; no asset fallback is allowed"
            );
            std::process::exit(1);
        }
    };
    let fonts_us = t_fonts.map(|t| duration_us(t.elapsed())).unwrap_or(0);

    let t_dict = perf_enabled.then(Instant::now);
    let dict = match load_dictionary(&base_dir.join("assets/ime")) {
        Ok(dict) => dict,
        Err(error) => {
            eprintln!("[assets] Cannot start Momoji: {}", error);
            eprintln!(
                "[assets] Install the full momoji-release package; no asset fallback is allowed"
            );
            std::process::exit(1);
        }
    };
    let dict_us = t_dict.map(|t| duration_us(t.elapsed())).unwrap_or(0);

    let t_user_dict = perf_enabled.then(Instant::now);
    let user_store = UserDictionaryStore::open(&base_dir.join("dict"));
    let user_dict_us = t_user_dict.map(|t| duration_us(t.elapsed())).unwrap_or(0);

    let ime = JapaneseImeController::new(ViterbiKkcEngine::new(dict, user_store));

    let t_drafts = perf_enabled.then(Instant::now);
    let drafts = DraftRepository::open(base_dir.join("drafts"));
    let drafts_open_us = t_drafts.map(|t| duration_us(t.elapsed())).unwrap_or(0);

    let t_bt = perf_enabled.then(Instant::now);
    let bt = BluetoothService::spawn(Box::new(MtkBluedroidBackend::new()));
    let bt_spawn_us = t_bt.map(|t| duration_us(t.elapsed())).unwrap_or(0);

    let initial_kb_name = existing_keyboard.as_ref().map(|(name, _)| name.clone());
    schedule_startup_bluetooth(&bt, &config, existing_keyboard);

    let t_app_new = perf_enabled.then(Instant::now);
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
    let app_new_us = t_app_new.map(|t| duration_us(t.elapsed())).unwrap_or(0);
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

        // Wait up to 80ms for the first event, then coalesce all queued events before one E-Ink flush
        match input_rx.recv_timeout(Duration::from_millis(80)) {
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
    fn base_dir_policy_distinguishes_unset_empty_and_normal_paths() {
        assert_eq!(
            resolve_base_dir_from_value(None, BaseDirRequirement::DefaultAllowed),
            Ok(PathBuf::from(DEFAULT_BASE_DIR))
        );
        assert_eq!(
            resolve_base_dir_from_value(Some("relative/home"), BaseDirRequirement::DefaultAllowed),
            Ok(PathBuf::from("relative/home"))
        );
        for requirement in [
            BaseDirRequirement::DefaultAllowed,
            BaseDirRequirement::IsolatedWalProbe,
        ] {
            for empty in ["", "   "] {
                let error = resolve_base_dir_from_value(Some(empty), requirement)
                    .expect_err("an explicitly empty home must not select production data");
                assert!(error.contains(sys_util::ENV_HOME), "{error}");
                assert!(error.contains("set but empty"), "{error}");
            }
        }
    }

    #[test]
    fn wal_probe_base_dir_requires_an_isolated_absolute_path() {
        let unset = resolve_base_dir_from_value(None, BaseDirRequirement::IsolatedWalProbe)
            .expect_err("WAL probe must not use the production default");
        assert!(unset.contains(sys_util::ENV_HOME), "{unset}");
        assert!(unset.contains("isolated absolute"), "{unset}");

        let relative = resolve_base_dir_from_value(
            Some("tmp/momoji-acceptance"),
            BaseDirRequirement::IsolatedWalProbe,
        )
        .expect_err("WAL probe must require an absolute path");
        assert!(relative.contains("absolute"), "{relative}");

        let root = resolve_base_dir_from_value(Some("/"), BaseDirRequirement::IsolatedWalProbe)
            .expect_err("WAL probe must reject the filesystem root");
        assert!(root.contains("filesystem root"), "{root}");

        let isolated = PathBuf::from("/mnt/onboard/.adds/momoji-acceptance");
        assert_eq!(
            resolve_base_dir_from_value(
                Some("/mnt/onboard/.adds/./momoji-acceptance"),
                BaseDirRequirement::IsolatedWalProbe,
            ),
            Ok(isolated)
        );
    }

    #[test]
    fn wal_probe_base_dir_rejects_production_and_descendants_after_normalization() {
        for production in [
            DEFAULT_BASE_DIR,
            "/mnt/onboard/.adds/momoji/acceptance",
            "/mnt/onboard/.adds/./momoji",
            "/mnt/onboard/.adds/momoji-acceptance/../momoji",
        ] {
            let error =
                resolve_base_dir_from_value(Some(production), BaseDirRequirement::IsolatedWalProbe)
                    .expect_err("WAL probe must not write inside the production home");
            assert!(error.contains("production"), "{error}");
        }
    }

    #[test]
    fn asset_preflight_rejects_missing_assets_without_touching_user_data() {
        let root = env::temp_dir().join(format!(
            "momoji-asset-preflight-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let drafts = root.join("drafts");
        let dict = root.join("dict");
        std::fs::create_dir_all(&drafts).unwrap();
        std::fs::create_dir_all(&dict).unwrap();
        std::fs::write(drafts.join("draft_1.txt"), "原稿").unwrap();
        std::fs::write(dict.join("user_dict.tsv"), "よみ\t単語\n").unwrap();
        std::fs::write(dict.join("learned_freq.tsv"), "よみ\t単語\t1\n").unwrap();

        let error = validate_required_assets(&root)
            .expect_err("empty production asset directories must fail preflight");
        assert!(error.to_string().contains("required font"));
        assert_eq!(
            std::fs::read_to_string(drafts.join("draft_1.txt")).unwrap(),
            "原稿"
        );
        assert_eq!(
            std::fs::read_to_string(dict.join("user_dict.tsv")).unwrap(),
            "よみ\t単語\n"
        );
        assert_eq!(
            std::fs::read_to_string(dict.join("learned_freq.tsv")).unwrap(),
            "よみ\t単語\t1\n"
        );
        let _ = std::fs::remove_dir_all(root);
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

    #[test]
    fn parse_proc_interrupts_counts_total_and_timer_irqs() {
        let armv7_sample = "\
            CPU0       CPU1\n\
 16:      12345       6789     GIC-0  29 Level     arch_timer\n\
 17:        100          5     GIC-0  30 Edge      cyttsp5_mt\n\
IPI0:        50         60  Rescheduling interrupts\n\
Err:          9\n\
MIS:          4\n";
        assert_eq!(parse_proc_interrupts(armv7_sample), (19_349, 19_134));

        let x86_sample = "\
            CPU0       CPU1       CPU2\n\
  0:         10          0          0   IO-APIC   2-edge      timer\n\
LOC:       1000       2000       3000   Local timer interrupts\n\
Err:          1\n";
        assert_eq!(parse_proc_interrupts(x86_sample), (6_010, 6_010));
        assert_eq!(parse_proc_interrupts(""), (0, 0));
    }

    #[test]
    fn parse_proc_status_ctxt_switches_extracts_voluntary_and_nonvoluntary() {
        let status = "\
Name:\tmomoji\n\
State:\tS (sleeping)\n\
voluntary_ctxt_switches:\t142\n\
nonvoluntary_ctxt_switches:\t17\n";
        assert_eq!(parse_proc_status_ctxt_switches(status), (142, 17));
        assert_eq!(parse_proc_status_ctxt_switches("Name:\tempty\n"), (0, 0));
    }

    #[test]
    fn parse_proc_stat_cpu_ticks_handles_spaces_and_parens_in_comm() {
        let stat = "421 (momoji (v1) worker) S 1 421 421 0 -1 4194304 100 0 2 0 150 45 0 0 20 0 4 0 1234 0 0 0\n";
        assert_eq!(parse_proc_stat_cpu_ticks(stat), Some(195));
        assert_eq!(parse_proc_stat_cpu_ticks("broken line"), None);
    }

    #[test]
    fn classify_stroke_for_perf_redacts_text_and_keeps_categories() {
        assert_eq!(
            classify_stroke_for_perf(HardwareKeyStroke::simple(KeyCode::A)),
            "char"
        );
        assert_eq!(
            classify_stroke_for_perf(HardwareKeyStroke::simple(KeyCode::Num5)),
            "char"
        );
        assert_eq!(
            classify_stroke_for_perf(HardwareKeyStroke::simple(KeyCode::Comma)),
            "char"
        );
        assert_eq!(
            classify_stroke_for_perf(HardwareKeyStroke::with_mods(KeyCode::A, false, true, false)),
            "shortcut"
        );
        assert_eq!(
            classify_stroke_for_perf(HardwareKeyStroke::with_mods(
                KeyCode::PageDown,
                false,
                false,
                true
            )),
            "shortcut"
        );
        assert_eq!(
            classify_stroke_for_perf(HardwareKeyStroke::simple(KeyCode::Right)),
            "Right"
        );
        assert_eq!(
            classify_stroke_for_perf(HardwareKeyStroke::simple(KeyCode::Backspace)),
            "Backspace"
        );
        assert_eq!(
            classify_stroke_for_perf(HardwareKeyStroke::simple(KeyCode::Space)),
            "Space"
        );
        assert_eq!(
            classify_stroke_for_perf(HardwareKeyStroke::simple(KeyCode::Henkan)),
            "ime_ctrl"
        );
        assert_eq!(
            format_perf_key_summary(&["char", "char", "Right"], 0),
            "char*2,Right"
        );
        assert_eq!(format_perf_key_summary(&[], 1), "touch");
    }
}
