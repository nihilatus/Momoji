use super::{char_to_keystroke, SimSession, NATIVE_H, NATIVE_W};
use momoji::app::RefreshMode;
use momoji::kernel::{HardwareKeyStroke, KeyCode};
use momoji::render::logical_to_native_touch;
use momoji::ui::{compute_menu_layout, hit_test_overlay_menu, MenuTouchAction};
use std::collections::VecDeque;

impl SimSession {
    pub fn press(&mut self, stroke: HardwareKeyStroke) -> RefreshMode {
        let mode = self.app.handle_key_stroke_with_hw(stroke, &mut self.hw);
        if mode != RefreshMode::None && !self.app.exit_requested() {
            self.app.render_and_flush(&self.display, mode);
        }
        mode
    }

    pub fn press_key(&mut self, key: KeyCode) -> RefreshMode {
        self.press(HardwareKeyStroke::simple(key))
    }

    pub fn type_ascii(&mut self, text: &str) -> Result<(), String> {
        for ch in text.chars() {
            let layout = self.app.config().ime.keyboard_layout;
            let stroke = char_to_keystroke(ch, layout).ok_or_else(|| {
                format!(
                    "unsupported ASCII character {:?} for layout {:?}",
                    ch, layout
                )
            })?;
            self.press(stroke);
        }
        Ok(())
    }

    pub fn tap_logical(&mut self, lx: f32, ly: f32) -> RefreshMode {
        let (nx, ny) = logical_to_native_touch(
            self.app.config().orientation,
            NATIVE_W as u16,
            NATIVE_H as u16,
            lx,
            ly,
        );
        let mode = self.app.handle_touch_tap(nx, ny, &mut self.hw);
        if mode != RefreshMode::None && !self.app.exit_requested() {
            self.app.render_and_flush(&self.display, mode);
        }
        mode
    }

    pub fn tap_rect_center(&mut self, rect: momoji::kernel::RectF) -> RefreshMode {
        self.tap_logical(rect.center_x(), rect.center_y())
    }

    /// Finds the target control inside the open overlay menu by grid-sampling
    /// `hit_test_overlay_menu` across `layout.card`, selecting the largest contiguous matched
    /// region's centroid, and tapping it through `logical_to_native_touch`.
    pub fn tap_menu_action<F>(&mut self, label: &str, matcher: F) -> Result<RefreshMode, String>
    where
        F: Fn(&MenuTouchAction) -> bool,
    {
        if !self.app.menu_open() {
            return Err(format!("menu is closed when trying to tap '{}'", label));
        }
        let (lw, lh) = self.logical_size();
        let state = self.app.build_menu_state();
        let layout = compute_menu_layout(lw, lh);
        let step = 4usize;

        let min_x = (layout.card.left.ceil() as usize).saturating_add(1);
        let max_x = (layout.card.right.floor() as usize).saturating_sub(1);
        let min_y = (layout.card.top.ceil() as usize).saturating_add(1);
        let max_y = (layout.card.bottom.floor() as usize).saturating_sub(1);

        let cols = (max_x.saturating_sub(min_x)) / step + 1;
        let rows = (max_y.saturating_sub(min_y)) / step + 1;
        let mut grid = vec![false; cols * rows];

        for gy in 0..rows {
            let y = (min_y + gy * step) as f32;
            for gx in 0..cols {
                let x = (min_x + gx * step) as f32;
                let action = hit_test_overlay_menu(lw, lh, &state, x, y);
                if matcher(&action) {
                    grid[gy * cols + gx] = true;
                }
            }
        }

        let mut visited = vec![false; cols * rows];
        let mut best_cluster: Vec<(usize, usize)> = Vec::new();

        for gy in 0..rows {
            for gx in 0..cols {
                let idx = gy * cols + gx;
                if !grid[idx] || visited[idx] {
                    continue;
                }
                let mut cluster = Vec::new();
                let mut queue = VecDeque::new();
                visited[idx] = true;
                queue.push_back((gx, gy));
                while let Some((cx, cy)) = queue.pop_front() {
                    cluster.push((cx, cy));
                    let neighbors = [
                        cx.checked_sub(1).map(|nx| (nx, cy)),
                        (cx + 1 < cols).then_some((cx + 1, cy)),
                        cy.checked_sub(1).map(|ny| (cx, ny)),
                        (cy + 1 < rows).then_some((cx, cy + 1)),
                    ];
                    for (nx, ny) in neighbors.into_iter().flatten() {
                        let nidx = ny * cols + nx;
                        if grid[nidx] && !visited[nidx] {
                            visited[nidx] = true;
                            queue.push_back((nx, ny));
                        }
                    }
                }
                if cluster.len() > best_cluster.len() {
                    best_cluster = cluster;
                }
            }
        }

        if best_cluster.is_empty() {
            return Err(format!(
                "no hit-test point matched menu target '{}' (tab={:?})",
                label, state.active_tab
            ));
        }

        let sum_x: f32 = best_cluster
            .iter()
            .map(|&(gx, _)| (min_x + gx * step) as f32)
            .sum();
        let sum_y: f32 = best_cluster
            .iter()
            .map(|&(_, gy)| (min_y + gy * step) as f32)
            .sum();
        let n = best_cluster.len() as f32;
        let mut tx = sum_x / n;
        let mut ty = sum_y / n;

        if !matcher(&hit_test_overlay_menu(lw, lh, &state, tx, ty)) {
            let (gx, gy) = best_cluster[best_cluster.len() / 2];
            tx = (min_x + gx * step) as f32;
            ty = (min_y + gy * step) as f32;
            if !matcher(&hit_test_overlay_menu(lw, lh, &state, tx, ty)) {
                return Err(format!(
                    "resolved point ({:.1}, {:.1}) did not match '{}'",
                    tx, ty, label
                ));
            }
        }

        Ok(self.tap_logical(tx, ty))
    }

    pub fn tap_menu_exact(&mut self, expected: MenuTouchAction) -> Result<RefreshMode, String> {
        let label = format!("{:?}", expected);
        self.tap_menu_action(&label, |a| a == &expected)
    }
}
