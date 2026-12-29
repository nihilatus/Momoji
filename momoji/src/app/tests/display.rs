use super::super::*;
use super::*;
use crate::app::DISPLAY_RETRY_BACKOFFS_MS;
use crate::bluetooth::PairingUiAction;
use crate::display::{DisplayBackend, DisplayError, DrawGrayRequest, Waveform};
use crate::kernel::{HardwareKeyStroke, KeyCode};
use crate::kernel::{PairingPrompt, PairingPromptKind};
use crate::render::dirty_rect::NativeDirtyRect;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, PartialEq, Eq)]
struct DrawCall {
    x: u16,
    y: u16,
    w: u16,
    h: u16,
    waveform: Waveform,
    is_flashing: bool,
}

struct RecordingDisplay {
    width: usize,
    height: usize,
    panel_pixels: RefCell<Vec<u8>>,
    scripted_results: RefCell<VecDeque<Result<(), DisplayError>>>,
    calls: RefCell<Vec<DrawCall>>,
    wait_for_complete_calls: Cell<usize>,
}

impl RecordingDisplay {
    fn new(width: usize, height: usize, sentinel: u8) -> Self {
        Self {
            width,
            height,
            panel_pixels: RefCell::new(vec![sentinel; width * height]),
            scripted_results: RefCell::new(VecDeque::new()),
            calls: RefCell::new(Vec::new()),
            wait_for_complete_calls: Cell::new(0),
        }
    }

    fn push_results(&self, results: impl IntoIterator<Item = Result<(), DisplayError>>) {
        self.scripted_results.borrow_mut().extend(results);
    }

    fn take_calls(&self) -> Vec<DrawCall> {
        std::mem::take(&mut *self.calls.borrow_mut())
    }

    fn panel_pixels(&self) -> Vec<u8> {
        self.panel_pixels.borrow().clone()
    }

    fn fill_panel(&self, value: u8) {
        self.panel_pixels.borrow_mut().fill(value);
    }

    fn wait_calls(&self) -> usize {
        self.wait_for_complete_calls.get()
    }
}

impl DisplayBackend for RecordingDisplay {
    fn width(&self) -> u16 {
        self.width as u16
    }

    fn height(&self) -> u16 {
        self.height as u16
    }

    fn draw_gray(&self, req: DrawGrayRequest<'_>) -> Result<(), DisplayError> {
        let DrawGrayRequest {
            data,
            width,
            height,
            x,
            y,
            waveform,
            is_flashing,
        } = req;
        let call = DrawCall {
            x,
            y,
            w: width,
            h: height,
            waveform,
            is_flashing,
        };
        self.calls.borrow_mut().push(call);
        let outcome = self
            .scripted_results
            .borrow_mut()
            .pop_front()
            .unwrap_or(Ok(()));
        outcome?;

        let w = usize::from(width);
        let h = usize::from(height);
        let x0 = usize::from(x);
        let y0 = usize::from(y);
        assert!(x0 + w <= self.width);
        assert!(y0 + h <= self.height);
        assert!(data.len() >= w * h);
        let mut panel = self.panel_pixels.borrow_mut();
        for row in 0..h {
            let dst_start = (y0 + row) * self.width + x0;
            let src_start = row * w;
            panel[dst_start..dst_start + w].copy_from_slice(&data[src_start..src_start + w]);
        }
        Ok(())
    }

    fn wait_for_complete(&self) -> Result<(), DisplayError> {
        self.wait_for_complete_calls
            .set(self.wait_for_complete_calls.get() + 1);
        Ok(())
    }
}

fn trigger_two_disjoint_dirty_regions(app: &mut WriterApp) {
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A));
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Space));
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Space));
}

#[test]
fn initial_full_refresh_failure_keeps_full_refresh_required_and_recovers() {
    let (mut app, root) = test_app("initial_full_failure");
    let (native_w, native_h) = app.native_size();
    let fb = RecordingDisplay::new(native_w, native_h, 0xAA);

    fb.push_results([Err(DisplayError::Os(libc::EBUSY))]);
    app.render_and_flush(&fb, RefreshMode::ForceFull);

    let failed_calls = fb.take_calls();
    assert_eq!(failed_calls.len(), 1);
    assert_eq!(
        failed_calls[0],
        DrawCall {
            x: 0,
            y: 0,
            w: native_w as u16,
            h: native_h as u16,
            waveform: Waveform::Gc16,
            is_flashing: true,
        }
    );
    assert!(app.needs_full_refresh());
    assert_eq!(app.pending_retry_mode(), RefreshMode::ForceFull);
    assert!(fb.panel_pixels().iter().all(|&p| p == 0xAA));
    assert_ne!(app.submitted_native_gray(), app.rendered_native_gray());

    app.render_and_flush(&fb, RefreshMode::FastDu);
    let recovery_calls = fb.take_calls();
    assert_eq!(recovery_calls.len(), 1);
    assert_eq!(recovery_calls[0], failed_calls[0]);
    assert!(!app.needs_full_refresh());
    assert_eq!(app.pending_retry_mode(), RefreshMode::None);
    assert_eq!(fb.panel_pixels(), app.rendered_native_gray());
    assert_eq!(app.submitted_native_gray(), app.rendered_native_gray());

    stop_test_app(app, root);
}

