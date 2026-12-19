use super::*;
use std::mem::{offset_of, size_of};

// Test helper mirroring the framebuffer geometry/channel fields.
#[allow(clippy::too_many_arguments)]
fn info32(
    xres: usize,
    yres: usize,
    xoffset: usize,
    yoffset: usize,
    line_length: usize,
    red: Channel,
    green: Channel,
    blue: Channel,
    transp: Channel,
) -> BlitInfo {
    BlitInfo {
        xres,
        yres,
        xoffset,
        yoffset,
        line_length,
        bits_per_pixel: 32,
        red,
        green,
        blue,
        transp,
    }
}

#[test]
fn fb_var_screeninfo_matches_linux_uapi_layout() {
    assert_eq!(size_of::<FbVarScreenInfo>(), 160);
    assert_eq!(offset_of!(FbVarScreenInfo, red), 32);
    assert_eq!(offset_of!(FbVarScreenInfo, transp), 68);
    assert_eq!(offset_of!(FbVarScreenInfo, rotate), 136);
    assert_eq!(offset_of!(FbVarScreenInfo, reserved), 144);
}

#[test]
fn fb_fix_screeninfo_matches_native_linux_uapi_layout() {
    if size_of::<libc::c_ulong>() == 8 {
        assert_eq!(size_of::<FbFixScreenInfo>(), 80);
        assert_eq!(offset_of!(FbFixScreenInfo, smem_len), 24);
        assert_eq!(offset_of!(FbFixScreenInfo, line_length), 48);
        assert_eq!(offset_of!(FbFixScreenInfo, mmio_start), 56);
    } else {
        assert_eq!(size_of::<FbFixScreenInfo>(), 68);
        assert_eq!(offset_of!(FbFixScreenInfo, smem_len), 20);
        assert_eq!(offset_of!(FbFixScreenInfo, line_length), 44);
        assert_eq!(offset_of!(FbFixScreenInfo, mmio_start), 48);
    }
}

#[test]
fn blits_rgba_and_bgra_pixels_using_channel_offsets() {
    let rgba = info32(
        1,
        1,
        0,
        0,
        4,
        Channel {
            offset: 0,
            length: 8,
            msb_right: 0,
        },
        Channel {
            offset: 8,
            length: 8,
            msb_right: 0,
        },
        Channel {
            offset: 16,
            length: 8,
            msb_right: 0,
        },
        Channel {
            offset: 24,
            length: 8,
            msb_right: 0,
        },
    );
    let mut framebuffer = [0; 4];
    blit_gray(&mut framebuffer, rgba, &[0x35], 1, 1, 0, 0).unwrap();
    assert_eq!(framebuffer, [0x35, 0x35, 0x35, 0xff]);

    let bgra = info32(
        1,
        1,
        0,
        0,
        4,
        Channel {
            offset: 16,
            length: 8,
            msb_right: 0,
        },
        Channel {
            offset: 8,
            length: 8,
            msb_right: 0,
        },
        Channel {
            offset: 0,
            length: 8,
            msb_right: 0,
        },
        Channel {
            offset: 24,
            length: 8,
            msb_right: 0,
        },
    );
    framebuffer.fill(0);
    blit_gray(&mut framebuffer, bgra, &[0x35], 1, 1, 0, 0).unwrap();
    assert_eq!(framebuffer, [0x35, 0x35, 0x35, 0xff]);
}

#[test]
fn blits_8bpp_with_offsets_and_padded_stride() {
    let info = BlitInfo {
        xres: 2,
        yres: 2,
        xoffset: 1,
        yoffset: 1,
        line_length: 5,
        bits_per_pixel: 8,
        ..BlitInfo::default()
    };
    let mut framebuffer = [0; 20];
    blit_gray(&mut framebuffer, info, &[7, 8, 9, 10], 2, 2, 0, 0).unwrap();
    assert_eq!(&framebuffer[6..8], &[7, 8]);
    assert_eq!(&framebuffer[11..13], &[9, 10]);
}

#[test]
fn blits_32bpp_with_offsets_and_padded_stride() {
    let info = info32(
        2,
        2,
        1,
        1,
        12,
        Channel {
            offset: 0,
            length: 8,
            msb_right: 0,
        },
        Channel {
            offset: 8,
            length: 8,
            msb_right: 0,
        },
        Channel {
            offset: 16,
            length: 8,
            msb_right: 0,
        },
        Channel {
            offset: 24,
            length: 8,
            msb_right: 0,
        },
    );
    let mut framebuffer = [0; 48];
    blit_gray(&mut framebuffer, info, &[1, 2, 3, 4], 2, 2, 0, 0).unwrap();
    assert_eq!(&framebuffer[16..24], &[1, 1, 1, 255, 2, 2, 2, 255]);
    assert_eq!(&framebuffer[28..36], &[3, 3, 3, 255, 4, 4, 4, 255]);
}

#[test]
fn clips_rectangles_and_skips_fully_outside_updates() {
    let info = BlitInfo {
        xres: 3,
        yres: 2,
        line_length: 3,
        bits_per_pixel: 8,
        ..BlitInfo::default()
    };
    let mut framebuffer = [0; 6];
    let clipped = blit_gray(&mut framebuffer, info, &[1, 2, 3, 4], 2, 2, 2, 1)
        .unwrap()
        .unwrap();
    assert_eq!(
        clipped,
        ClippedRect {
            x: 2,
            y: 1,
            width: 1,
            height: 1
        }
    );
    assert_eq!(framebuffer[5], 1);
    assert_eq!(
        blit_gray(&mut framebuffer, info, &[1], 1, 1, 8, 8).unwrap(),
        None
    );
    assert_eq!(
        blit_gray(&mut framebuffer, info, &[1], 1, 1, 3, 0).unwrap(),
        None
    );
}

#[test]
fn rejects_short_input_and_invalid_destination_layout() {
    let info = BlitInfo {
        xres: 2,
        yres: 2,
        line_length: 2,
        bits_per_pixel: 8,
        ..BlitInfo::default()
    };
    let mut framebuffer = [0; 4];
    assert_eq!(
        blit_gray(&mut framebuffer, info, &[1, 2, 3], 2, 2, 0, 0),
        Err(DisplayError::InvalidBuffer)
    );
    assert_eq!(
        blit_gray(&mut [], info, &[1], 1, 1, 0, 0),
        Err(DisplayError::InvalidLayout)
    );

    let bad_bpp = BlitInfo {
        bits_per_pixel: 16,
        ..info
    };
    assert_eq!(
        blit_gray(&mut framebuffer, bad_bpp, &[1], 1, 1, 0, 0),
        Err(DisplayError::InvalidLayout)
    );

    let bad_channel = info32(
        1,
        1,
        0,
        0,
        4,
        Channel {
            offset: 30,
            length: 8,
            msb_right: 0,
        },
        Channel::default(),
        Channel::default(),
        Channel::default(),
    );
    assert_eq!(
        blit_gray(&mut framebuffer, bad_channel, &[1], 1, 1, 0, 0),
        Err(DisplayError::InvalidLayout)
    );

    assert_eq!(
        blit_gray(&mut framebuffer, info, &[1], 1, 1, 0, 0),
        Ok(Some(ClippedRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1
        }))
    );
}
