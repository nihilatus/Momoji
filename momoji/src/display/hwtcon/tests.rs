use super::*;
use std::mem::{offset_of, size_of};

#[test]
fn hwtcon_rect_matches_device_abi() {
    assert_eq!(size_of::<HwtconRect>(), 16);
    assert_eq!(offset_of!(HwtconRect, top), 0);
    assert_eq!(offset_of!(HwtconRect, left), 4);
    assert_eq!(offset_of!(HwtconRect, width), 8);
    assert_eq!(offset_of!(HwtconRect, height), 12);
}

#[test]
fn hwtcon_marker_data_matches_device_abi() {
    assert_eq!(size_of::<HwtconUpdateMarkerData>(), 8);
    assert_eq!(offset_of!(HwtconUpdateMarkerData, update_marker), 0);
    assert_eq!(offset_of!(HwtconUpdateMarkerData, collision_test), 4);
}

#[test]
fn hwtcon_update_data_matches_device_abi() {
    assert_eq!(size_of::<HwtconUpdateData>(), 36);
    assert_eq!(offset_of!(HwtconUpdateData, update_region), 0);
    assert_eq!(offset_of!(HwtconUpdateData, waveform_mode), 16);
    assert_eq!(offset_of!(HwtconUpdateData, update_mode), 20);
    assert_eq!(offset_of!(HwtconUpdateData, update_marker), 24);
    assert_eq!(offset_of!(HwtconUpdateData, flags), 28);
    assert_eq!(offset_of!(HwtconUpdateData, dither_mode), 32);
}

#[test]
fn waveform_and_update_modes_map_to_hwtcon_values() {
    assert_eq!(HWTCON_WAVEFORM_MODE_DU, 1);
    assert_eq!(HWTCON_WAVEFORM_MODE_GC16, 2);
    assert_eq!(HWTCON_WAVEFORM_MODE_GL16, 3);
    assert_eq!(HWTCON_WAVEFORM_MODE_GLR16, 4);
    assert_eq!(HWTCON_WAVEFORM_MODE_A2, 6);
    assert_eq!(HWTCON_WAVEFORM_MODE_AUTO, 0x101);
    assert_eq!(UPDATE_MODE_PARTIAL, 0);
    assert_eq!(UPDATE_MODE_FULL, 1);

    assert_eq!(waveform_mode(Waveform::Du), HWTCON_WAVEFORM_MODE_DU);
    assert_eq!(waveform_mode(Waveform::A2), HWTCON_WAVEFORM_MODE_A2);
    assert_eq!(waveform_mode(Waveform::Gc16), HWTCON_WAVEFORM_MODE_GC16);
    assert_eq!(waveform_mode(Waveform::Auto), HWTCON_WAVEFORM_MODE_AUTO);
    assert_eq!(update_mode(true), UPDATE_MODE_FULL);
    assert_eq!(update_mode(false), UPDATE_MODE_PARTIAL);
    assert_eq!(FBIOGET_VSCREENINFO, 0x4600);
    assert_eq!(FBIOGET_FSCREENINFO, 0x4602);
    assert_eq!(HWTCON_SEND_UPDATE, 0x4024_462e);
    assert_eq!(HWTCON_WAIT_FOR_UPDATE_SUBMISSION, 0x4004_4637);
    assert_eq!(HWTCON_WAIT_FOR_UPDATE_COMPLETE, 0xc008_462f);
}

#[test]
fn update_marker_increments_and_skips_zero_on_wrap() {
    assert_eq!(next_update_marker(0), 1);
    assert_eq!(next_update_marker(8), 9);
    assert_eq!(next_update_marker(u32::MAX), 1);
}