#[test]
fn sleep_invalidation_and_wake_full_refresh_failure_stays_full_refresh() {
    let (mut app, root) = test_app("sleep_wake_full_failure");
    let (native_w, native_h) = app.native_size();
    let fb = RecordingDisplay::new(native_w, native_h, 0xAA);

    app.render_and_flush(&fb, RefreshMode::ForceFull);
    fb.take_calls();
    assert!(!app.needs_full_refresh());

    // Simulate sleep screen written directly to framebuffer and display state invalidated.
    fb.fill_panel(0x55);
    app.invalidate_display_state();
    assert!(app.needs_full_refresh());

    fb.push_results([Err(DisplayError::Os(libc::EAGAIN))]);
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    let failed_calls = fb.take_calls();
    assert_eq!(failed_calls.len(), 1);
    assert!(failed_calls[0].is_flashing);
    assert_eq!(failed_calls[0].waveform, Waveform::Gc16);
    assert!(app.needs_full_refresh());
    assert!(fb.panel_pixels().iter().all(|&p| p == 0x55));

    app.render_and_flush(&fb, RefreshMode::FastDu);
    let recovery_calls = fb.take_calls();
    assert_eq!(recovery_calls.len(), 1);
    assert_eq!(
        recovery_calls[0],
        DrawCall {
            x: 0,
            y: 0,
            w: native_w as u16,
            h: native_h as u16,
            waveform: Waveform::Gc16,
            is_flashing: true,
        }
    );
    assert!(!app.needs_full_refresh());
    assert_eq!(fb.panel_pixels(), app.rendered_native_gray());

    stop_test_app(app, root);
}

#[test]
fn partial_refresh_second_rect_failure_commits_first_and_retries_only_second() {
    let (mut app, root) = test_app("partial_second_failure");
    let (native_w, native_h) = app.native_size();
    let fb = RecordingDisplay::new(native_w, native_h, 0xAA);

    app.render_and_flush(&fb, RefreshMode::ForceFull);
    fb.take_calls();

    trigger_two_disjoint_dirty_regions(&mut app);
    fb.push_results([Ok(()), Err(DisplayError::Os(libc::EBUSY))]);
    app.render_and_flush(&fb, RefreshMode::QualityGc16);

    let first_calls = fb.take_calls();
    assert_eq!(first_calls.len(), 2);
    assert!(!first_calls[0].is_flashing);
    assert!(!first_calls[1].is_flashing);
    assert_eq!(first_calls[0].waveform, Waveform::Gc16);
    assert_eq!(first_calls[1].waveform, Waveform::Gc16);

    let r0 = NativeDirtyRect {
        x: first_calls[0].x,
        y: first_calls[0].y,
        w: first_calls[0].w,
        h: first_calls[0].h,
    };
    let r1 = NativeDirtyRect {
        x: first_calls[1].x,
        y: first_calls[1].y,
        w: first_calls[1].w,
        h: first_calls[1].h,
    };
    assert_eq!(
        r0.extract_pixels(app.submitted_native_gray(), native_w),
        r0.extract_pixels(app.rendered_native_gray(), native_w)
    );
    assert_eq!(
        r0.extract_pixels(&fb.panel_pixels(), native_w),
        r0.extract_pixels(app.rendered_native_gray(), native_w)
    );
    assert_ne!(
        r1.extract_pixels(app.submitted_native_gray(), native_w),
        r1.extract_pixels(app.rendered_native_gray(), native_w)
    );
    assert_ne!(
        r1.extract_pixels(&fb.panel_pixels(), native_w),
        r1.extract_pixels(app.rendered_native_gray(), native_w)
    );
    assert_eq!(app.pending_retry_mode(), RefreshMode::QualityGc16);

    // Even if the next trigger is FastDu, pending QualityGc16 must not be downgraded and r0 is not resent.
    app.render_and_flush(&fb, RefreshMode::FastDu);
    let retry_calls = fb.take_calls();
    assert_eq!(retry_calls, vec![first_calls[1].clone()]);
    assert_eq!(fb.panel_pixels(), app.rendered_native_gray());
    assert_eq!(app.submitted_native_gray(), app.rendered_native_gray());
    assert_eq!(app.pending_retry_mode(), RefreshMode::None);

    stop_test_app(app, root);
}

#[test]
fn partial_refresh_first_rect_failure_aborts_second_and_retries_both() {
    let (mut app, root) = test_app("partial_first_failure");
    let (native_w, native_h) = app.native_size();
    let fb = RecordingDisplay::new(native_w, native_h, 0xAA);

    app.render_and_flush(&fb, RefreshMode::ForceFull);
    let before_panel = fb.panel_pixels();
    fb.take_calls();

    trigger_two_disjoint_dirty_regions(&mut app);
    fb.push_results([Err(DisplayError::Os(libc::EBUSY))]);
    app.render_and_flush(&fb, RefreshMode::FastDu);

    let failed_calls = fb.take_calls();
    assert_eq!(failed_calls.len(), 1);
    assert_eq!(failed_calls[0].waveform, Waveform::Du);
    assert!(!failed_calls[0].is_flashing);
    assert_eq!(fb.panel_pixels(), before_panel);
    assert_eq!(app.submitted_native_gray(), before_panel);

    app.render_and_flush(&fb, RefreshMode::FastDu);
    let retry_calls = fb.take_calls();
    assert_eq!(retry_calls.len(), 2);
    assert_eq!(fb.panel_pixels(), app.rendered_native_gray());
    assert_eq!(app.submitted_native_gray(), app.rendered_native_gray());
    assert_eq!(app.pending_retry_mode(), RefreshMode::None);

    stop_test_app(app, root);
}

