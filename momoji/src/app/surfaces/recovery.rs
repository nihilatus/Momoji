//! Startup recovery modal surface (lowest modal priority; hidden under menu).

use super::{ModalKeyResult, ModalSurface, ModalTouchResult};
use crate::app::keymap::{AppCommand, KeyDecision};
use crate::app::menu::TouchOutcome;
use crate::app::{RefreshMode, WriterApp};
use crate::hardware::HardwareBackend;
use crate::kernel::{HardwareKeyStroke, KeyCode};
use crate::ui::{hit_test_recovery_dialog, render_recovery_dialog, RecoveryDialogAction};

pub(super) struct RecoverySurface;

pub(in crate::app) fn resolve_key(stroke: HardwareKeyStroke) -> KeyDecision {
    if stroke.ctrl && !stroke.alt && !stroke.shift && stroke.key == KeyCode::R {
        return KeyDecision::Command(AppCommand::ForceFullRefresh);
    }
    if !stroke.ctrl && !stroke.alt && !stroke.shift {
        return match stroke.key {
            KeyCode::Y => KeyDecision::Command(AppCommand::RecoveryAccept),
            KeyCode::N => KeyDecision::Command(AppCommand::RecoveryDiscard),
            KeyCode::Escape => KeyDecision::Command(AppCommand::RecoveryDefer),
            _ => KeyDecision::Ignore,
        };
    }
    KeyDecision::Ignore
}

impl ModalSurface for RecoverySurface {
    fn is_open(app: &WriterApp) -> bool {
        app.has_pending_recovery()
    }

    fn is_visible_in_render_stack(app: &WriterApp) -> bool {
        // Preserves backdrop rule: OverlayMenu hides Recovery underneath it,
        // while Pairing renders above whichever backdrop is visible.
        app.has_pending_recovery() && !app.menu.is_open()
    }

    fn handle_key(app: &mut WriterApp, stroke: HardwareKeyStroke) -> ModalKeyResult {
        let decision = resolve_key(stroke);
        if decision == KeyDecision::Command(AppCommand::ForceFullRefresh) {
            app.clear_phantom_gap();
            ModalKeyResult::Consumed {
                refresh: RefreshMode::ForceFull,
                decision,
            }
        } else if decision == KeyDecision::Command(AppCommand::RecoveryAccept) {
            app.accept_current_recovery();
            recovery_modal_key_result(app, decision)
        } else if decision == KeyDecision::Command(AppCommand::RecoveryDiscard) {
            app.discard_current_recovery();
            recovery_modal_key_result(app, decision)
        } else if decision == KeyDecision::Command(AppCommand::RecoveryDefer) {
            app.defer_current_recovery();
            recovery_modal_key_result(app, decision)
        } else {
            ModalKeyResult::Consumed {
                refresh: RefreshMode::None,
                decision,
            }
        }
    }

    #[deny(clippy::wildcard_enum_match_arm)]
    fn handle_touch<H: HardwareBackend>(
        app: &mut WriterApp,
        _hw: &mut H,
        lw: usize,
        lh: usize,
        lx: f32,
        ly: f32,
    ) -> ModalTouchResult {
        let action = hit_test_recovery_dialog(lw, lh, lx, ly);
        let outcome = TouchOutcome::RecoveryDialog(action);
        match action {
            RecoveryDialogAction::Accept => {
                app.accept_current_recovery();
                recovery_modal_touch_result(app, outcome)
            }
            RecoveryDialogAction::Discard => {
                app.discard_current_recovery();
                recovery_modal_touch_result(app, outcome)
            }
            RecoveryDialogAction::Defer => {
                app.defer_current_recovery();
                recovery_modal_touch_result(app, outcome)
            }
            RecoveryDialogAction::None => ModalTouchResult::Outside {
                outcome,
                refresh: RefreshMode::None,
            },
        }
    }

    fn render(app: &mut WriterApp) {
        if let Some(candidate) = app.current_recovery().cloned() {
            render_recovery_dialog(
                app.display.logical_canvas_mut(),
                &mut app.fonts,
                &candidate,
                app.pending_recoveries.len(),
            );
        }
    }
}

fn recovery_modal_key_result(app: &WriterApp, decision: KeyDecision) -> ModalKeyResult {
    if app.has_pending_recovery() {
        ModalKeyResult::Consumed {
            refresh: RefreshMode::ForceFull,
            decision,
        }
    } else {
        ModalKeyResult::CloseOnly {
            refresh: RefreshMode::ForceFull,
            decision,
        }
    }
}

fn recovery_modal_touch_result(app: &WriterApp, outcome: TouchOutcome) -> ModalTouchResult {
    if app.has_pending_recovery() {
        ModalTouchResult::Consumed {
            outcome,
            refresh: RefreshMode::ForceFull,
        }
    } else {
        ModalTouchResult::Closed {
            outcome,
            refresh: RefreshMode::ForceFull,
        }
    }
}
