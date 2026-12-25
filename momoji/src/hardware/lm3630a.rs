use super::FrontlightSnapshot;
use std::path::Path;

const LM3630A_MAX_LEDA: i32 = 251;
const LM3630A_MAX_LEDB: i32 = 254;
const LM3630A_MAX_RELATIVE_CURRENT: f64 = 1.08;

const LM3630A_ANCHORS: [(u8, f64, f64); 6] = [
    (1, 48.0, 54.0),
    (10, 130.0, 131.0),
    (30, 178.0, 180.0),
    (50, 202.0, 205.0),
    (70, 221.0, 224.0),
    (100, 251.0, 254.0),
];

pub fn relative_total_current(leda: i32, ledb: i32) -> f64 {
    let ia = if leda > 0 {
        ((leda as f64 - LM3630A_MAX_LEDA as f64) / 36.0).exp()
    } else {
        0.0
    };
    let ib = if ledb > 0 {
        ((ledb as f64 - LM3630A_MAX_LEDB as f64) / 36.0).exp()
    } else {
        0.0
    };
    ia + ib
}

/// Clamps raw LM3630A channel values to hardware limits and ensures
/// `relative_total_current(leda, ledb) <= 1.08`.
///
/// Inputs already within budget are returned unchanged. When over budget, both
/// channels are stepped down equally in log-current space to preserve their
/// color-temperature ratio.
pub(super) fn clamp_lm3630a_channels(
    leda: i32,
    ledb: i32,
    max_leda: i32,
    max_ledb: i32,
) -> (i32, i32) {
    let mut leda = leda.clamp(0, LM3630A_MAX_LEDA.min(max_leda.max(0)));
    let mut ledb = ledb.clamp(0, LM3630A_MAX_LEDB.min(max_ledb.max(0)));
    let total = relative_total_current(leda, ledb);
    if total <= LM3630A_MAX_RELATIVE_CURRENT {
        return (leda, ledb);
    }
    let step = (36.0 * (total / LM3630A_MAX_RELATIVE_CURRENT).ln())
        .ceil()
        .max(1.0) as i32;
    if leda > 0 {
        leda = (leda - step).max(0);
    }
    if ledb > 0 {
        ledb = (ledb - step).max(0);
    }
    while relative_total_current(leda, ledb) > LM3630A_MAX_RELATIVE_CURRENT {
        if leda > 0 {
            leda -= 1;
        }
        if ledb > 0 && relative_total_current(leda, ledb) > LM3630A_MAX_RELATIVE_CURRENT {
            ledb -= 1;
        }
        if leda == 0 && ledb == 0 {
            break;
        }
    }
    (leda, ledb)
}

pub(super) fn lm3630a_mix(
    brightness_pct: u8,
    warmth_pct: u8,
    max_leda: i32,
    max_ledb: i32,
) -> (i32, i32) {
    if brightness_pct == 0 {
        return (0, 0);
    }

    let x = (brightness_pct.min(100) as f64).ln();
    let (a0, b0) = if brightness_pct <= LM3630A_ANCHORS[0].0 {
        (LM3630A_ANCHORS[0].1, LM3630A_ANCHORS[0].2)
    } else if brightness_pct >= LM3630A_ANCHORS[LM3630A_ANCHORS.len() - 1].0 {
        let last = LM3630A_ANCHORS[LM3630A_ANCHORS.len() - 1];
        (last.1, last.2)
    } else {
        let pair = LM3630A_ANCHORS
            .windows(2)
            .find(|pair| brightness_pct >= pair[0].0 && brightness_pct <= pair[1].0)
            .expect("brightness lies between empirical anchors");
        let x0 = (pair[0].0 as f64).ln();
        let x1 = (pair[1].0 as f64).ln();
        let fraction = (x - x0) / (x1 - x0);
        (
            pair[0].1 + (pair[1].1 - pair[0].1) * fraction,
            pair[0].2 + (pair[1].2 - pair[0].2) * fraction,
        )
    };

    let t = warmth_pct.min(100) as f64 / 100.0;
    let leda = if warmth_pct >= 100 {
        0
    } else {
        (a0 + 36.0 * (1.0 - t).ln()).round().clamp(0.0, a0) as i32
    };
    let ledb = if warmth_pct == 0 {
        0
    } else {
        (b0 + 36.0 * t.ln()).round().clamp(0.0, b0) as i32
    };
    clamp_lm3630a_channels(leda, ledb, max_leda, max_ledb)
}

pub(super) fn infer_warmth_pct(leda: i32, ledb: i32) -> u8 {
    if ledb <= 0 {
        return 0;
    }
    if leda <= 0 {
        return 100;
    }
    let ia = ((leda as f64 - 251.0) / 36.0).exp();
    let ib = ((ledb as f64 - 254.0) / 36.0).exp();
    (100.0 * ib / (ia + ib)).round().clamp(0.0, 100.0) as u8
}

pub(super) fn snapshot_lm3630a_raw(
    snap: FrontlightSnapshot,
    max_leda: i32,
    max_ledb: i32,
) -> (i32, i32, i32) {
    let led = snap
        .led_raw
        .or(snap.brightness_raw)
        .unwrap_or(snap.brightness_pct as i32);
    if led <= 0 {
        return (0, 0, 0);
    }
    let (mix_a, mix_b) = lm3630a_mix(snap.brightness_pct, snap.warmth_pct, max_leda, max_ledb);
    let (leda, ledb) = clamp_lm3630a_channels(
        snap.leda_raw.unwrap_or(mix_a),
        snap.ledb_raw.unwrap_or(mix_b),
        max_leda,
        max_ledb,
    );
    (led, leda, ledb)
}

pub(super) struct Lm3630aChannelPaths<'a> {
    pub led: &'a Path,
    pub leda: &'a Path,
    pub ledb: &'a Path,
}

pub(super) struct Lm3630aWriteSpec {
    pub current_led: i32,
    pub target_led: i32,
    pub target_leda: i32,
    pub target_ledb: i32,
    pub force_led: bool,
}

pub(super) fn write_lm3630a_ordered<F>(
    paths: Lm3630aChannelPaths<'_>,
    spec: Lm3630aWriteSpec,
    mut write: F,
) -> bool
where
    F: FnMut(&Path, i32) -> std::io::Result<()>,
{
    let mut success = true;
    let mut apply = |path: &Path, value: i32| {
        if let Err(error) = write(path, value) {
            eprintln!(
                "[hw] Failed writing raw={} to {}: {}",
                value,
                path.display(),
                error
            );
            success = false;
        }
    };

    if spec.target_led <= 0 {
        apply(paths.leda, 0);
        apply(paths.ledb, 0);
        apply(paths.led, 0);
    } else {
        let (leda, ledb) = clamp_lm3630a_channels(
            spec.target_leda,
            spec.target_ledb,
            LM3630A_MAX_LEDA,
            LM3630A_MAX_LEDB,
        );
        if spec.force_led || spec.current_led != spec.target_led {
            apply(paths.led, spec.target_led);
        }
        apply(paths.leda, leda);
        apply(paths.ledb, ledb);
    }
    success
}