#[test]
fn auto_retry_via_tick_timers_recovers_without_new_input_and_is_bounded() {
    // Part A: transient failure recovers automatically once retry timer fires.
    let (mut app, root) = test_app("auto_retry_transient");
    let (native_w, native_h) = app.native_size();
    let fb = RecordingDisplay::new(native_w, native_h, 0xAA);

    fb.push_results([Err(DisplayError::Os(libc::EBUSY))]);
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    assert_eq!(app.display_retry_attempts(), 1);
    assert!(app.has_display_retry_scheduled());
    assert_eq!(app.tick_timers(), RefreshMode::None);

    app.force_display_retry_due();
    let retry_mode = app.tick_timers();
    assert_eq!(retry_mode, RefreshMode::ForceFull);
    assert!(!app.has_display_retry_scheduled());

    app.render_and_flush(&fb, retry_mode);
    assert_eq!(fb.panel_pixels(), app.rendered_native_gray());
    assert_eq!(app.display_retry_attempts(), 0);
    assert_eq!(app.tick_timers(), RefreshMode::None);
    stop_test_app(app, root);

    // Part B: persistent failure stops scheduling background retries after 3 attempts,
    // but still recovers when hardware succeeds on a later user event.
    let (mut app, root) = test_app("auto_retry_bounded");
    let (native_w, native_h) = app.native_size();
    let fb = RecordingDisplay::new(native_w, native_h, 0xAA);
    fb.push_results(vec![Err(DisplayError::Os(libc::EIO)); 4]);

    app.render_and_flush(&fb, RefreshMode::ForceFull);
    assert_eq!(app.display_retry_attempts(), 1);
    assert!(app.has_display_retry_scheduled());

    for expected_attempt in 2..=DISPLAY_RETRY_BACKOFFS_MS.len() {
        app.force_display_retry_due();
        let mode = app.tick_timers();
        assert_eq!(mode, RefreshMode::ForceFull);
        app.render_and_flush(&fb, mode);
        assert_eq!(app.display_retry_attempts(), expected_attempt);
        assert!(app.has_display_retry_scheduled());
    }

    // Third retry (4th total attempt) exhausts the backoff table.
    app.force_display_retry_due();
    let final_retry = app.tick_timers();
    assert_eq!(final_retry, RefreshMode::ForceFull);
    app.render_and_flush(&fb, final_retry);
    assert_eq!(
        app.display_retry_attempts(),
        DISPLAY_RETRY_BACKOFFS_MS.len()
    );
    assert!(!app.has_display_retry_scheduled());
    assert_eq!(app.tick_timers(), RefreshMode::None);
    assert!(app.needs_full_refresh());
    assert_eq!(app.pending_retry_mode(), RefreshMode::ForceFull);

    // Once hardware recovers, even a FastDu event triggers the preserved full refresh.
    fb.take_calls();
    app.render_and_flush(&fb, RefreshMode::FastDu);
    let recovery_calls = fb.take_calls();
    assert_eq!(recovery_calls.len(), 1);
    assert!(recovery_calls[0].is_flashing);
    assert_eq!(recovery_calls[0].waveform, Waveform::Gc16);
    assert_eq!(fb.panel_pixels(), app.rendered_native_gray());
    assert_eq!(app.display_retry_attempts(), 0);
    stop_test_app(app, root);
}

#[test]
fn pairing_modal_does_not_ack_rendered_when_display_submit_fails() {
    let (mut app, root) = test_app("pairing_modal_fail_no_ack");
    let (native_w, native_h) = app.native_size();
    let fb = RecordingDisplay::new(native_w, native_h, 0xAA);

    app.render_and_flush(&fb, RefreshMode::ForceFull);
    fb.take_calls();

    let actions: Arc<Mutex<Vec<PairingUiAction>>> = Arc::new(Mutex::new(Vec::new()));
    let actions_cb = Arc::clone(&actions);
    let sink = app.bt.pairing_sink();
    sink.set_responder(Arc::new(move |action| {
        actions_cb.lock().unwrap().push(action);
    }));

    let prompt_id = sink.next_prompt_id();
    let fixture = momoji_test_support::pairing_prompt("hhkb_enter_839201");
    sink.show(PairingPrompt {
        id: prompt_id,
        kind: PairingPromptKind::EnterOnKeyboard,
        device_mac: fixture.device_mac,
        device_name: fixture.device_name,
        code: fixture.code,
        entered: fixture.entered,
        summary: crate::kernel::PairingSummaryKind::Custom(fixture.summary),
        confirmed_by_user: false,
    });

    let refresh = app.tick_timers();
    assert_eq!(refresh, RefreshMode::QualityGc16);

    fb.push_results([Err(DisplayError::Os(libc::EBUSY))]);
    app.render_and_flush(&fb, refresh);

    assert_eq!(fb.wait_calls(), 0);
    assert_eq!(app.last_rendered_pairing_prompt_id(), None);
    assert!(actions.lock().unwrap().is_empty());

    app.force_display_retry_due();
    let retry = app.tick_timers();
    assert_eq!(retry, RefreshMode::QualityGc16);
    app.render_and_flush(&fb, retry);

    assert_eq!(fb.wait_calls(), 1);
    assert_eq!(app.last_rendered_pairing_prompt_id(), Some(prompt_id));
    assert_eq!(
        actions.lock().unwrap().as_slice(),
        &[PairingUiAction::Rendered { prompt_id }]
    );
    assert_eq!(fb.panel_pixels(), app.rendered_native_gray());

    stop_test_app(app, root);
}

