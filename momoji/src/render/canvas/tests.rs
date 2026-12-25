use super::GrayCanvas;
use crate::kernel::ScreenOrientation;

fn reference_project(
    canvas: &GrayCanvas,
    orientation: ScreenOrientation,
    native_w: usize,
    native_h: usize,
    out_native: &mut [u8],
) {
    match orientation {
        ScreenOrientation::Portrait0 => {
            if canvas.width == native_w && canvas.height == native_h {
                out_native.copy_from_slice(&canvas.pixels);
            }
        }
        ScreenOrientation::Landscape90 => {
            if canvas.width != native_h || canvas.height != native_w {
                return;
            }
            for ly in 0..canvas.height {
                let nx = native_w - 1 - ly;
                let src_row = ly * canvas.width;
                for lx in 0..canvas.width {
                    out_native[lx * native_w + nx] = canvas.pixels[src_row + lx];
                }
            }
        }
        ScreenOrientation::Portrait180 => {
            if canvas.width != native_w || canvas.height != native_h {
                return;
            }
            for ly in 0..canvas.height {
                let ny = native_h - 1 - ly;
                let src_row = ly * canvas.width;
                let dst_row = ny * native_w;
                for lx in 0..canvas.width {
                    out_native[dst_row + (native_w - 1 - lx)] = canvas.pixels[src_row + lx];
                }
            }
        }
        ScreenOrientation::Landscape270 => {
            if canvas.width != native_h || canvas.height != native_w {
                return;
            }
            for ly in 0..canvas.height {
                let nx = ly;
                let src_row = ly * canvas.width;
                for lx in 0..canvas.width {
                    let ny = native_h - 1 - lx;
                    out_native[ny * native_w + nx] = canvas.pixels[src_row + lx];
                }
            }
        }
    }
}

#[test]
fn project_to_native_matches_reference_for_all_orientations_and_tile_edges() {
    for (width, height) in [(1, 1), (31, 33), (32, 32), (37, 73), (100, 140)] {
        let canvas = GrayCanvas {
            width,
            height,
            pixels: (0..width * height)
                .map(|index| ((index * 37 + 11) % 256) as u8)
                .collect(),
            clip: None,
        };
        for orientation in ScreenOrientation::ALL {
            let (native_w, native_h) = match orientation {
                ScreenOrientation::Portrait0 | ScreenOrientation::Portrait180 => (width, height),
                ScreenOrientation::Landscape90 | ScreenOrientation::Landscape270 => (height, width),
            };
            let mut expected = vec![0xA5; native_w * native_h];
            let mut actual = expected.clone();
            reference_project(&canvas, orientation, native_w, native_h, &mut expected);
            canvas.project_to_native(orientation, native_w, native_h, &mut actual);
            assert_eq!(
                actual, expected,
                "{orientation:?} projection differed for logical size {width}x{height}"
            );
        }
    }
}

#[test]
fn with_clip_bounds_all_drawing_primitives_and_restores_on_exit() {
    use super::RectF;

    let at = |canvas: &GrayCanvas, x: usize, y: usize| canvas.pixels[y * canvas.width + x];
    let mut canvas = GrayCanvas::new(20, 20);

    canvas.with_clip(RectF::new(5.0, 5.0, 15.0, 15.0), |canvas| {
        canvas.fill_rect(RectF::new(0.0, 0.0, 20.0, 20.0), 0x00);
        canvas.blend_pixel(4, 10, 0x00, 255);
        canvas.blend_pixel(10, 10, 0x00, 255);
        canvas.draw_hline(0.0, 20.0, 2.0, 2.0, 0x00);
        canvas.draw_vline(2.0, 0.0, 20.0, 2.0, 0x00);
        canvas.blit_alpha_bitmap(super::AlphaBitmapBlit {
            bitmap: &[255u8; 16],
            width: 4,
            height: 4,
            dst_x: 13,
            dst_y: 13,
            fg_gray: 0x00,
            clip: None,
        });
        canvas.blit_alpha_bitmap(super::AlphaBitmapBlit {
            bitmap: &[255u8; 16],
            width: 4,
            height: 4,
            dst_x: 0,
            dst_y: 0,
            fg_gray: 0x00,
            clip: None,
        });

        // Nested clip intersects with the enclosing clip.
        canvas.with_clip(RectF::new(10.0, 10.0, 20.0, 20.0), |canvas| {
            canvas.fill_rect(RectF::new(0.0, 0.0, 20.0, 20.0), 0x40);
        });
        // Inner clip restored: back to the 5..15 bounds.
        canvas.blend_pixel(6, 6, 0x00, 255);
        canvas.blend_pixel(16, 16, 0x00, 255);
    });

    // Inside the clip: drawing landed.
    assert_eq!(at(&canvas, 10, 10), 0x40);
    assert_eq!(at(&canvas, 6, 6), 0x00);
    assert_eq!(at(&canvas, 14, 14), 0x40);
    // Outside the clip: untouched white, from every primitive.
    for &(x, y) in &[
        (0usize, 0usize),
        (4, 10),
        (10, 2),
        (2, 10),
        (15, 15),
        (19, 19),
        (6, 16),
    ] {
        assert_eq!(at(&canvas, x, y), 0xFF, "pixel ({x}, {y}) escaped the clip");
    }

    // Outer clip restored: unclipped drawing works again.
    canvas.blend_pixel(0, 0, 0x00, 255);
    assert_eq!(at(&canvas, 0, 0), 0x00);
}

#[test]
fn project_to_native_rejects_mismatched_dimensions_without_writing() {
    let canvas = GrayCanvas::new(37, 73);
    for orientation in ScreenOrientation::ALL {
        let native_w = 38;
        let native_h = 73;
        let mut output = vec![0xA5; native_w * native_h];
        canvas.project_to_native(orientation, native_w, native_h, &mut output);
        assert!(
            output.iter().all(|&pixel| pixel == 0xA5),
            "{orientation:?} wrote output despite mismatched dimensions"
        );
    }
}
