//! Startup recovery modal surface (lowest modal priority; hidden under menu).

use super::{ModalKeyResult, ModalTouchResult};
use crate::app::keymap::{AppCommand, KeyDecision};
use crate::app::menu::TouchOutcome;
use crate::app::{RefreshMode, WriterApp};
use crate::hardware::HardwareBackend;
use crate::kernel::{HardwareKeyStroke, KeyCode};
use crate::ui::{
    hit_test_recovery_dialog, render_recovery_dialog_with_sheet_cells, RecoveryDialogAction,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RecoveryKeyAction {
    Command(AppCommand),
    Accept,
    Discard,
    Defer,
    Ignore,
}

pub(super) fn resolve_key(stroke: HardwareKeyStroke) -> RecoveryKeyAction {
    if let Some(cmd) = crate::app::keymap::resolve_frontlight_key(stroke) {
        return RecoveryKeyAction::Command(cmd);
    }
    if crate::app::keymap::is_global_refresh_key(stroke) {
        return RecoveryKeyAction::Command(AppCommand::ForceFullRefresh);
    }
    if !stroke.ctrl && !stroke.alt && !stroke.shift {
        return match stroke.key {
            KeyCode::Y => RecoveryKeyAction::Accept,
            KeyCode::N => RecoveryKeyAction::Discard,
            KeyCode::Escape => RecoveryKeyAction::Defer,
            _ => RecoveryKeyAction::Ignore,
        };
    }
    RecoveryKeyAction::Ignore
}

pub(super) fn is_open(app: &WriterApp) -> bool {
    app.has_pending_recovery()
}

pub(super) fn is_visible_in_render_stack(app: &WriterApp) -> bool {
    // Preserves backdrop rule: OverlayMenu hides Recovery underneath it,
    // while Pairing renders above whichever backdrop is visible.
    app.has_pending_recovery() && !app.menu.is_open()
}

pub(super) fn needs_fast_timer_tick(_app: &WriterApp) -> bool {
    false
}

#[deny(clippy::wildcard_enum_match_arm)]
pub(super) fn handle_key(app: &mut WriterApp, stroke: HardwareKeyStroke) -> ModalKeyResult {
    match resolve_key(stroke) {
        RecoveryKeyAction::Command(AppCommand::ForceFullRefresh) => {
            app.clear_phantom_gap();
            ModalKeyResult::Consumed {
                refresh: RefreshMode::ForceFull,
                decision: KeyDecision::Command(AppCommand::ForceFullRefresh),
            }
        }
        RecoveryKeyAction::Command(cmd) => ModalKeyResult::Consumed {
            refresh: RefreshMode::None,
            decision: KeyDecision::Command(cmd),
        },
        RecoveryKeyAction::Accept => {
            app.accept_current_recovery();
            recovery_modal_key_result(app, KeyDecision::Ignore)
        }
        RecoveryKeyAction::Discard => {
            app.discard_current_recovery();
            recovery_modal_key_result(app, KeyDecision::Ignore)
        }
        RecoveryKeyAction::Defer => {
            app.defer_current_recovery();
            recovery_modal_key_result(app, KeyDecision::Ignore)
        }
        RecoveryKeyAction::Ignore => ModalKeyResult::Consumed {
            refresh: RefreshMode::None,
            decision: KeyDecision::Ignore,
        },
    }
}

#[deny(clippy::wildcard_enum_match_arm)]
pub(super) fn handle_touch<H: HardwareBackend>(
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

pub(super) fn render(app: &mut WriterApp) {
    if let Some(candidate) = app.current_recovery().cloned() {
        let genko_cells_per_sheet = app.typeset_profile.genko_cells_per_sheet();
        render_recovery_dialog_with_sheet_cells(
            app.display.logical_canvas_mut(),
            &mut app.fonts,
            &candidate,
            app.pending_recoveries.len(),
            genko_cells_per_sheet,
        );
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
