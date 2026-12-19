use super::Waveform;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HwtconRect {
    pub top: u32,
    pub left: u32,
    pub width: u32,
    pub height: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HwtconUpdateMarkerData {
    pub update_marker: u32,
    pub collision_test: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HwtconUpdateData {
    pub update_region: HwtconRect,
    pub waveform_mode: u32,
    pub update_mode: u32,
    pub update_marker: u32,
    pub flags: u32,
    pub dither_mode: u32,
}

pub const FBIOGET_VSCREENINFO: u32 = 0x4600;
pub const FBIOGET_FSCREENINFO: u32 = 0x4602;
pub const HWTCON_SEND_UPDATE: u32 = 0x4024_462e;
#[allow(dead_code)] // hwtcon ABI constant kept for parity with the kernel header
pub const HWTCON_WAIT_FOR_UPDATE_SUBMISSION: u32 = 0x4004_4637;
pub const HWTCON_WAIT_FOR_UPDATE_COMPLETE: u32 = 0xc008_462f;

pub const HWTCON_WAVEFORM_MODE_DU: u32 = 1;
pub const HWTCON_WAVEFORM_MODE_GC16: u32 = 2;
#[allow(dead_code)] // hwtcon waveform ABI value reserved for future partial refreshes
pub const HWTCON_WAVEFORM_MODE_GL16: u32 = 3;
#[allow(dead_code)] // hwtcon waveform ABI value reserved for future partial refreshes
pub const HWTCON_WAVEFORM_MODE_GLR16: u32 = 4;
pub const HWTCON_WAVEFORM_MODE_A2: u32 = 6;
pub const HWTCON_WAVEFORM_MODE_AUTO: u32 = 0x101;
pub const UPDATE_MODE_PARTIAL: u32 = 0;
pub const UPDATE_MODE_FULL: u32 = 1;

pub fn waveform_mode(waveform: Waveform) -> u32 {
    match waveform {
        Waveform::Du => HWTCON_WAVEFORM_MODE_DU,
        Waveform::A2 => HWTCON_WAVEFORM_MODE_A2,
        Waveform::Gc16 => HWTCON_WAVEFORM_MODE_GC16,
        Waveform::Auto => HWTCON_WAVEFORM_MODE_AUTO,
    }
}

pub fn update_mode(is_flashing: bool) -> u32 {
    if is_flashing {
        UPDATE_MODE_FULL
    } else {
        UPDATE_MODE_PARTIAL
    }
}

pub fn next_update_marker(marker: u32) -> u32 {
    marker.wrapping_add(1).max(1)
}

#[cfg(test)]
mod tests;
