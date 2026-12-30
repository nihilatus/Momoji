//! Unified modal-surface registration and static dispatcher.
//!
//! Priority order (highest first): `Pairing > OverlayMenu > Recovery > EditorOverlay`.
//! Render order (bottom to top) is derived directly as the reverse of
//! `PRIORITY_ORDER`: `EditorOverlay -> Recovery -> OverlayMenu -> Pairing`.
//! When `OverlayMenu` is open, `Recovery` is suppressed in the render stack
//! (matching historical backdrop behavior), while `Pairing` renders above
//! whichever backdrop is visible.
//!
//! Adding a new modal adds one row to `define_modals!` below;
//! `PRIORITY_ORDER`, `RENDER_ORDER`, and every
//! `#[deny(clippy::wildcard_enum_match_arm)]` dispatcher stay synchronized.

pub(in crate::app) mod editor_overlay;
pub(in crate::app) mod furigana_edit;
pub(in crate::app) mod lexicon_overlay;
pub(in crate::app) mod overlay_menu;
pub(in crate::app) mod pairing;
pub(in crate::app) mod recovery;
pub(in crate::app) mod zhuyin_overlay;

use crate::app::keymap::{EditorKeyCaps, InputContext, KeyDecision};
use crate::app::menu::TouchOutcome;
use crate::app::{PaneId, RefreshMode, WriterApp};
use crate::hardware::HardwareBackend;
use crate::kernel::{HardwareKeyStroke, ImePhase};

const fn reverse_modals<const N: usize>(mut order: [ActiveModal; N]) -> [ActiveModal; N] {
    let mut i = 0;
    while i < N / 2 {
        order.swap(i, N - 1 - i);
        i += 1;
    }
    order
}

macro_rules! define_modals {
    (
        $(
            $variant:ident => {
                module: $module:ident,
                input_context: $ctx:expr $(,)?
            }
        ),+ $(,)?
    ) => {
        /// Every focus-capturing modal surface registered in `app/`.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub(crate) enum ActiveModal {
            $( $variant, )+
        }

        impl ActiveModal {
            const COUNT: usize = [ $( Self::$variant, )+ ].len();

            /// Highest-priority input/focus order.
            pub(crate) const PRIORITY_ORDER: [Self; Self::COUNT] = [ $( Self::$variant, )+ ];

            /// Back-to-front canvas paint order (derived reverse of [`Self::PRIORITY_ORDER`]).
            pub(crate) const RENDER_ORDER: [Self; Self::COUNT] =
                reverse_modals(Self::PRIORITY_ORDER);

            #[deny(clippy::wildcard_enum_match_arm)]
            pub(crate) fn is_open(self, app: &WriterApp) -> bool {
                match self {
                    $( Self::$variant => $module::is_open(app), )+
                }
            }

            #[deny(clippy::wildcard_enum_match_arm)]
            pub(crate) fn is_visible_in_render_stack(self, app: &WriterApp) -> bool {
                match self {
                    $( Self::$variant => $module::is_visible_in_render_stack(app), )+
                }
            }

            #[deny(clippy::wildcard_enum_match_arm)]
            pub(crate) fn needs_fast_timer_tick(self, app: &WriterApp) -> bool {
                match self {
                    $( Self::$variant => $module::needs_fast_timer_tick(app), )+
                }
            }

            #[deny(clippy::wildcard_enum_match_arm)]
            pub(crate) fn to_input_context(self) -> InputContext {
                match self {
                    $( Self::$variant => $ctx, )+
                }
            }

            #[deny(clippy::wildcard_enum_match_arm)]
            pub(in crate::app) fn handle_key(
                self,
                app: &mut WriterApp,
                stroke: HardwareKeyStroke,
            ) -> ModalKeyResult {
                match self {
                    $( Self::$variant => $module::handle_key(app, stroke), )+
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
                    $( Self::$variant => $module::handle_touch(app, hw, lw, lh, lx, ly), )+
                }
            }

            #[deny(clippy::wildcard_enum_match_arm)]
            pub(in crate::app) fn render(self, app: &mut WriterApp) {
                match self {
                    $( Self::$variant => $module::render(app), )+
                }
            }
        }
    };
}

define_modals! {
    Pairing => {
        module: pairing,
        input_context: InputContext::PairingModal,
    },
    OverlayMenu => {
        module: overlay_menu,
        input_context: InputContext::OverlayMenu,
    },
    Recovery => {
        module: recovery,
        input_context: InputContext::RecoveryModal,
    },
    EditorOverlay => {
        module: editor_overlay,
        input_context: InputContext::EditorOverlay,
    },
}

/// Key handling outcome returned by an [`ActiveModal`] surface.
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

/// Touch handling outcome returned by an [`ActiveModal`] surface.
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

    /// Whether any lower-priority modal below `top` is currently open.
    pub(in crate::app) fn has_modal_below(&self, top: ActiveModal) -> bool {
        ActiveModal::PRIORITY_ORDER
            .into_iter()
            .skip_while(|&modal| modal != top)
            .skip(1)
            .any(|modal| modal.is_open(self))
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

    /// Single derivation of the focus state shared by keyboard and
    /// touch routing (see [`InputContext`] priority order).
    pub(crate) fn input_context(&self) -> InputContext {
        if let Some(modal) = self.active_modal() {
            modal.to_input_context()
        } else if self.outline_open() && self.outline_focused() {
            InputContext::OutlineList
        } else {
            InputContext::Editor
        }
    }

    pub(in crate::app) fn editor_key_caps(&self, stroke: HardwareKeyStroke) -> EditorKeyCaps {
        let primary_doc_id = self.pane(PaneId::Primary).document_id();
        let primary_read_only = self
            .document(primary_doc_id)
            .is_some_and(|doc| doc.is_read_only());
        let ime_prefs = self.config().ime;
        EditorKeyCaps {
            direction: self.config().direction,
            ime_idle: self.ime.phase() == ImePhase::Idle,
            ime_mode_toggle_key: self.ime.is_mode_toggle_key(stroke),
            ime_control_key: self.ime.is_ime_control_key(stroke, ime_prefs),
            split: self.workspace.is_split(),
            split_diff: self.is_split_diff_active(),
            outline_open: self.outline_open(),
            outline_focused: self.outline_focused(),
            modal_under_menu: self.has_modal_below(ActiveModal::OverlayMenu),
            draft_focus_mode: self.config().draft_focus_mode,
            // Outline section moves act on the primary document; the
            // editor acts on the active pane's document.
            read_only: if self.outline_focused() {
                primary_read_only
            } else {
                self.active_document().is_read_only()
            },
            ruby_features_enabled: self.typeset_profile.ruby_features_enabled,
        }
    }
}

#[cfg(test)]
mod tests;