#[test]
fn split_portrait_render_skip_inactive_and_menu_close_leaves_no_ghost() {
    use crate::config::AppConfig;
    use crate::hardware::KoboHardware;
    use crate::kernel::ScreenOrientation;
    use crate::kernel::WritingDirection;
    use crate::ui::{compute_split_geometry, MenuTouchAction};

    let config = AppConfig {
        orientation: ScreenOrientation::Portrait0,
        direction: WritingDirection::Horizontal,
        ..AppConfig::default()
    };
    let (mut app, root) = test_app_with_native("split_portrait", config, 1072, 1448);
    let fb = RecordingDisplay::new(1072, 1448, 0xAA);
    app.drafts
        .save_draft("other.txt", "副原稿の本文です")
        .unwrap();
    app.doc_buffer_mut().insert("主原稿");
    app.mark_doc_dirty();
    assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
    assert!(app.set_pane_document(crate::app::PaneId::Secondary, "other.txt", false));
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    fb.take_calls();
    assert_eq!(fb.panel_pixels(), app.rendered_native_gray());

    let geometry = compute_split_geometry(1072, 1448, WritingDirection::Horizontal);
    let panel = fb.panel_pixels();
    // 3px pure-black divider row across the width.
    let divider_y = geometry.divider.center_y() as usize;
    for x in (0..1072).step_by(37) {
        assert_eq!(panel[divider_y * 1072 + x], 0x00, "divider at x={x}");
    }
    // Active primary title: solid black. Inactive secondary title:
    // white interior with a black top border.
    assert_eq!(panel[17 * 1072 + 100], 0x00);
    let secondary_top = geometry.secondary.top as usize;
    assert_eq!(panel[(secondary_top + 17) * 1072 + 100], 0xFF);
    assert_eq!(panel[(secondary_top + 1) * 1072 + 50], 0x00);
    let secondary_bottom = geometry.secondary.bottom as usize;
    let baseline_secondary: Vec<u8> = panel[secondary_top * 1072..secondary_bottom * 1072].to_vec();

    // Typing in the primary only: no draw call may intersect the
    // secondary pane, and its panel pixels stay byte-identical.
    let mode = app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A));
    assert_ne!(mode, RefreshMode::None);
    app.render_and_flush(&fb, mode);
    let calls = fb.take_calls();
    for call in &calls {
        let call_top = usize::from(call.y);
        let call_bottom = call_top + usize::from(call.h);
        assert!(
            call_bottom <= secondary_top || call_top >= secondary_bottom,
            "draw call {call:?} intersects inactive secondary pane"
        );
    }
    let panel = fb.panel_pixels();
    assert_eq!(
        panel[secondary_top * 1072..secondary_bottom * 1072],
        baseline_secondary[..],
        "inactive pane pixels must be preserved across primary typing"
    );

    // Menu open then close: the close path ForceFull-repaints both
    // panes, leaving no menu ghost anywhere on the panel.
    app.set_menu_open(true);
    app.render_and_flush(&fb, RefreshMode::QualityGc16);
    fb.take_calls();
    let mut hw = KoboHardware::detect();
    assert_eq!(
        app.apply_menu_action(MenuTouchAction::CloseMenu, &mut hw),
        RefreshMode::ForceFull
    );
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    assert_eq!(fb.panel_pixels(), app.rendered_native_gray());
    assert_eq!(app.submitted_native_gray(), app.rendered_native_gray());

    stop_test_app(app, root);
}

