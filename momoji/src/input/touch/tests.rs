use super::*;

#[test]
fn maps_and_scales_touch_coordinates() {
    let swapped_mirrored = TouchCalibration {
        min_x: 0,
        max_x: 1447,
        min_y: 0,
        max_y: 1071,
        screen_w: 1072,
        screen_h: 1448,
        swap_xy: true,
        mirror_x: true,
        mirror_y: false,
    };
    assert_eq!(swapped_mirrored.map_to_screen(0, 0), (1071, 0));
    assert_eq!(swapped_mirrored.map_to_screen(1404, 78), (993, 1404));
}
