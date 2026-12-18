#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(target_os = "linux"))]
mod stub;

#[cfg(target_os = "linux")]
pub use linux::FbDev;
#[cfg(not(target_os = "linux"))]
pub use stub::FbDev;

use super::DisplayError;

pub(super) fn perf_debug_env() -> bool {
    std::env::var("MOMOJI_PERF_DEBUG").ok().is_some_and(|val| {
        matches!(
            val.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

pub(super) fn duration_us(d: std::time::Duration) -> u64 {
    u64::try_from(d.as_micros()).unwrap_or(u64::MAX)
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // non-Linux builds keep the kernel UAPI layout for parity tests
struct FbBitfield {
    offset: u32,
    length: u32,
    msb_right: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // non-Linux builds keep the kernel UAPI layout for parity tests
struct FbFixScreenInfo {
    id: [libc::c_char; 16],
    smem_start: libc::c_ulong,
    smem_len: u32,
    kind: u32,
    type_aux: u32,
    visual: u32,
    xpanstep: u16,
    ypanstep: u16,
    ywrapstep: u16,
    line_length: u32,
    mmio_start: libc::c_ulong,
    mmio_len: u32,
    accel: u32,
    capabilities: u16,
    reserved: [u16; 2],
}

impl Default for FbFixScreenInfo {
    fn default() -> Self {
        // SAFETY: `FbFixScreenInfo` is a plain-old-data C struct whose all-zero bit pattern is valid.
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // non-Linux builds keep the kernel UAPI layout for parity tests
struct FbVarScreenInfo {
    xres: u32,
    yres: u32,
    xres_virtual: u32,
    yres_virtual: u32,
    xoffset: u32,
    yoffset: u32,
    bits_per_pixel: u32,
    grayscale: u32,
    red: FbBitfield,
    green: FbBitfield,
    blue: FbBitfield,
    transp: FbBitfield,
    nonstd: u32,
    activate: u32,
    height: u32,
    width: u32,
    accel_flags: u32,
    pixclock: u32,
    left_margin: u32,
    right_margin: u32,
    upper_margin: u32,
    lower_margin: u32,
    hsync_len: u32,
    vsync_len: u32,
    sync: u32,
    vmode: u32,
    rotate: u32,
    colorspace: u32,
    reserved: [u32; 4],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Channel {
    offset: u32,
    length: u32,
    msb_right: u32,
}

#[derive(Clone, Copy, Debug, Default)]
struct BlitInfo {
    xres: usize,
    yres: usize,
    xoffset: usize,
    yoffset: usize,
    line_length: usize,
    bits_per_pixel: u32,
    red: Channel,
    green: Channel,
    blue: Channel,
    transp: Channel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ClippedRect {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

fn clip_rect(
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    xres: usize,
    yres: usize,
) -> Option<ClippedRect> {
    if width == 0 || height == 0 || x >= xres || y >= yres {
        return None;
    }
    let right = x.saturating_add(width).min(xres);
    let bottom = y.saturating_add(height).min(yres);
    (right > x && bottom > y).then_some(ClippedRect {
        x,
        y,
        width: right - x,
        height: bottom - y,
    })
}

fn channel_value(gray: u8, channel: Channel, opaque: bool) -> Result<u32, DisplayError> {
    if channel.length == 0 {
        return Ok(0);
    }
    let end = channel
        .offset
        .checked_add(channel.length)
        .ok_or(DisplayError::InvalidLayout)?;
    if end > 32 {
        return Err(DisplayError::InvalidLayout);
    }
    let mask = if channel.length == 32 {
        u32::MAX
    } else {
        (1u32 << channel.length) - 1
    };
    let mut value = if opaque {
        mask
    } else {
        ((u64::from(gray) * u64::from(mask) + 127) / 255) as u32
    };
    if channel.msb_right != 0 {
        value = value.reverse_bits() >> (32 - channel.length);
    }
    Ok((value & mask) << channel.offset)
}

fn pack_gray_pixel(gray: u8, info: BlitInfo) -> Result<[u8; 4], DisplayError> {
    let pixel = channel_value(gray, info.red, false)?
        | channel_value(gray, info.green, false)?
        | channel_value(gray, info.blue, false)?
        | channel_value(gray, info.transp, true)?;
    Ok(pixel.to_ne_bytes())
}

fn blit_gray(
    framebuffer: &mut [u8],
    info: BlitInfo,
    data: &[u8],
    width: usize,
    height: usize,
    x: usize,
    y: usize,
) -> Result<Option<ClippedRect>, DisplayError> {
    let input_len = width
        .checked_mul(height)
        .ok_or(DisplayError::InvalidBuffer)?;
    if data.len() < input_len {
        return Err(DisplayError::InvalidBuffer);
    }
    let Some(rect) = clip_rect(x, y, width, height, info.xres, info.yres) else {
        return Ok(None);
    };

    match info.bits_per_pixel {
        8 => {
            for row in 0..rect.height {
                let fb_y = rect
                    .y
                    .checked_add(row)
                    .and_then(|v| v.checked_add(info.yoffset))
                    .ok_or(DisplayError::InvalidLayout)?;
                let fb_x = rect
                    .x
                    .checked_add(info.xoffset)
                    .ok_or(DisplayError::InvalidLayout)?;
                let dest_start = fb_y
                    .checked_mul(info.line_length)
                    .and_then(|v| v.checked_add(fb_x))
                    .ok_or(DisplayError::InvalidLayout)?;
                let source_start = row
                    .checked_add(rect.y - y)
                    .and_then(|v| v.checked_mul(width))
                    .and_then(|v| v.checked_add(rect.x - x))
                    .ok_or(DisplayError::InvalidBuffer)?;
                let source_end = source_start
                    .checked_add(rect.width)
                    .ok_or(DisplayError::InvalidBuffer)?;
                let dest_end = dest_start
                    .checked_add(rect.width)
                    .ok_or(DisplayError::InvalidLayout)?;
                let source = data
                    .get(source_start..source_end)
                    .ok_or(DisplayError::InvalidBuffer)?;
                framebuffer
                    .get_mut(dest_start..dest_end)
                    .ok_or(DisplayError::InvalidLayout)?
                    .copy_from_slice(source);
            }
        }
        32 => {
            let standard_rgba = info.red
                == (Channel {
                    offset: 0,
                    length: 8,
                    msb_right: 0,
                })
                && info.green
                    == (Channel {
                        offset: 8,
                        length: 8,
                        msb_right: 0,
                    })
                && info.blue
                    == (Channel {
                        offset: 16,
                        length: 8,
                        msb_right: 0,
                    })
                && info.transp
                    == (Channel {
                        offset: 24,
                        length: 8,
                        msb_right: 0,
                    });
            for row in 0..rect.height {
                let fb_y = rect
                    .y
                    .checked_add(row)
                    .and_then(|v| v.checked_add(info.yoffset))
                    .ok_or(DisplayError::InvalidLayout)?;
                let fb_x = rect
                    .x
                    .checked_add(info.xoffset)
                    .ok_or(DisplayError::InvalidLayout)?;
                let dest_start = fb_y
                    .checked_mul(info.line_length)
                    .and_then(|v| v.checked_add(fb_x.checked_mul(4)?))
                    .ok_or(DisplayError::InvalidLayout)?;
                let source_start = row
                    .checked_add(rect.y - y)
                    .and_then(|v| v.checked_mul(width))
                    .and_then(|v| v.checked_add(rect.x - x))
                    .ok_or(DisplayError::InvalidBuffer)?;
                let source_end = source_start
                    .checked_add(rect.width)
                    .ok_or(DisplayError::InvalidBuffer)?;
                let dest_end = dest_start
                    .checked_add(
                        rect.width
                            .checked_mul(4)
                            .ok_or(DisplayError::InvalidLayout)?,
                    )
                    .ok_or(DisplayError::InvalidLayout)?;
                let src_row = data
                    .get(source_start..source_end)
                    .ok_or(DisplayError::InvalidBuffer)?;
                let dst_row = framebuffer
                    .get_mut(dest_start..dest_end)
                    .ok_or(DisplayError::InvalidLayout)?;
                if standard_rgba {
                    for (dst_pixel, &gray) in dst_row.as_chunks_mut::<4>().0.iter_mut().zip(src_row)
                    {
                        dst_pixel.copy_from_slice(&[gray, gray, gray, 0xff]);
                    }
                } else {
                    for (dst_pixel, &gray) in dst_row.as_chunks_mut::<4>().0.iter_mut().zip(src_row)
                    {
                        dst_pixel.copy_from_slice(&pack_gray_pixel(gray, info)?);
                    }
                }
            }
        }
        _ => return Err(DisplayError::InvalidLayout),
    }
    Ok(Some(rect))
}

#[cfg(test)]
mod tests {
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
}
