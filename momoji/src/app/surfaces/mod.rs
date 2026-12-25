//! Unified modal-surface contract and single-point registration.
//!
//! Priority order (highest first): `Pairing > OverlayMenu > Recovery`.
//! Render order (bottom to top): `Recovery -> OverlayMenu -> Pairing`.
//! When `OverlayMenu` is open, `Recovery` is suppressed in the render stack
//! (matching historical backdrop behavior), while `Pairing` renders above
//! whichever backdrop is visible.
//!
//! Adding a new modal (e.g. `Dictionary` or `RubyEdit`) starts by adding a
//! variant to [`ActiveModal`]; `#[deny(clippy::wildcard_enum_match_arm)]`
//! forces every dispatch site to handle it explicitly at compile time.

pub(in crate::app) mod overlay_menu;
pub(in crate::app) mod pairing;
pub(in crate::app) mod recovery;

use crate::app::keymap::{InputContext, KeyDecision};
use crate::app::menu::TouchOutcome;
use crate::app::{RefreshMode, WriterApp};
use crate::hardware::HardwareBackend;
use crate::kernel::HardwareKeyStroke;

/// Every focus-capturing modal surface registered in `app/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ActiveModal {
    Pairing,
    OverlayMenu,
    Recovery,
}

impl ActiveModal {
    /// Highest-priority input/focus order.
    pub(crate) const PRIORITY_ORDER: [Self; 3] = [Self::Pairing, Self::OverlayMenu, Self::Recovery];

    /// Back-to-front canvas paint order.
    pub(crate) const RENDER_ORDER: [Self; 3] = [Self::Recovery, Self::OverlayMenu, Self::Pairing];

    #[deny(clippy::wildcard_enum_match_arm)]
    pub(crate) fn is_open(self, app: &WriterApp) -> bool {
        match self {
            Self::Pairing => pairing::PairingSurface::is_open(app),
            Self::OverlayMenu => overlay_menu::OverlayMenuSurface::is_open(app),
            Self::Recovery => recovery::RecoverySurface::is_open(app),
        }
    }

    #[deny(clippy::wildcard_enum_match_arm)]
    pub(crate) fn is_visible_in_render_stack(self, app: &WriterApp) -> bool {
        match self {
            Self::Pairing => pairing::PairingSurface::is_visible_in_render_stack(app),
            Self::OverlayMenu => overlay_menu::OverlayMenuSurface::is_visible_in_render_stack(app),
            Self::Recovery => recovery::RecoverySurface::is_visible_in_render_stack(app),
        }
    }

    #[deny(clippy::wildcard_enum_match_arm)]
    pub(crate) fn needs_fast_timer_tick(self, app: &WriterApp) -> bool {
        match self {
            Self::Pairing => pairing::PairingSurface::needs_fast_timer_tick(app),
            Self::OverlayMenu => overlay_menu::OverlayMenuSurface::needs_fast_timer_tick(app),
            Self::Recovery => recovery::RecoverySurface::needs_fast_timer_tick(app),
        }
    }

    #[deny(clippy::wildcard_enum_match_arm)]
    pub(crate) fn to_input_context(self) -> InputContext {
        match self {
            Self::Pairing => InputContext::PairingModal,
            Self::OverlayMenu => InputContext::OverlayMenu,
            Self::Recovery => InputContext::RecoveryModal,
        }
    }

    #[deny(clippy::wildcard_enum_match_arm)]
    pub(in crate::app) fn handle_key(
        self,
        app: &mut WriterApp,
        stroke: HardwareKeyStroke,
    ) -> ModalKeyResult {
        match self {
            Self::Pairing => pairing::PairingSurface::handle_key(app, stroke),
            Self::OverlayMenu => overlay_menu::OverlayMenuSurface::handle_key(app, stroke),
            Self::Recovery => recovery::RecoverySurface::handle_key(app, stroke),
        }
    }