#[test]
fn split_large_font_edge_punctuation_and_selection_never_pollute_other_pane() {
    use crate::config::AppConfig;
    use crate::kernel::ScreenOrientation;
    use crate::kernel::WritingDirection;
    use crate::ui::{compute_split_geometry, SPLIT_TITLE_HEIGHT};

    let config = AppConfig {
        orientation: ScreenOrientation::Portrait0,
        direction: WritingDirection::Horizontal,
        font_size_px: 72,
        ..AppConfig::default()
    };
    let (mut app, root) = test_app_with_native("split_clip_72", config, 1072, 1448);
    let fb = RecordingDisplay::new(1072, 1448, 0xAA);
    app.drafts
        .save_draft("other.txt", "副原稿の本文です")
        .unwrap();
    // Edge-of-line kinsoku punctuation plus a long run of blank
    // (selected) full-width spaces in the primary pane.
    let primary = format!("{}、{}", "あ".repeat(30), "\u{3000}".repeat(30));
    let spaces_start = "あ".repeat(30).len() + "、".len();
    app.doc_buffer_mut().set_text(&primary, None, true);
    app.doc_buffer_mut()
        .set_cursor_and_selection(primary.len(), Some(spaces_start));
    assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
    assert!(app.set_pane_document(crate::app::PaneId::Secondary, "other.txt", false));
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    fb.take_calls();

    let geometry = compute_split_geometry(1072, 1448, WritingDirection::Horizontal);
    let panel = fb.panel_pixels();
    // The 3px divider row is pure black across the full width.
    assert_eq!(
        geometry.divider.bottom - geometry.divider.top,
        crate::ui::SPLIT_DIVIDER_THICKNESS
    );
    for y in geometry.divider.top as usize..geometry.divider.bottom as usize {
        assert!(
            panel[y * 1072..(y + 1) * 1072].iter().all(|&p| p == 0x00),
            "divider row {y} must be pure black"
        );
    }
    let secondary_top = geometry.secondary.top as usize;
    let secondary_bottom = geometry.secondary.bottom as usize;
    assert!(secondary_top >= SPLIT_TITLE_HEIGHT as usize);
    let baseline_secondary: Vec<u8> = panel[secondary_top * 1072..secondary_bottom * 1072].to_vec();

    // Editing the primary's long selected blank run must not touch
    // the inactive secondary pane (no draw call intersects it), and a
    // full repaint must reproduce its pixels byte-for-byte.
    let mode = app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A));
    assert_ne!(mode, RefreshMode::None);
    app.render_and_flush(&fb, mode);
    let calls = fb.take_calls();
    for call in &calls {
        let call_top = usize::from(call.y);
        let call_bottom = call_top + usize::from(call.h);
        assert!(
            call_bottom <= secondary_top || call_top >= secondary_bottom,
            "draw call {call:?} intersects inactive secondary pane"
        );
    }
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    let panel = fb.panel_pixels();
    assert_eq!(
        panel[secondary_top * 1072..secondary_bottom * 1072],
        baseline_secondary[..],
        "inactive pane pixels must be reproduced without primary-pane pollution"
    );

    stop_test_app(app, root);
}

#[test]
fn split_landscape_and_vertical_render_primary_placement() {
    use crate::config::AppConfig;
    use crate::kernel::ScreenOrientation;
    use crate::kernel::WritingDirection;
    use crate::ui::compute_split_geometry;

    let config = AppConfig {
        orientation: ScreenOrientation::Portrait0,
        direction: WritingDirection::Horizontal,
        ..AppConfig::default()
    };
    let (mut app, root) = test_app_with_native("split_landscape", config, 1448, 1072);
    let fb = RecordingDisplay::new(1448, 1072, 0xAA);

    // Single mode draws no title bar: top margin stays white.
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    fb.take_calls();
    assert_eq!(fb.panel_pixels()[17 * 1448 + 100], 0xFF);

    // Landscape + horizontal: primary left (black title), secondary right.
    assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    fb.take_calls();
    let panel = fb.panel_pixels();
    let geometry = compute_split_geometry(1448, 1072, WritingDirection::Horizontal);
    let divider_x = geometry.divider.center_x() as usize;
    for y in (0..900).step_by(37) {
        assert_eq!(panel[y * 1448 + divider_x], 0x00, "divider at y={y}");
    }
    assert_eq!(panel[17 * 1448 + 100], 0x00, "primary title black");
    assert_eq!(panel[17 * 1448 + 1300], 0xFF, "secondary title white");

    // Ctrl+L to vertical writing: primary moves to the RIGHT and the
    // mode switch repaints fully (flashing full-screen call present).
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::with_mods(KeyCode::L, false, true, false,)),
        RefreshMode::ForceFull
    );
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    let calls = fb.take_calls();
    assert!(
        calls
            .iter()
            .any(|c| c.is_flashing && usize::from(c.w) == 1448),
        "direction switch must fully repaint: {calls:?}"
    );
    let panel = fb.panel_pixels();
    assert_eq!(panel, app.rendered_native_gray());
    let geometry = compute_split_geometry(1448, 1072, WritingDirection::VerticalRl);
    let divider_x = geometry.divider.center_x() as usize;
    for y in (0..900).step_by(37) {
        assert_eq!(panel[y * 1448 + divider_x], 0x00, "divider at y={y}");
    }
    assert_eq!(panel[17 * 1448 + 100], 0xFF, "secondary (left) title white");
    assert_eq!(panel[17 * 1448 + 1300], 0x00, "primary (right) title black");

    stop_test_app(app, root);
}

#[test]
fn split_same_doc_primary_typing_redraws_inactive_pane() {
    use crate::config::AppConfig;
    use crate::kernel::{HardwareKeyStroke, KeyCode, ScreenOrientation, WritingDirection};
    use crate::ui::{compute_split_geometry, SPLIT_TITLE_HEIGHT};

    let config = AppConfig {
        orientation: ScreenOrientation::Portrait0,
        direction: WritingDirection::Horizontal,
        ime: crate::kernel::ImePrefs {
            native_mode: false,
            ..crate::kernel::ImePrefs::default()
        },
        ..AppConfig::default()
    };
    let (mut app, root) = test_app_with_native("split_same_doc_redraw", config, 1072, 1448);
    let fb = RecordingDisplay::new(1072, 1448, 0xAA);
    app.doc_buffer_mut()
        .set_text("あいうえお\nかきくけこ\nさしすせそ", None, true);
    assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    fb.take_calls();

    let geometry = compute_split_geometry(1072, 1448, WritingDirection::Horizontal);
    let secondary_top = (geometry.secondary.top + SPLIT_TITLE_HEIGHT) as usize;
    let secondary_bottom = geometry.secondary.bottom as usize;
    let baseline = fb.panel_pixels()[secondary_top * 1072..secondary_bottom * 1072].to_vec();

    // Type at the head of the shared document in the primary pane. The
    // keyboard wrapper pre-syncs the secondary pane's seen version, so
    // only the draw stamp can (and must) force its redraw.
    app.doc_buffer_mut().move_cursor(0, false);
    let mode = app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A));
    assert_eq!(mode, RefreshMode::QualityGc16);
    app.render_and_flush(&fb, mode);

    let calls = fb.take_calls();
    assert!(
        calls.iter().any(|c| {
            let top = usize::from(c.y);
            let bottom = top + usize::from(c.h);
            bottom > secondary_top && top < secondary_bottom
        }),
        "a draw call must update the secondary pane: {calls:?}"
    );
    let panel = fb.panel_pixels();
    assert_ne!(
        panel[secondary_top * 1072..secondary_bottom * 1072],
        baseline[..],
        "secondary pane must show the newly inserted text, not the stale frame"
    );
    assert_eq!(panel, app.rendered_native_gray());

    stop_test_app(app, root);
}

