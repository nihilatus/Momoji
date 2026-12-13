#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeDirtyRect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl NativeDirtyRect {
    pub fn area(self) -> usize {
        (self.w as usize) * (self.h as usize)
    }

    pub fn extract_pixels(self, full_native: &[u8], full_w: usize) -> Vec<u8> {
        let w = self.w as usize;
        let h = self.h as usize;
        let x0 = self.x as usize;
        let y0 = self.y as usize;
        let mut out = Vec::with_capacity(w * h);
        for row in 0..h {
            let start = (y0 + row) * full_w + x0;
            out.extend_from_slice(&full_native[start..start + w]);
        }
        out
    }
}

#[derive(Clone, Copy)]
struct MutableBounds {
    min_x: usize,
    min_y: usize,
    max_x: usize,
    max_y: usize,
    empty: bool,
}

impl MutableBounds {
    fn new() -> Self {
        Self {
            min_x: usize::MAX,
            min_y: usize::MAX,
            max_x: 0,
            max_y: 0,
            empty: true,
        }
    }

    fn include(&mut self, x: usize, y: usize) {
        if self.empty {
            self.min_x = x;
            self.max_x = x;
            self.min_y = y;
            self.max_y = y;
            self.empty = false;
        } else {
            if x < self.min_x {
                self.min_x = x;
            }
            if x > self.max_x {
                self.max_x = x;
            }
            if y < self.min_y {
                self.min_y = y;
            }
            if y > self.max_y {
                self.max_y = y;
            }
        }
    }

    fn include_bounds(&mut self, other: MutableBounds) {
        if other.empty {
            return;
        }
        self.include(other.min_x, other.min_y);
        self.include(other.max_x, other.max_y);
    }

    fn to_rect(self) -> NativeDirtyRect {
        NativeDirtyRect {
            x: self.min_x as u16,
            y: self.min_y as u16,
            w: (self.max_x - self.min_x + 1) as u16,
            h: (self.max_y - self.min_y + 1) as u16,
        }
    }
}

/// Plans 1 or 2 minimal disjoint native dirty rectangles between `prev_gray` and `curr_gray`.
/// Splits across the largest unchanged gap on either X or Y axis when doing so saves >=30% area
/// (e.g., inline typing near top-right + 76px candidate bar at the bottom).
pub fn plan_dirty_rects(
    prev_gray: &[u8],
    curr_gray: &[u8],
    width: usize,
    height: usize,
) -> Vec<NativeDirtyRect> {
    if width == 0 || height == 0 || prev_gray.len() != width * height || curr_gray.len() != width * height {
        return Vec::new();
    }
    let tile_size = 32usize;
    let min_gap_px = 32usize;
    let max_split_ratio = 0.70f32;

    let tiles_x = width.div_ceil(tile_size);
    let tiles_y = height.div_ceil(tile_size);
    let mut col_buckets = vec![MutableBounds::new(); tiles_x];
    let mut row_buckets = vec![MutableBounds::new(); tiles_y];
    let mut global = MutableBounds::new();

    for y in 0..height {
        let ty = y / tile_size;
        let row_off = y * width;
        for x in 0..width {
            let idx = row_off + x;
            if curr_gray[idx] != prev_gray[idx] {
                global.include(x, y);
                row_buckets[ty].include(x, y);
                col_buckets[x / tile_size].include(x, y);
            }
        }
    }

    if global.empty {
        return Vec::new();
    }
    let full_rect = global.to_rect();
    let full_area = full_rect.area() as f32;

    let mut best_pair: Option<(NativeDirtyRect, NativeDirtyRect)> = None;
    let mut best_area = full_area * max_split_ratio;

    for split in [
        find_best_axis_split(&row_buckets, min_gap_px, false),
        find_best_axis_split(&col_buckets, min_gap_px, true),
    ]
    .into_iter()
    .flatten()
    {
        let area = (split.0.area() + split.1.area()) as f32;
        if area < best_area {
            best_area = area;
            best_pair = Some(split);
        }
    }

    match best_pair {
        Some((a, b)) => vec![a, b],
        None => vec![full_rect],
    }
}

fn find_best_axis_split(
    buckets: &[MutableBounds],
    min_gap_px: usize,
    is_x_axis: bool,
) -> Option<(NativeDirtyRect, NativeDirtyRect)> {
    let active: Vec<usize> = buckets
        .iter()
        .enumerate()
        .filter_map(|(i, b)| if !b.empty { Some(i) } else { None })
        .collect();
    if active.len() < 2 {
        return None;
    }

    let mut best_gap = 0usize;
    let mut best_split_idx = None;
    for pair in active.windows(2) {
        let left_b = buckets[pair[0]];
        let right_b = buckets[pair[1]];
        let gap = if is_x_axis {
            right_b.min_x.saturating_sub(left_b.max_x + 1)
        } else {
            right_b.min_y.saturating_sub(left_b.max_y + 1)
        };
        if gap >= min_gap_px && gap > best_gap {
            best_gap = gap;
            best_split_idx = Some(pair[0]);
        }
    }

    let split_after = best_split_idx?;
    let mut first = MutableBounds::new();
    let mut second = MutableBounds::new();
    for (i, &b) in buckets.iter().enumerate() {
        if b.empty {
            continue;
        }
        if i <= split_after {
            first.include_bounds(b);
        } else {
            second.include_bounds(b);
        }
    }
    if first.empty || second.empty {
        None
    } else {
        Some((first.to_rect(), second.to_rect()))
    }
}