    #[deny(clippy::wildcard_enum_match_arm)]
    pub(in crate::app) fn handle_touch<H: HardwareBackend>(
        self,
        app: &mut WriterApp,
        hw: &mut H,
        lw: usize,
        lh: usize,
        lx: f32,
        ly: f32,
    ) -> ModalTouchResult {
        match self {
            Self::Pairing => pairing::PairingSurface::handle_touch(app, hw, lw, lh, lx, ly),
            Self::OverlayMenu => {
                overlay_menu::OverlayMenuSurface::handle_touch(app, hw, lw, lh, lx, ly)
            }
            Self::Recovery => recovery::RecoverySurface::handle_touch(app, hw, lw, lh, lx, ly),
        }
    }

    #[deny(clippy::wildcard_enum_match_arm)]
    pub(in crate::app) fn render(self, app: &mut WriterApp) {
        match self {
            Self::Pairing => pairing::PairingSurface::render(app),
            Self::OverlayMenu => overlay_menu::OverlayMenuSurface::render(app),
            Self::Recovery => recovery::RecoverySurface::render(app),
        }
    }
}

/// Key handling outcome returned by a [`ModalSurface`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum ModalKeyResult {
    /// Modal remains open (or declined to act) and swallowed the key.
    Consumed {
        refresh: RefreshMode,
        decision: KeyDecision,
    },
    /// Modal dismissed itself and swallowed the key.
    CloseOnly {
        refresh: RefreshMode,
        decision: KeyDecision,
    },
    /// Modal dismissed itself and asks the dispatcher to forward the key
    /// to the underlying `OutlineList` / `Editor` context (forcing a full
    /// repaint to erase modal pixels).
    CloseAndForward,
}

/// Touch handling outcome returned by a [`ModalSurface`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum ModalTouchResult {
    /// Touch hit an active control inside the modal and kept it open.
    Consumed {
        outcome: TouchOutcome,
        refresh: RefreshMode,
    },
    /// Touch dismissed or completed the modal.
    Closed {
        outcome: TouchOutcome,
        refresh: RefreshMode,
    },
    /// Touch fell outside actionable controls; swallowed by the modal.
    Outside {
        outcome: TouchOutcome,
        refresh: RefreshMode,
    },
}

impl ModalTouchResult {
    #[deny(clippy::wildcard_enum_match_arm)]
    pub(in crate::app) fn into_outcome_and_refresh(self) -> (TouchOutcome, RefreshMode) {
        match self {
            Self::Consumed { outcome, refresh } => (outcome, refresh),
            Self::Closed { outcome, refresh } => (outcome, refresh),
            Self::Outside { outcome, refresh } => (outcome, refresh),
        }
    }
}

/// Common lifecycle/dispatch contract implemented by every modal surface.
pub(in crate::app) trait ModalSurface {
    fn is_open(app: &WriterApp) -> bool;

    fn is_visible_in_render_stack(app: &WriterApp) -> bool {
        Self::is_open(app)
    }

    fn needs_fast_timer_tick(_app: &WriterApp) -> bool {
        false
    }

    fn handle_key(app: &mut WriterApp, stroke: HardwareKeyStroke) -> ModalKeyResult;

    fn handle_touch<H: HardwareBackend>(
        app: &mut WriterApp,
        hw: &mut H,
        lw: usize,
        lh: usize,
        lx: f32,
        ly: f32,
    ) -> ModalTouchResult;

    fn render(app: &mut WriterApp);
}

impl WriterApp {
    /// Highest-priority currently open modal, if any.
    pub(crate) fn active_modal(&self) -> Option<ActiveModal> {
        ActiveModal::PRIORITY_ORDER
            .into_iter()
            .find(|modal| modal.is_open(self))
    }

    pub(in crate::app) fn has_any_modal(&self) -> bool {
        self.active_modal().is_some()
    }

    pub(in crate::app) fn any_modal_needs_fast_tick(&self) -> bool {
        ActiveModal::PRIORITY_ORDER
            .into_iter()
            .any(|modal| modal.needs_fast_timer_tick(self))
    }

    /// Renders every visible modal in back-to-front order and returns the
    /// pairing prompt ID if it has not yet been acknowledged on screen.
    pub(in crate::app) fn render_active_modals(&mut self) -> Option<u64> {
        for modal in ActiveModal::RENDER_ORDER {
            if modal.is_visible_in_render_stack(self) {
                modal.render(self);
            }
        }
        pairing::newly_rendered_prompt_id(self)
    }
}

#[cfg(test)]
mod tests;
