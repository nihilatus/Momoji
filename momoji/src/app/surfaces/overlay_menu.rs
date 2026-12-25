//! Overlay-menu modal surface (dismisses on key and forwards plain input).

use super::{ModalKeyResult, ModalSurface, ModalTouchResult};
use crate::app::keymap::KeyDecision;
use crate::app::menu::TouchOutcome;
use crate::app::{RefreshMode, WriterApp};
use crate::hardware::HardwareBackend;
use crate::kernel::{HardwareKeyStroke, KeyCode};
use crate::ui::{hit_test_overlay_menu, render_overlay_menu, MenuTouchAction};

pub(super) struct OverlayMenuSurface;

/// Keys that close the overlay menu without forwarding to the underlying
/// `OutlineList` / `Editor` context (`Escape`, or any `Ctrl`/`Alt` chord).
pub(in crate::app) fn is_dismiss_only_key(stroke: HardwareKeyStroke) -> bool {
    stroke.key == KeyCode::Escape || stroke.ctrl || stroke.alt
}

impl ModalSurface for OverlayMenuSurface {
    fn is_open(app: &WriterApp) -> bool {
        app.menu.is_open()
    }

    fn needs_fast_timer_tick(app: &WriterApp) -> bool {
        app.menu.is_bluetooth_tab_open()
    }

    fn handle_key(app: &mut WriterApp, stroke: HardwareKeyStroke) -> ModalKeyResult {
        app.menu.dismiss_for_key();
        if is_dismiss_only_key(stroke) {
            ModalKeyResult::CloseOnly {
                refresh: RefreshMode::ForceFull,
                decision: KeyDecision::DismissMenuOnly,
            }
        } else {
            ModalKeyResult::CloseAndForward
        }
    }

    fn handle_touch<H: HardwareBackend>(
        app: &mut WriterApp,
        hw: &mut H,
        lw: usize,
        lh: usize,
        lx: f32,
        ly: f32,
    ) -> ModalTouchResult {
        let state = app.build_menu_state();
        let action = hit_test_overlay_menu(lw, lh, &state, lx, ly);
        let is_outside = action == MenuTouchAction::None;
        let outcome = TouchOutcome::Menu(action.clone());
        let refresh = app.apply_menu_action(action, hw);
        if !app.menu.is_open() {
            ModalTouchResult::Closed { outcome, refresh }
        } else if is_outside {
            ModalTouchResult::Outside { outcome, refresh }
        } else {
            ModalTouchResult::Consumed { outcome, refresh }
        }
    }

    fn render(app: &mut WriterApp) {
        let menu_state = app.build_menu_state();
        render_overlay_menu(
            app.display.logical_canvas_mut(),
            &mut app.fonts,
            &menu_state,
        );
    }
}
