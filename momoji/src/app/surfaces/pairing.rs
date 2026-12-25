//! Bluetooth pairing modal surface (highest focus priority).

use super::{ModalKeyResult, ModalSurface, ModalTouchResult};
use crate::app::keymap::{AppCommand, KeyDecision};
use crate::app::menu::TouchOutcome;
use crate::app::{RefreshMode, WriterApp};
use crate::hardware::HardwareBackend;
use crate::kernel::{HardwareKeyStroke, KeyCode};
use crate::ui::{hit_test_pairing_dialog, render_pairing_dialog, PairingDialogAction};

pub(super) struct PairingSurface;

pub(in crate::app) fn resolve_key(stroke: HardwareKeyStroke) -> KeyDecision {
    if stroke.ctrl && !stroke.alt && !stroke.shift && stroke.key == KeyCode::R {
        return KeyDecision::Command(AppCommand::ForceFullRefresh);
    }
    if !stroke.ctrl && !stroke.alt && !stroke.shift && stroke.key == KeyCode::Escape {
        return KeyDecision::Command(AppCommand::PairingCancel);
    }
    KeyDecision::Ignore
}

pub(in crate::app) fn cancel_active_pairing(app: &mut WriterApp) -> RefreshMode {
    let Some(prompt) = app.bt.active_pairing_prompt().cloned() else {
        return RefreshMode::None;
    };
    if app.bt.cancel_pairing_prompt(prompt.id) {
        app.reset_pairing_modal_state();
        RefreshMode::ForceFull
    } else {
        RefreshMode::None
    }
}

pub(super) fn newly_rendered_prompt_id(app: &WriterApp) -> Option<u64> {
    app.bt
        .active_pairing_prompt()
        .map(|p| p.id)
        .filter(|&id| app.display.last_rendered_pairing_prompt_id() != Some(id))
}

impl ModalSurface for PairingSurface {
    fn is_open(app: &WriterApp) -> bool {
        app.has_active_pairing_prompt()
    }

    fn needs_fast_timer_tick(app: &WriterApp) -> bool {
        app.has_active_pairing_prompt()
    }

    fn handle_key(app: &mut WriterApp, stroke: HardwareKeyStroke) -> ModalKeyResult {
        let decision = resolve_key(stroke);
        if decision == KeyDecision::Command(AppCommand::ForceFullRefresh) {
            app.clear_phantom_gap();
            ModalKeyResult::Consumed {
                refresh: RefreshMode::ForceFull,
                decision,
            }
        } else if decision == KeyDecision::Command(AppCommand::PairingCancel) {
            let refresh = cancel_active_pairing(app);
            if refresh == RefreshMode::ForceFull {
                ModalKeyResult::CloseOnly { refresh, decision }
            } else {
                ModalKeyResult::Consumed { refresh, decision }
            }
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
        let prompt = app
            .bt
            .active_pairing_prompt()
            .cloned()
            .expect("pairing context implies an active prompt");
        let action = hit_test_pairing_dialog(lw, lh, &prompt, lx, ly);
        let outcome = TouchOutcome::PairingDialog(action);
        match action {
            PairingDialogAction::Confirm => {
                let refresh = if app.bt.confirm_pairing_prompt(prompt.id) {
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                };
                ModalTouchResult::Consumed { outcome, refresh }
            }
            PairingDialogAction::Cancel => {
                if app.bt.cancel_pairing_prompt(prompt.id) {
                    app.reset_pairing_modal_state();
                    ModalTouchResult::Closed {
                        outcome,
                        refresh: RefreshMode::ForceFull,
                    }
                } else {
                    ModalTouchResult::Consumed {
                        outcome,
                        refresh: RefreshMode::None,
                    }
                }
            }
            PairingDialogAction::None => ModalTouchResult::Outside {
                outcome,
                refresh: RefreshMode::None,
            },
        }
    }

    fn render(app: &mut WriterApp) {
        if let Some(prompt) = app.bt.active_pairing_prompt().cloned() {
            render_pairing_dialog(app.display.logical_canvas_mut(), &mut app.fonts, &prompt);
        }
    }
}
