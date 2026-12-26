//! Single authoritative teardown boundary for transient overlays and IME
//! composition across sleep, shutdown, system modals, menus, workspace
//! transitions, and keyboard disconnects.

use crate::app::keyboard::CommitImeOptions;
use crate::app::WriterApp;

/// Trigger passed to [`WriterApp::teardown_transient_modes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeardownReason {
    Sleep,
    Shutdown,
    SystemModalPreempt,
    MenuOpen,
    WorkspaceOrDocChange,
    KeyboardDisconnected,
}

impl WriterApp {
    /// Closes transient secondary overlays and reconciles body IME / menu
    /// state according to `reason`.
    ///
    /// Guarantees `self.editor_overlay` is `None` and
    /// `self.ime_target() == ImeTarget::BodyEditor` on return.
    ///
    /// Returns `true` iff an active `EditorOverlay` was actually closed.
    #[deny(clippy::wildcard_enum_match_arm)]
    pub fn teardown_transient_modes(&mut self, reason: TeardownReason) -> bool {
        // 1. Always close any EditorOverlay first (discards ruby IME, restores
        //    saved body ImePrefs and `learning_enabled = true`).
        let closed_overlay = self.close_editor_overlay_inner();
        self.last_furigana_layout = None;
        self.last_lexicon_layout = None;

        // 2. Reconcile BodyEditor IME and OverlayMenu (guaranteed BodyEditor now).
        match reason {
            TeardownReason::Sleep | TeardownReason::Shutdown => {
                self.menu.close();
                self.menu.disarm_exit_confirm();
                self.flush_or_discard_body_ime(false);
                self.last_candidate_bar = None;
                self.clear_phantom_gap();
            }
            TeardownReason::SystemModalPreempt => {
                // Keep OverlayMenu untouched so Pairing can render over it
                // per `app/surfaces/mod.rs`.
                self.flush_or_discard_body_ime(false);
                self.last_candidate_bar = None;
                self.clear_phantom_gap();
            }
            TeardownReason::WorkspaceOrDocChange => {
                self.flush_or_discard_body_ime(true);
                self.last_candidate_bar = None;
                self.clear_phantom_gap();
            }
            TeardownReason::MenuOpen => {
                // Preserve existing OverlayMenu + body-IME behavior (e.g.
                // flushing body preedit only when toggling to alphanumeric).
            }
            TeardownReason::KeyboardDisconnected => {
                // EditorOverlay is already closed above; leave body editor
                // and menu intact.
            }
        }
        closed_overlay
    }

    fn flush_or_discard_body_ime(&mut self, reset_viewport: bool) {
        if self.active_document().is_read_only() {
            let _ = self.ime.discard_composition();
        } else {
            let _ = self.commit_ime_into_active_document_with(CommitImeOptions {
                show_read_only_notice: false,
                sync_inactive_pane: true,
                clear_phantom_gap: true,
                reset_viewport,
                auto_ruby: crate::app::keyboard::AutoRubyCommitPolicy::FollowConfig,
            });
        }
    }
}
