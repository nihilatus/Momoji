use super::*;
use crate::kernel::{HardwareKeyStroke, KeyCode};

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
    for key in [
        KeyCode::F1,
        KeyCode::F5,
        KeyCode::F12,
        KeyCode::KatakanaHiragana,
        KeyCode::LeftMeta,
    ] {
        assert_eq!(
            classify_stroke_for_perf(HardwareKeyStroke::simple(key)),
            "shortcut",
            "key={key:?}"
        );
    }
    assert_eq!(
        format_perf_key_summary(&["char", "char", "Right"], 0),
        "char*2,Right"
    );
    assert_eq!(format_perf_key_summary(&[], 1), "touch");
}
