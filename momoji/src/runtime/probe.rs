use crate::display::DisplayBackend;
use crate::hardware::HardwareBackend;
use crate::input::print_input_probe_report;
use crate::sys_util;

#[expect(
    clippy::print_stdout,
    reason = "--probe-hw output intentionally uses stdout"
)]
pub fn run_probe_hw<D: DisplayBackend + ?Sized, H: HardwareBackend + ?Sized>(fb: &D, hw: &H) {
    let width = fb.width();
    let height = fb.height();
    println!("[probe] Display screen: {}x{}", width, height);
    fb.print_probe_info();
    hw.print_probe_report();
    print_input_probe_report(width, height);
    let time_layout = sys_util::time_layout_snapshot();
    let fmt_opt = |v: Option<i64>| v.map_or_else(|| "unavailable".to_string(), |x| x.to_string());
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
}