#[test]
fn split_focus_switch_leaves_no_phantom_or_ime_ghost() {
    use crate::config::AppConfig;
    use crate::kernel::{HardwareKeyStroke, KeyCode, ScreenOrientation, WritingDirection};
    use crate::ui::{compute_split_geometry, SPLIT_TITLE_HEIGHT};

    let config = AppConfig {
        orientation: ScreenOrientation::Portrait0,
        direction: WritingDirection::Horizontal,
        ..AppConfig::default()
    };
    let (mut app, root) = test_app_with_native("split_focus_ghost", config, 1072, 1448);
    let fb = RecordingDisplay::new(1072, 1448, 0xAA);
    app.doc_buffer_mut()
        .set_text("あいうえおかきくけこ", None, true);
    assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);

    // Backspace mid-document in the primary: phantom gap draws the
    // hidden "あ" in place.
    app.doc_buffer_mut().move_cursor("あ".len(), false);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Backspace)),
        RefreshMode::QualityGc16
    );
    assert!(app.has_phantom_gap());
    app.render_and_flush(&fb, RefreshMode::QualityGc16);
    fb.take_calls();

    let geometry = compute_split_geometry(1072, 1448, WritingDirection::Horizontal);
    let primary_top = (geometry.primary.top + SPLIT_TITLE_HEIGHT) as usize;
    let primary_bottom = geometry.primary.bottom as usize;
    let with_phantom = fb.panel_pixels()[primary_top * 1072..primary_bottom * 1072].to_vec();

    // Ctrl+W: phantom clears on focus switch; the leaving pane must be
    // redrawn without the ghost (only the stamp's has_ime_or_phantom
    // and is_active differ — edit_version is unchanged by the switch).
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::with_mods(KeyCode::W, false, true, false,)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.active_pane_id(), crate::app::PaneId::Secondary);
    assert!(app
        .pane(crate::app::PaneId::Primary)
        .phantom_gap()
        .is_none());
    app.render_and_flush(&fb, RefreshMode::QualityGc16);
    fb.take_calls();
    let without_phantom = fb.panel_pixels()[primary_top * 1072..primary_bottom * 1072].to_vec();
    assert_ne!(
        without_phantom, with_phantom,
        "leaving pane must be repainted without the phantom gap"
    );

    // IME preedit in the secondary, then Ctrl+W back: the commit lands
    // in the shared document and the leaving pane loses its underline.
    app.update_config(|config| config.ime.native_mode = true);
    let secondary_top2 = (geometry.secondary.top + SPLIT_TITLE_HEIGHT) as usize;
    let secondary_bottom2 = geometry.secondary.bottom as usize;
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A));
    app.render_and_flush(&fb, RefreshMode::QualityGc16);
    fb.take_calls();
    let with_preedit = fb.panel_pixels()[secondary_top2 * 1072..secondary_bottom2 * 1072].to_vec();
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::with_mods(KeyCode::W, false, true, false,)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.active_pane_id(), crate::app::PaneId::Primary);
    app.render_and_flush(&fb, RefreshMode::QualityGc16);
    fb.take_calls();
    let after_commit = fb.panel_pixels()[secondary_top2 * 1072..secondary_bottom2 * 1072].to_vec();
    assert_ne!(
        after_commit, with_preedit,
        "leaving pane must be repainted after IME commit on focus switch"
    );
    // The pending romaji "a" flushes to hiragana "あ" on commit.
    assert!(app.doc_buffer().text().ends_with('あ'));

    stop_test_app(app, root);
}

