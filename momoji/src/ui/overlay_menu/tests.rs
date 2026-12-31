use super::*;
use crate::kernel::{RectF, FONT_SIZE_DEFAULT_PX, FONT_SIZE_STEP_PX, FONT_WEIGHT_DEFAULT};

fn rects_overlap(a: RectF, b: RectF) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

fn assert_within_body_and_disjoint(chrome: &MenuLayout, rects: &[RectF], label: &str) {
    for (i, &r) in rects.iter().enumerate() {
        assert!(
            r.left >= chrome.card.left && r.right <= chrome.card.right,
            "{label} rect {i} ({r:?}) escapes card x bounds {:?}",
            chrome.card
        );
        assert!(
            r.top >= chrome.body_top && r.bottom <= chrome.body_bottom,
            "{label} rect {i} ({r:?}) escapes body y bounds ({}..={})",
            chrome.body_top,
            chrome.body_bottom
        );
        for (j, &other) in rects.iter().enumerate().skip(i + 1) {
            assert!(
                !rects_overlap(r, other),
                "{label} rects {i} ({r:?}) and {j} ({other:?}) overlap"
            );
        }
    }
}

#[test]
fn basic_tab_layout_bounds_disjoint_and_hit_test() {
    let state = OverlayMenuState {
        active_tab: MenuTab::Basic,
        brightness: 50,
        warmth: 30,
        ..OverlayMenuState::default()
    };
    for &(w, h) in &[(1072usize, 1448usize), (1448, 1072)] {
        let full = compute_overlay_menu_layout(w, h, &state);
        let MenuBodyLayout::Basic(tab) = &full.body else {
            panic!("expected BasicTabLayout");
        };

        let mut rects = vec![
            tab.brightness.reset,
            tab.brightness.minus,
            tab.brightness.bar,
            tab.brightness.plus,
            tab.warmth.reset,
            tab.warmth.minus,
            tab.warmth.bar,
            tab.warmth.plus,
            tab.vertical_btn,
            tab.horizontal_btn,
        ];
        rects.extend(tab.orientation_btns.iter().map(|&(_, r)| r));
        assert_within_body_and_disjoint(&full.chrome, &rects, "basic");

        let check = |r: RectF, expected: MenuTouchAction| {
            assert_eq!(
                hit_test_overlay_menu(w, h, &state, r.center_x(), r.center_y()),
                expected
            );
        };
        check(tab.brightness.reset, MenuTouchAction::SetBrightness(0));
        check(tab.brightness.minus, MenuTouchAction::SetBrightness(40));
        check(tab.brightness.plus, MenuTouchAction::SetBrightness(60));
        check(tab.brightness.bar, MenuTouchAction::SetBrightness(50));

        check(tab.warmth.reset, MenuTouchAction::SetWarmth(0));
        check(tab.warmth.minus, MenuTouchAction::SetWarmth(20));
        check(tab.warmth.plus, MenuTouchAction::SetWarmth(40));
        check(tab.warmth.bar, MenuTouchAction::SetWarmth(50));

        check(
            tab.vertical_btn,
            MenuTouchAction::SetDirection(WritingDirection::VerticalRl),
        );
        check(
            tab.horizontal_btn,
            MenuTouchAction::SetDirection(WritingDirection::Horizontal),
        );
        for &(orient, rect) in &tab.orientation_btns {
            check(rect, MenuTouchAction::SetOrientation(orient));
        }

        let mut canvas = GrayCanvas::new(w, h);
        let mut fonts = SwashFontEngine::empty();
        render_overlay_menu(&mut canvas, &mut fonts, &state);
    }
}

