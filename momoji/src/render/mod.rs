pub mod canvas;
pub mod dirty_rect;
pub mod font;

pub use canvas::{logical_to_native_touch, native_touch_to_logical, GrayCanvas, RectF};
pub use dirty_rect::plan_dirty_rects;
pub use font::SwashFontEngine;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ScreenOrientation;

    #[test]
    fn orientation_projection_and_touch_inverse_match() {
        let nw = 100;
        let nh = 140;
        for orient in ScreenOrientation::ALL {
            let (lw, lh) = orient.logical_size(nw, nh);
            let mut canvas = GrayCanvas::new(lw, lh);
            let tx = 23usize;
            let ty = 41usize;
            canvas.set_pixel(tx as i32, ty as i32, 0x00);

            let mut native = vec![0xFFu8; nw * nh];
            canvas.project_to_native(orient, nw, nh, &mut native);

            let mut found = None;
            for ny in 0..nh {
                for nx in 0..nw {
                    if native[ny * nw + nx] == 0x00 {
                        found = Some((nx as u16, ny as u16));
                    }
                }
            }
            let (nx, ny) = found.expect("pixel must appear in native buffer");
            let (inv_x, inv_y) = native_touch_to_logical(orient, nw as u16, nh as u16, nx, ny);
            assert_eq!((inv_x as usize, inv_y as usize), (tx, ty));
            assert_eq!(
                logical_to_native_touch(orient, nw as u16, nh as u16, inv_x, inv_y),
                (nx, ny)
            );
        }
    }

    #[test]
    fn logical_to_native_touch_clamps_bounds_and_handles_nan() {
        let nw = 1072u16;
        let nh = 1448u16;
        for orient in ScreenOrientation::ALL {
            let (lw, lh) = orient.logical_size(nw as usize, nh as usize);
            for &(lx, ly) in &[
                (0.0, 0.0),
                ((lw - 1) as f32, (lh - 1) as f32),
                (317.4, 512.6),
            ] {
                let (nx, ny) = logical_to_native_touch(orient, nw, nh, lx, ly);
                let (rt_x, rt_y) = native_touch_to_logical(orient, nw, nh, nx, ny);
                assert_eq!(rt_x, lx.round());
                assert_eq!(rt_y, ly.round());
            }

            let (nx_oob, ny_oob) = logical_to_native_touch(orient, nw, nh, 9999.0, 9999.0);
            let (rt_x, rt_y) = native_touch_to_logical(orient, nw, nh, nx_oob, ny_oob);
            assert_eq!(rt_x as usize, lw - 1);
            assert_eq!(rt_y as usize, lh - 1);

            let (nx_neg, ny_neg) = logical_to_native_touch(orient, nw, nh, -50.0, f32::NAN);
            let (rt_x, rt_y) = native_touch_to_logical(orient, nw, nh, nx_neg, ny_neg);
            assert_eq!((rt_x, rt_y), (0.0, 0.0));
        }
    }

    #[test]
    fn dirty_rect_splits_top_typing_and_bottom_candidate_bar() {
        let w = 256;
        let h = 256;
        let prev = vec![0xFFu8; w * h];
        let mut curr = prev.clone();
        // Top-right edit
        for y in 10..30 {
            for x in 200..230 {
                curr[y * w + x] = 0x00;
            }
        }
        // Bottom bar edit
        for y in 220..250 {
            for x in 10..240 {
                curr[y * w + x] = 0x00;
            }
        }
        let rects = plan_dirty_rects(&prev, &curr, w, h);
        assert_eq!(rects.len(), 2);
    }
}
