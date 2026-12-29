use crate::app::{FramePerfBreakdown, TickPerfBreakdown};
use crate::hardware::{BatteryTelemetry, DeviceState, HardwareBackend};
use crate::kernel::{HardwareKeyStroke, KeyCode};
use crate::sys_util::{perf_us_display, PerfMs};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

const PERF_IDLE_SAMPLE_INTERVAL: Duration = Duration::from_secs(60);

pub fn classify_stroke_for_perf(stroke: HardwareKeyStroke) -> &'static str {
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
        KeyCode::F1
        | KeyCode::F2
        | KeyCode::F3
        | KeyCode::F4
        | KeyCode::F5
        | KeyCode::F11
        | KeyCode::F12
        | KeyCode::KatakanaHiragana
        | KeyCode::LeftMeta => "shortcut",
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
        | KeyCode::Kana => "ime_ctrl",
        _ => "char",
    }
}

pub fn format_perf_key_summary(labels: &[&'static str], touch_count: usize) -> String {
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

pub struct LoopPerfInput<'a> {
    pub kind: &'a str,
    pub batch_len: usize,
    pub key_summary: &'a str,
    pub key_dur: Duration,
    pub touch_dur: Duration,
}

pub fn log_frame_perf(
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
    fn capture(hw: &impl HardwareBackend) -> Self {
        Self {
            irqs: read_proc_interrupts(),
            ctxt: read_process_ctxt_switches(),
            cpu_ticks: read_process_cpu_ticks(),
            bat: hw.read_battery_telemetry(),
        }
    }
}

pub struct PerfIdleMonitor {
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
    pub fn new(hw: &impl HardwareBackend, device_state: DeviceState) -> Self {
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

    pub fn record_loop_tick(&mut self, is_timeout: bool) {
        self.loop_ticks_window = self.loop_ticks_window.saturating_add(1);
        if is_timeout {
            self.idle_timeouts_window = self.idle_timeouts_window.saturating_add(1);
        }
    }

    pub fn note_input(&mut self, now: Instant) {
        self.last_input_at = now;
    }

    pub fn maybe_sample(&mut self, hw: &impl HardwareBackend, device_state: DeviceState) {
        let now = Instant::now();
        if now.duration_since(self.last_sample_at) >= PERF_IDLE_SAMPLE_INTERVAL {
            let cur = PerfIdleSample::capture(hw);
            self.emit_sample("tick", now, cur, device_state);
        }
    }

    pub fn log_event(
        &mut self,
        reason: &str,
        hw: &impl HardwareBackend,
        device_state: DeviceState,
    ) {
        let now = Instant::now();
        let cur = PerfIdleSample::capture(hw);
        self.emit_sample(reason, now, cur, device_state);
    }

    pub fn reset_after_wake(&mut self, hw: &impl HardwareBackend, device_state: DeviceState) {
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

#[cfg(test)]
mod tests;