#[test]
fn text_tab_layout_bounds_disjoint_and_hit_test() {
    let state = OverlayMenuState {
        active_tab: MenuTab::Text,
        font_size_px: FONT_SIZE_DEFAULT_PX,
        font_weight: FONT_WEIGHT_DEFAULT,
        ..OverlayMenuState::default()
    };
    for &(w, h) in &[(1072usize, 1448usize), (1448, 1072)] {
        let full = compute_overlay_menu_layout(w, h, &state);
        let MenuBodyLayout::Text(tab) = &full.body else {
            panic!("expected TextTabLayout");
        };

        let mut rects = vec![
            tab.preview_box,
            tab.size.reset,
            tab.size.minus,
            tab.size.bar,
            tab.size.plus,
            tab.weight.reset,
            tab.weight.minus,
            tab.weight.bar,
            tab.weight.plus,
        ];
        rects.extend(tab.family_btns.iter().map(|&(_, r)| r));
        assert_within_body_and_disjoint(&full.chrome, &rects, "text");

        let check = |r: RectF, expected: MenuTouchAction| {
            assert_eq!(
                hit_test_overlay_menu(w, h, &state, r.center_x(), r.center_y()),
                expected
            );
        };
        check(
            tab.size.reset,
            MenuTouchAction::SetFontSize(FONT_SIZE_DEFAULT_PX),
        );
        check(
            tab.size.minus,
            MenuTouchAction::SetFontSize(FONT_SIZE_DEFAULT_PX - FONT_SIZE_STEP_PX),
        );
        check(
            tab.size.plus,
            MenuTouchAction::SetFontSize(FONT_SIZE_DEFAULT_PX + FONT_SIZE_STEP_PX),
        );
        check(
            tab.size.bar,
            tab.hit_test(&state, tab.size.bar.center_x(), tab.size.bar.center_y()),
        );
        assert!(matches!(
            hit_test_overlay_menu(
                w,
                h,
                &state,
                tab.size.bar.center_x(),
                tab.size.bar.center_y()
            ),
            MenuTouchAction::SetFontSize(_)
        ));

        check(
            tab.weight.reset,
            MenuTouchAction::SetFontWeight(FONT_WEIGHT_DEFAULT),
        );
        check(
            tab.weight.minus,
            MenuTouchAction::SetFontWeight(FONT_WEIGHT_DEFAULT - 1),
        );
        check(
            tab.weight.plus,
            MenuTouchAction::SetFontWeight(FONT_WEIGHT_DEFAULT + 1),
        );
        check(
            tab.weight.bar,
            tab.hit_test(&state, tab.weight.bar.center_x(), tab.weight.bar.center_y()),
        );
        assert!(matches!(
            hit_test_overlay_menu(
                w,
                h,
                &state,
                tab.weight.bar.center_x(),
                tab.weight.bar.center_y()
            ),
            MenuTouchAction::SetFontWeight(_)
        ));

        for &(fam, rect) in &tab.family_btns {
            check(rect, MenuTouchAction::SetFontFamily(fam));
        }

        let mut canvas = GrayCanvas::new(w, h);
        let mut fonts = SwashFontEngine::empty();
        render_overlay_menu(&mut canvas, &mut fonts, &state);
    }
}

#[test]
fn input_tab_layout_bounds_disjoint_and_hit_test() {
    for ruby_enabled in [true, false] {
        let state = OverlayMenuState {
            active_tab: MenuTab::Input,
            ruby_features_enabled: ruby_enabled,
            ..OverlayMenuState::default()
        };
        for &(w, h) in &[(1072usize, 1448usize), (1448, 1072)] {
            let full = compute_overlay_menu_layout(w, h, &state);
            let MenuBodyLayout::Input(tab) = &full.body else {
                panic!("expected InputTabLayout");
            };
            assert_eq!(tab.rows.len(), if ruby_enabled { 6 } else { 5 });

            let mut rects = Vec::with_capacity(tab.rows.len() * 2);
            for row in &tab.rows {
                rects.push(row.left_btn);
                rects.push(row.right_btn);
            }
            assert_within_body_and_disjoint(&full.chrome, &rects, "input");

            let expected_pairs: &[(MenuTouchAction, MenuTouchAction)] = &[
                (
                    MenuTouchAction::SetNativeImeMode(true),
                    MenuTouchAction::SetNativeImeMode(false),
                ),
                (
                    MenuTouchAction::SetKeyboardLayout(PhysicalKeyboardLayout::Us),
                    MenuTouchAction::SetKeyboardLayout(PhysicalKeyboardLayout::Jis),
                ),
                (
                    MenuTouchAction::SetSpaceWidthMode(SpaceWidthMode::GenkoFullWidth),
                    MenuTouchAction::SetSpaceWidthMode(SpaceWidthMode::MarkdownHalfWidth),
                ),
                (
                    MenuTouchAction::SetVerticalArrowMode(VerticalImeArrowMode::StandardIme),
                    MenuTouchAction::SetVerticalArrowMode(VerticalImeArrowMode::VisualDirection),
                ),
                (
                    MenuTouchAction::SetDraftFocusMode(false),
                    MenuTouchAction::SetDraftFocusMode(true),
                ),
                (
                    MenuTouchAction::SetAutoRubyMode(false),
                    MenuTouchAction::SetAutoRubyMode(true),
                ),
            ];
            for (row, (exp_left, exp_right)) in tab.rows.iter().zip(expected_pairs.iter()) {
                assert_eq!(
                    hit_test_overlay_menu(
                        w,
                        h,
                        &state,
                        row.left_btn.center_x(),
                        row.left_btn.center_y()
                    ),
                    *exp_left
                );
                assert_eq!(
                    hit_test_overlay_menu(
                        w,
                        h,
                        &state,
                        row.right_btn.center_x(),
                        row.right_btn.center_y()
                    ),
                    *exp_right
                );
            }

            let mut canvas = GrayCanvas::new(w, h);
            let mut fonts = SwashFontEngine::empty();
            render_overlay_menu(&mut canvas, &mut fonts, &state);
        }
    }
}