#[test]
fn split_secondary_document_change_redraws_region() {
    use crate::config::AppConfig;
    use crate::kernel::ScreenOrientation;
    use crate::kernel::WritingDirection;
    use crate::ui::{compute_split_geometry, SPLIT_TITLE_HEIGHT};

    let config = AppConfig {
        orientation: ScreenOrientation::Portrait0,
        direction: WritingDirection::Horizontal,
        ..AppConfig::default()
    };
    let (mut app, root) = test_app_with_native("split_secondary_change", config, 1072, 1448);
    let fb = RecordingDisplay::new(1072, 1448, 0xAA);
    app.doc_buffer_mut()
        .set_text("主原稿の本文です", None, true);
    app.drafts
        .save_draft("other.txt", "副原稿の内容です\n第二行目です\n第三行目です")
        .unwrap();
    assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    fb.take_calls();

    let geometry = compute_split_geometry(1072, 1448, WritingDirection::Horizontal);
    let secondary_top = (geometry.secondary.top + SPLIT_TITLE_HEIGHT) as usize;
    let secondary_bottom = geometry.secondary.bottom as usize;
    let baseline = fb.panel_pixels()[secondary_top * 1072..secondary_bottom * 1072].to_vec();

    assert!(app.set_pane_document(crate::app::PaneId::Secondary, "other.txt", false));
    app.render_and_flush(&fb, RefreshMode::QualityGc16);
    let calls = fb.take_calls();
    assert!(
        calls.iter().any(|c| {
            let top = usize::from(c.y);
            let bottom = top + usize::from(c.h);
            bottom > secondary_top && top < secondary_bottom
        }),
        "a draw call must update the secondary pane: {calls:?}"
    );
    let panel = fb.panel_pixels();
    // Boolean form: assert_ne! would dump both megabyte buffers.
    assert!(
        panel[secondary_top * 1072..secondary_bottom * 1072] != baseline[..],
        "secondary region must show the newly opened document"
    );
    assert_eq!(panel, app.rendered_native_gray());

    stop_test_app(app, root);
}

#[test]
fn normal_typing_stays_asynchronous_without_wait_for_complete() {
    let (mut app, root) = test_app("async_typing");
    let (native_w, native_h) = app.native_size();
    let fb = RecordingDisplay::new(native_w, native_h, 0xAA);

    app.render_and_flush(&fb, RefreshMode::ForceFull);
    let gc16_mode = app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A));
    app.render_and_flush(&fb, gc16_mode);
    let commit_mode = app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter));
    app.render_and_flush(&fb, commit_mode);
    app.render_and_flush(&fb, RefreshMode::FastDu);

    assert_eq!(fb.wait_calls(), 0);
    stop_test_app(app, root);
}

#[test]
fn outline_render_portrait_selection_focus_and_menu_no_ghost() {
    use crate::config::AppConfig;
    use crate::hardware::KoboHardware;
    use crate::kernel::ScreenOrientation;
    use crate::kernel::WritingDirection;
    use crate::ui::{compute_outline_geometry, MenuTouchAction};

    let config = AppConfig {
        orientation: ScreenOrientation::Portrait0,
        direction: WritingDirection::Horizontal,
        ..AppConfig::default()
    };
    let (mut app, root) = test_app_with_native("outline_portrait", config, 1072, 1448);
    let fb = RecordingDisplay::new(1072, 1448, 0xAA);
    let doc = "# 第一章\n本文一です\n## 小節\n本文です\n# 第二章\n本文二です\n# 第三章\n本文三です";
    app.doc_buffer_mut().set_text(doc, None, true);
    assert_eq!(app.toggle_outline(), RefreshMode::ForceFull);
    assert!(app.outline_focused());
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    fb.take_calls();
    assert_eq!(fb.panel_pixels(), app.rendered_native_gray());

    let panel_w = 1072usize;
    let panel = fb.panel_pixels();
    let geometry = compute_outline_geometry(1072, 1448, app.outline_entries().len(), 0);
    // 2px pure-black horizontal divider under the panel.
    let divider_y = geometry.divider.center_y() as usize;
    for x in (0..1072).step_by(37) {
        assert_eq!(panel[divider_y * panel_w + x], 0x00, "divider x={x}");
    }
    // Focused title bar is black at its right side (away from ×).
    let title_y = (geometry.title_rect.top + 17.0) as usize;
    assert_eq!(panel[title_y * panel_w + 900], 0x00, "focused title black");
    // Selected row (cursor is in # 第三章, entry 3) is inverted;
    // the first row's left edge stays white.
    let sel_y = geometry.row_rect(3).center_y() as usize;
    assert_eq!(
        panel[sel_y * panel_w + 2],
        0x00,
        "selected row inverted (selected={}, start={})",
        app.outline_selected_index(),
        app.outline_page_start()
    );
    let row0_y = geometry.row_rect(0).center_y() as usize;
    assert_eq!(panel[row0_y * panel_w + 2], 0xFF, "unselected row white");
    // The editor below the divider shows the manuscript.
    let editor_top = geometry.editor.top as usize;
    assert!(
        panel[editor_top * panel_w..(editor_top + 400) * panel_w]
            .iter()
            .any(|&p| p != 0xFF),
        "editor pane must render text under the outline"
    );

    // Escape: focus returns to the editor, title bar goes white.
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Escape)),
        RefreshMode::QualityGc16
    );
    assert!(!app.outline_focused());
    app.render_and_flush(&fb, RefreshMode::QualityGc16);
    // Settle any layout refinement, then snapshot the baseline.
    app.render_and_flush(&fb, RefreshMode::QualityGc16);
    fb.take_calls();
    let panel = fb.panel_pixels();
    assert_eq!(
        panel[title_y * panel_w + 900],
        0xFF,
        "unfocused title white"
    );
    let baseline = panel.clone();

    // Menu open then close: the ForceFull repaint of the outline
    // layout must leave the panel byte-identical to the baseline
    // (no menu ghost anywhere).
    app.set_menu_open(true);
    app.render_and_flush(&fb, RefreshMode::QualityGc16);
    fb.take_calls();
    let mut hw = KoboHardware::detect();
    assert_eq!(
        app.apply_menu_action(MenuTouchAction::CloseMenu, &mut hw),
        RefreshMode::ForceFull
    );
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    assert_eq!(fb.panel_pixels(), app.rendered_native_gray());
    assert_eq!(fb.panel_pixels(), baseline, "menu close left a ghost");

    stop_test_app(app, root);
}

