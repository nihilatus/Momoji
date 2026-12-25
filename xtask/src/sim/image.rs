use momoji::display::Waveform;
use momoji::kernel::ScreenOrientation;
use momoji::render::native_touch_to_logical;
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogicalOverlayRect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
    pub waveform: Waveform,
    pub is_flashing: bool,
}

/// Unprojects a native Kobo framebuffer (`native_w × native_h`) back into an upright logical
/// image matching `orientation`. Exact inverse of `GrayCanvas::project_to_native`.
pub fn unproject_native_to_logical(
    native: &[u8],
    native_w: usize,
    native_h: usize,
    orientation: ScreenOrientation,
) -> (usize, usize, Vec<u8>) {
    assert_eq!(native.len(), native_w * native_h);
    let (lw, lh) = orientation.logical_size(native_w, native_h);
    let mut out = vec![0xFFu8; lw * lh];

    match orientation {
        ScreenOrientation::Portrait0 => {
            out.copy_from_slice(native);
        }
        ScreenOrientation::Landscape90 => {
            // Forward: out_native[lx * native_w + (native_w - 1 - ly)] = pixels[ly * lw + lx]
            for ly in 0..lh {
                let nx = native_w - 1 - ly;
                let dst_row = ly * lw;
                for lx in 0..lw {
                    out[dst_row + lx] = native[lx * native_w + nx];
                }
            }
        }
        ScreenOrientation::Portrait180 => {
            // Forward: out_native[(native_h - 1 - ly) * native_w + (native_w - 1 - lx)] = pixels[ly * lw + lx]
            for ly in 0..lh {
                let ny = native_h - 1 - ly;
                let src_row = ny * native_w;
                let dst_row = ly * lw;
                for lx in 0..lw {
                    out[dst_row + lx] = native[src_row + (native_w - 1 - lx)];
                }
            }
        }
        ScreenOrientation::Landscape270 => {
            // Forward: out_native[(native_h - 1 - lx) * native_w + ly] = pixels[ly * lw + lx]
            for ly in 0..lh {
                let nx = ly;
                let dst_row = ly * lw;
                for lx in 0..lw {
                    let ny = native_h - 1 - lx;
                    out[dst_row + lx] = native[ny * native_w + nx];
                }
            }
        }
    }

    (lw, lh, out)
}

/// Projects a native framebuffer sub-rectangle `(x, y, w, h)` into upright logical coordinates.
pub fn project_native_rect_to_logical(
    x: u16,
    y: u16,
    w: u16,
    h: u16,
    native_w: usize,
    native_h: usize,
    orientation: ScreenOrientation,
) -> (usize, usize, usize, usize) {
    if w == 0 || h == 0 {
        return (0, 0, 0, 0);
    }
    let nw_u16 = u16::try_from(native_w).unwrap_or(u16::MAX);
    let nh_u16 = u16::try_from(native_h).unwrap_or(u16::MAX);
    let x1 = x.saturating_add(w - 1).min(nw_u16.saturating_sub(1));
    let y1 = y.saturating_add(h - 1).min(nh_u16.saturating_sub(1));

    let (lx0, ly0) = native_touch_to_logical(orientation, nw_u16, nh_u16, x, y);
    let (lx1, ly1) = native_touch_to_logical(orientation, nw_u16, nh_u16, x1, y1);

    let min_x = (lx0.min(lx1) as usize).min(orientation.logical_size(native_w, native_h).0);
    let max_x = lx0.max(lx1) as usize;
    let min_y = (ly0.min(ly1) as usize).min(orientation.logical_size(native_w, native_h).1);
    let max_y = ly0.max(ly1) as usize;

    (
        min_x,
        min_y,
        max_x.saturating_sub(min_x) + 1,
        max_y.saturating_sub(min_y) + 1,
    )
}

fn overlay_style(waveform: Waveform, is_flashing: bool) -> ((u8, u8, u8), f32) {
    if is_flashing {
        ((220, 38, 38), 0.14)
    } else {
        match waveform {
            Waveform::Gc16 => ((37, 99, 235), 0.18),
            Waveform::Du => ((22, 163, 74), 0.22),
            Waveform::A2 | Waveform::Auto => ((217, 119, 6), 0.20),
        }
    }
}

pub fn compose_dirty_overlay_rgb(
    gray: &[u8],
    w: usize,
    h: usize,
    rects: &[LogicalOverlayRect],
) -> Vec<u8> {
    assert_eq!(gray.len(), w * h);
    let mut rgb = Vec::with_capacity(w * h * 3);
    for &g in gray {
        rgb.push(g);
        rgb.push(g);
        rgb.push(g);
    }

    for rect in rects {
        if rect.w == 0 || rect.h == 0 {
            continue;
        }
        let x0 = rect.x.min(w);
        let y0 = rect.y.min(h);
        let x1 = rect.x.saturating_add(rect.w).min(w);
        let y1 = rect.y.saturating_add(rect.h).min(h);
        if x0 >= x1 || y0 >= y1 {
            continue;
        }

        let ((cr, cg, cb), fill_alpha) = overlay_style(rect.waveform, rect.is_flashing);
        let border_thickness = 3usize;

        for py in y0..y1 {
            let on_top_or_bot =
                py - y0 < border_thickness || y1.saturating_sub(1 + py) < border_thickness;
            for px in x0..x1 {
                let on_left_or_right =
                    px - x0 < border_thickness || x1.saturating_sub(1 + px) < border_thickness;
                let idx = (py * w + px) * 3;
                if on_top_or_bot || on_left_or_right {
                    rgb[idx] = cr;
                    rgb[idx + 1] = cg;
                    rgb[idx + 2] = cb;
                } else {
                    let inv = 1.0 - fill_alpha;
                    rgb[idx] = ((rgb[idx] as f32) * inv + (cr as f32) * fill_alpha).round() as u8;
                    rgb[idx + 1] =
                        ((rgb[idx + 1] as f32) * inv + (cg as f32) * fill_alpha).round() as u8;
                    rgb[idx + 2] =
                        ((rgb[idx + 2] as f32) * inv + (cb as f32) * fill_alpha).round() as u8;
                }
            }
        }
    }

    rgb
}

pub fn write_grayscale_png(path: &Path, w: u32, h: u32, pixels: &[u8]) -> Result<(), String> {
    write_png_inner(path, w, h, png::ColorType::Grayscale, pixels)
}

pub fn write_rgb_png(path: &Path, w: u32, h: u32, pixels: &[u8]) -> Result<(), String> {
    write_png_inner(path, w, h, png::ColorType::Rgb, pixels)
}

fn write_png_inner(
    path: &Path,
    w: u32,
    h: u32,
    color_type: png::ColorType,
    pixels: &[u8],
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create dir {}: {}", parent.display(), e))?;
    }
    let file =
        File::create(path).map_err(|e| format!("failed to create {}: {}", path.display(), e))?;
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, w, h);
    encoder.set_color(color_type);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder
        .write_header()
        .map_err(|e| format!("failed writing PNG header {}: {}", path.display(), e))?;
    png_writer
        .write_image_data(pixels)
        .map_err(|e| format!("failed writing PNG pixels {}: {}", path.display(), e))?;
    Ok(())
}
