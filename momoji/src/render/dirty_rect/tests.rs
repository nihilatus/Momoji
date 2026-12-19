use super::{plan_dirty_rects, MutableBounds, NativeDirtyRect};

fn naive_plan_dirty_rects(
    prev_gray: &[u8],
    curr_gray: &[u8],
    width: usize,
    height: usize,
) -> Vec<NativeDirtyRect> {
    if width == 0
        || height == 0
        || prev_gray.len() != width * height
        || curr_gray.len() != width * height
    {
        return Vec::new();
    }
    let tile_size = 32usize;
    let min_gap_px = 32usize;
    let max_split_ratio = 0.70f32;
    let mut col_buckets = vec![MutableBounds::new(); width.div_ceil(tile_size)];
    let mut row_buckets = vec![MutableBounds::new(); height.div_ceil(tile_size)];
    let mut global = MutableBounds::new();

    for y in 0..height {
        for x in 0..width {
            let index = y * width + x;
            if curr_gray[index] != prev_gray[index] {
                global.include(x, y);
                row_buckets[y / tile_size].include(x, y);
                col_buckets[x / tile_size].include(x, y);
            }
        }
    }

    if global.empty {
        return Vec::new();
    }
    let full_rect = global.to_rect();
    let full_area = full_rect.area() as f32;
    let mut best_pair = None;
    let mut best_area = full_area * max_split_ratio;
    for split in [
        naive_axis_split(&row_buckets, min_gap_px, false),
        naive_axis_split(&col_buckets, min_gap_px, true),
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
        Some((first, second)) => vec![first, second],
        None => vec![full_rect],
    }
}

fn naive_axis_split(
    buckets: &[MutableBounds],
    min_gap_px: usize,
    is_x_axis: bool,
) -> Option<(NativeDirtyRect, NativeDirtyRect)> {
    let active: Vec<usize> = buckets
        .iter()
        .enumerate()
        .filter_map(|(index, bounds)| (!bounds.empty).then_some(index))
        .collect();
    if active.len() < 2 {
        return None;
    }

    let mut best_gap = 0usize;
    let mut best_split_idx = None;
    for pair in active.windows(2) {
        let left = buckets[pair[0]];
        let right = buckets[pair[1]];
        let gap = if is_x_axis {
            right.min_x.saturating_sub(left.max_x + 1)
        } else {
            right.min_y.saturating_sub(left.max_y + 1)
        };
        if gap >= min_gap_px && gap > best_gap {
            best_gap = gap;
            best_split_idx = Some(pair[0]);
        }
    }

    let split_after = best_split_idx?;
    let mut first = MutableBounds::new();
    let mut second = MutableBounds::new();
    for (index, &bounds) in buckets.iter().enumerate() {
        if bounds.empty {
            continue;
        }
        if index <= split_after {
            first.include_bounds(bounds);
        } else {
            second.include_bounds(bounds);
        }
    }
    if first.empty || second.empty {
        None
    } else {
        Some((first.to_rect(), second.to_rect()))
    }
}

fn assert_matches_naive(
    label: &str,
    prev_gray: &[u8],
    curr_gray: &[u8],
    width: usize,
    height: usize,
) {
    let expected = naive_plan_dirty_rects(prev_gray, curr_gray, width, height);
    let actual = plan_dirty_rects(prev_gray, curr_gray, width, height);
    assert_eq!(actual, expected, "dirty rectangles differed for {label}");
}

fn patterned_buffer(width: usize, height: usize) -> Vec<u8> {
    (0..width * height)
        .map(|index| ((index * 17 + 3) % 251) as u8)
        .collect()
}

fn change_pixel(pixels: &mut [u8], width: usize, x: usize, y: usize) {
    let index = y * width + x;
    pixels[index] = pixels[index].wrapping_add(1);
}

#[test]
fn plan_dirty_rects_matches_naive_reference_for_targeted_changes() {
    let width = 37;
    let height = 41;
    let prev = patterned_buffer(width, height);
    assert_matches_naive("no changes", &prev, &prev, width, height);

    for (corner, (x, y)) in [(0, 0), (36, 0), (0, 40), (36, 40)].into_iter().enumerate() {
        let mut curr = prev.clone();
        change_pixel(&mut curr, width, x, y);
        assert_matches_naive(
            &format!("single corner {corner}"),
            &prev,
            &curr,
            width,
            height,
        );
    }

    let mut curr = prev.clone();
    change_pixel(&mut curr, width, 31, 17);
    change_pixel(&mut curr, width, 32, 17);
    assert_matches_naive("tile-boundary crossing", &prev, &curr, width, height);

    let mut curr = prev.clone();
    change_pixel(&mut curr, width, 7, 0);
    change_pixel(&mut curr, width, 29, 40);
    assert_matches_naive("vertical split", &prev, &curr, width, height);

    let mut curr = prev.clone();
    change_pixel(&mut curr, width, 0, 20);
    change_pixel(&mut curr, width, 36, 20);
    assert_matches_naive("horizontal split", &prev, &curr, width, height);
}

#[test]
fn plan_dirty_rects_matches_naive_reference_for_deterministic_patterns() {
    let width = 37;
    let height = 41;
    let prev = patterned_buffer(width, height);
    for seed in 0..64usize {
        let mut curr = prev.clone();
        for (index, pixel) in curr.iter_mut().enumerate() {
            let hash = index
                .wrapping_mul(1_103_515_245)
                .wrapping_add(seed.wrapping_mul(12_345));
            if hash % 29 < (seed % 7) {
                *pixel = pixel.wrapping_add((seed % 255) as u8 + 1);
            }
        }
        assert_matches_naive(
            &format!("deterministic pattern {seed}"),
            &prev,
            &curr,
            width,
            height,
        );
    }
}

#[test]
fn copy_pixels_updates_only_target_rect_and_ignores_oob() {
    let full_w = 5;
    let full_h = 4;
    let src: Vec<u8> = (0u8..(full_w * full_h) as u8).collect();
    let mut dst = vec![0xEEu8; full_w * full_h];

    let rect = NativeDirtyRect {
        x: 1,
        y: 1,
        w: 3,
        h: 2,
    };
    rect.copy_pixels(&src, &mut dst, full_w);

    let mut expected = vec![0xEEu8; full_w * full_h];
    for row in 1..3 {
        for col in 1..4 {
            expected[row * full_w + col] = (row * full_w + col) as u8;
        }
    }
    assert_eq!(dst, expected);

    // Out-of-bounds rect must not modify dst or panic.
    let before = dst.clone();
    NativeDirtyRect {
        x: 3,
        y: 2,
        w: 4,
        h: 2,
    }
    .copy_pixels(&src, &mut dst, full_w);
    NativeDirtyRect {
        x: 0,
        y: 3,
        w: 2,
        h: 2,
    }
    .copy_pixels(&src, &mut dst, full_w);
    assert_eq!(dst, before);
}