#[test]
fn outline_render_all_screen_shapes_directions_and_empty_state() {
    use crate::config::AppConfig;
    use crate::kernel::ScreenOrientation;
    use crate::kernel::WritingDirection;
    use crate::ui::compute_outline_geometry;

    let mut doc = String::new();
    for i in 1..=30 {
        doc.push_str(&format!("# 第{i}章\n本文{i}です\n"));
    }
    for (index, (w, h, direction)) in [
        (1072usize, 1448usize, WritingDirection::Horizontal),
        (1072, 1448, WritingDirection::VerticalRl),
        (1448, 1072, WritingDirection::Horizontal),
        (1448, 1072, WritingDirection::VerticalRl),
    ]
    .into_iter()
    .enumerate()
    {
        let config = AppConfig {
            orientation: ScreenOrientation::Portrait0,
            direction,
            ..AppConfig::default()
        };
        let (mut app, root) = test_app_with_native(&format!("outline_shape_{index}"), config, w, h);
        let fb = RecordingDisplay::new(w, h, 0xAA);
        app.doc_buffer_mut().set_text(doc.clone(), None, true);
        assert_eq!(app.toggle_outline(), RefreshMode::ForceFull);
        app.render_and_flush(&fb, RefreshMode::ForceFull);
        fb.take_calls();
        assert_eq!(
            fb.panel_pixels(),
            app.rendered_native_gray(),
            "shape {index}"
        );

        let panel = fb.panel_pixels();
        let geometry =
            compute_outline_geometry(w, h, app.outline_entries().len(), app.outline_page_start());
        // 2px divider is pure black along its centre line.
        if geometry.vertical_divider {
            let x = geometry.divider.center_x() as usize;
            for y in (0..500).step_by(37) {
                assert_eq!(panel[y * w + x], 0x00, "shape {index} divider y={y}");
            }
            assert_eq!(geometry.panel.width(), 480.0, "shape {index} panel clamp");
        } else {
            let y = geometry.divider.center_y() as usize;
            for x in (0..w).step_by(37) {
                assert_eq!(panel[y * w + x], 0x00, "shape {index} divider x={x}");
            }
        }
        // With 30 chapters every shape paginates; the prev
        // button's black frame is visible at the panel bottom.
        let prev = geometry.prev_rect.expect("pagination expected");
        let corner_y = prev.top as usize;
        let corner_x = prev.left as usize;
        assert_eq!(
            panel[corner_y * w + corner_x],
            0x00,
            "shape {index} pagination frame"
        );
        // Focused title bar black away from the × glyph.
        let title_y = (geometry.title_rect.top + 17.0) as usize;
        let title_x = (geometry.panel.left + geometry.panel.width() * 0.8) as usize;
        assert_eq!(panel[title_y * w + title_x], 0x00, "shape {index} title");

        stop_test_app(app, root);
    }

    // Empty outline (no headings) renders cleanly.
    let config = AppConfig {
        orientation: ScreenOrientation::Portrait0,
        direction: WritingDirection::VerticalRl,
        ..AppConfig::default()
    };
    let (mut app, root) = test_app_with_native("outline_empty", config, 1072, 1448);
    let fb = RecordingDisplay::new(1072, 1448, 0xAA);
    app.doc_buffer_mut()
        .set_text("本文のみです\n第二行です", None, true);
    assert_eq!(app.toggle_outline(), RefreshMode::ForceFull);
    assert!(app.outline_entries().is_empty());
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    assert_eq!(fb.panel_pixels(), app.rendered_native_gray());
    // Closing returns to the single-pane layout cleanly.
    assert_eq!(app.close_outline(), RefreshMode::ForceFull);
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    assert_eq!(fb.panel_pixels(), app.rendered_native_gray());

    stop_test_app(app, root);
}

#[test]
fn sleep_screen_is_invariant_across_orientations_and_directions() {
    use crate::kernel::{ScreenOrientation, WriterFontFamily, WritingDirection};

    let (mut app, root) = test_app("sleep_screen_invariant");
    let baseline = app.render_sleep_screen();
    let (native_w, native_h) = app.native_size();
    assert_eq!(baseline.len(), native_w * native_h);

    let fonts = [
        WriterFontFamily::Mincho,
        WriterFontFamily::Gothic,
        WriterFontFamily::Kyokasho,
    ];
    let weights = [-2i8, 0, 4];
    let mut variant_idx = 0usize;
    for orientation in ScreenOrientation::ALL {
        for direction in [WritingDirection::VerticalRl, WritingDirection::Horizontal] {
            let font_family = fonts[variant_idx % fonts.len()];
            let font_weight = weights[variant_idx % weights.len()];
            variant_idx += 1;
            app.update_config(|cfg| {
                cfg.orientation = orientation;
                cfg.direction = direction;
                cfg.font_family = font_family;
                cfg.font_weight = font_weight;
            });

            let rendered = app.render_sleep_screen();
            assert_eq!(
                rendered, baseline,
                "sleep screen changed for orientation={orientation:?}, direction={direction:?}"
            );
        }
    }

    stop_test_app(app, root);
}
