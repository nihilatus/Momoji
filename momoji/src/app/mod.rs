//! - **Layer**: Layer 5（唯一應用編排層）
//! - **唯一職責**: 擁有 `WriterApp` 狀態機與封裝子協調器（`workspace/`、`persistence/`、`display/`、`keyboard/`、`menu/`、`surfaces/`），編排輸入、定時器、存檔排程與畫面組裝。
//! - **禁止事項**: 禁止定義硬體事實、禁止實作底層轉換演算法、禁止依賴 `runtime`、禁止在 `surfaces/` 之外硬寫模態優先序。
//! - **擴充接縫**: 新增焦點彈窗（如 `Dictionary`／`RubyEdit`）只需加入 `surfaces::ActiveModal`，編譯器強制補齊所有分派點。

mod diff_mode;
mod display;
mod keyboard;
mod keymap;
mod lexicon_adapter;
mod lifecycle;
mod menu;
mod outline;
mod persistence;
mod recovery;
mod ruby_utils;
mod surfaces;
mod timers;
mod workspace;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use display::DisplayState;
use menu::MenuOverlayState;
use persistence::PersistenceState;
use surfaces::editor_overlay::EditorOverlayLayout;

pub use crate::ui::LexiconTab;
pub use display::FramePerfBreakdown;
pub use lexicon_adapter::{
    build_ime_controller, build_ime_controller_with_lexicon, default_ime_note_provider,
    lexicon_ime_note_provider, load_composite_lexicon, LexiconNoteAdapter,
};
pub use lifecycle::TeardownReason;
pub use persistence::{FlushResult, PersistenceOutcome};
pub use surfaces::editor_overlay::{
    BindingInvalidReason, EditorOverlay, FuriganaEditState, ImeTarget, LexiconCandidate,
    LexiconCandidateKind, LexiconEntrySummary, LexiconOverlayState, LexiconSynonymGroupState,
    OverlayBindingToken, ZhuyinCandidate, ZhuyinOverlayState,
};
pub use timers::TickPerfBreakdown;

use crate::bluetooth::BluetoothService;
use crate::config::AppConfig;
use crate::hardware::DeviceState;
use crate::kernel::{DeviceCapabilities, ImeEngine};
use crate::lexicon::CompositeLexicon;
use crate::render::SwashFontEngine;
use crate::ui::{
    CandidateBarLayout, FuriganaOverlayLayout, LexiconOverlayLayout, ZhuyinOverlayLayout,
};
use crate::writer::{
    DraftRepository, ParagraphTree, RecoveryCandidate, RecoveryKind, TypesetProfile,
    WalReconcileEvent, WriterDocumentBuffer, TYPESET_PROFILE_JA,
};

pub use workspace::{
    DiffCache, DocumentId, DocumentState, OutlineCache, PaneDrawStamp, PaneId, PaneState,
    SplitDiffState, Workspace, WorkspaceMode,
};

/// Short status-bar notice shown when an edit is blocked on a read-only
/// document (Phase 4A).
pub(super) use crate::locale::active::READ_ONLY_NOTICE;

/// Controls whether a flushed IME conversion applies automatic Kanji furigana.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::app) enum AutoRubyCommitPolicy {
    #[default]
    FollowConfig,
    ForceEnable,
    ForceDisable,
}

/// Side-effect switches for `WriterApp::commit_ime_into_active_document_with`.
/// Defaults match the plain commit path: read-only notice shown, no phantom
/// clear, no inactive-pane sync, viewport reset to the cursor.
#[derive(Debug, Clone, Copy)]
pub(in crate::app) struct CommitImeOptions {
    pub show_read_only_notice: bool,
    pub sync_inactive_pane: bool,
    pub clear_phantom_gap: bool,
    pub reset_viewport: bool,
    pub auto_ruby: AutoRubyCommitPolicy,
}

impl Default for CommitImeOptions {
    fn default() -> Self {
        Self {
            show_read_only_notice: true,
            sync_inactive_pane: false,
            clear_phantom_gap: false,
            reset_viewport: true,
            auto_ruby: AutoRubyCommitPolicy::FollowConfig,
        }
    }
}

pub(super) const AUTOSAVE_INTERVAL: Duration = Duration::from_secs(30);
pub(super) const DISPLAY_RETRY_BACKOFFS_MS: &[u64] = &[100, 250, 500];
const NOTICE_DURATION: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshMode {
    None,
    FastDu,
    QualityGc16,
    ForceFull,
}

impl RefreshMode {
    pub fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::ForceFull, _) | (_, Self::ForceFull) => Self::ForceFull,
            (Self::QualityGc16, _) | (_, Self::QualityGc16) => Self::QualityGc16,
            (Self::FastDu, _) | (_, Self::FastDu) => Self::FastDu,
            _ => Self::None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitReason {
    ReturnToKobo,
    LowBattery,
}

pub struct WriterApp {
    config: AppConfig,
    typeset_profile: TypesetProfile,
    ime: Box<dyn ImeEngine>,
    lexicon: Arc<CompositeLexicon>,
    drafts: DraftRepository,
    fonts: SwashFontEngine,
    bt: BluetoothService,
    clipboard: String,
    active_keyboard_name: Option<String>,
    device_state: DeviceState,
    has_bluetooth: bool,
    device_name: &'static str,
    exit_requested: bool,
    exit_reason: Option<ExitReason>,
    last_candidate_bar: Option<CandidateBarLayout>,
    last_editor_overlay_layout: Option<EditorOverlayLayout>,
    status_notice: Option<(String, Instant)>,
    pending_recoveries: Vec<RecoveryCandidate>,
    pub(crate) editor_overlay: Option<EditorOverlay>,
    sim_time_offset: Duration,
    /// Optional frozen real-time base for `now()` (test mode only, via
    /// `freeze_sim_clock`): when set, `now()` is `base + offset` and
    /// advances only through `advance_virtual_time`, so virtual-time
    /// boundary checks (e.g. the 100 ms display-retry backoff against
    /// a 99 ms advance) are deterministic under machine load.
    sim_frozen_base: Option<Instant>,
    display: DisplayState,
    persistence: PersistenceState,
    workspace: Workspace,
    menu: MenuOverlayState,
    last_tick_perf: Option<timers::TickPerfBreakdown>,
}

/// Construction dependencies for [`WriterApp::new`].
pub struct WriterAppDeps {
    pub config: AppConfig,
    pub config_path: PathBuf,
    pub ime: Box<dyn ImeEngine>,
    pub lexicon: Arc<CompositeLexicon>,
    pub drafts: DraftRepository,
    pub fonts: SwashFontEngine,
    pub bt: BluetoothService,
    pub device_state: DeviceState,
    pub native_w: usize,
    pub native_h: usize,
}

impl WriterApp {
    pub fn new(deps: WriterAppDeps) -> Self {
        let WriterAppDeps {
            config,
            config_path,
            ime,
            lexicon,
            mut drafts,
            fonts,
            bt,
            device_state,
            native_w,
            native_h,
        } = deps;
        let perf = crate::sys_util::perf_debug_enabled();
        let t_app = perf.then(Instant::now);
        let wal_events = drafts.take_wal_reconcile_events();
        for event in &wal_events {
            eprintln!("[wal] {:?}", event);
        }
        let wal_notice = recovery::wal_reconcile_notice(&wal_events);
        let t_scan = perf.then(Instant::now);
        let pending_recoveries = drafts.scan_recovery_candidates();
        let scan_us = t_scan
            .map(|t| crate::sys_util::duration_us(t.elapsed()))
            .unwrap_or(0);
        if !pending_recoveries.is_empty() {
            eprintln!(
                "[recovery] Found {} recovery candidate(s): {:?}",
                pending_recoveries.len(),
                pending_recoveries
                    .iter()
                    .map(|c| (&c.draft_id, c.kind))
                    .collect::<Vec<_>>()
            );
        }

        let typeset_profile = TYPESET_PROFILE_JA;
        let t_load = perf.then(Instant::now);
        let document = match drafts.load_or_create_initial_tree(config.last_draft_id.as_deref()) {
            Ok(rec) => {
                let mut doc_buffer =
                    WriterDocumentBuffer::from_tree_with_profile(rec.tree, typeset_profile);
                doc_buffer.mark_save_point();
                DocumentState::open_clean(1, rec.summary.id, doc_buffer, false)
            }
            Err(err) => {
                eprintln!("[app] Failed to load or create initial draft: {}", err);
                let now_secs = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let mut doc_buffer = WriterDocumentBuffer::from_tree_with_profile(
                    ParagraphTree::from_str(""),
                    typeset_profile,
                );
                doc_buffer.mark_save_point();
                DocumentState::new_unsaved_fallback(
                    1,
                    format!("draft_{}_01.txt", now_secs),
                    doc_buffer,
                    crate::locale::active::format_draft_create_failed_unsaved(&err),
                    Instant::now(),
                )
            }
        };
        let load_us = t_load
            .map(|t| crate::sys_util::duration_us(t.elapsed()))
            .unwrap_or(0);
        let perf_doc_meta = perf.then(|| {
            (
                document.draft_id.clone(),
                document.buffer.byte_len(),
                document.buffer.paragraph_tree().para_count(),
            )
        });
        let (lw, lh) = config.orientation.logical_size(native_w, native_h);
        let last_saved_config = config.clone();
        let primary_pane = PaneState::new(1, &document.buffer);
        let secondary_pane = PaneState::new(1, &document.buffer);
        let documents = vec![document];

        let app = Self {
            config,
            typeset_profile,
            ime,
            lexicon,
            drafts,
            fonts,
            bt,
            clipboard: String::new(),
            active_keyboard_name: None,
            device_state,
            has_bluetooth: true,
            device_name: "Kobo",
            exit_requested: false,
            exit_reason: None,
            last_candidate_bar: None,
            last_editor_overlay_layout: None,
            status_notice: wal_notice.map(|msg| (msg, Instant::now() + NOTICE_DURATION)),
            pending_recoveries,
            editor_overlay: None,
            sim_time_offset: Duration::ZERO,
            sim_frozen_base: None,
            display: DisplayState::new(lw, lh, native_w, native_h),
            persistence: PersistenceState::new(config_path, last_saved_config),
            workspace: Workspace::new(documents, [primary_pane, secondary_pane]),
            menu: MenuOverlayState::new(),
            last_tick_perf: None,
        };
        if let (Some(t), Some((draft_id, bytes, paras))) = (t_app, perf_doc_meta) {
            eprintln!(
                "[perf][startup][app] app_new={} scan_recovery={} (candidates={}) load_initial_tree={} (id={} bytes={} paras={}) wal_events={}",
                crate::sys_util::PerfMs(t.elapsed()),
                crate::sys_util::perf_us_display(scan_us),
                app.pending_recoveries.len(),
                crate::sys_util::perf_us_display(load_us),
                draft_id,
                bytes,
                paras,
                wal_events.len(),
            );
        }
        app
    }

    pub fn config(&self) -> &AppConfig {
        &self.config
    }

    pub fn has_bluetooth(&self) -> bool {
        self.has_bluetooth
    }

    pub fn device_name(&self) -> &'static str {
        self.device_name
    }

    pub fn set_device_capabilities(&mut self, caps: DeviceCapabilities) {
        self.has_bluetooth = caps.has_bluetooth;
        self.device_name = caps.device_name;
        if !caps.has_bluetooth && self.menu.active_tab() == crate::ui::MenuTab::Bluetooth {
            self.menu.set_active_tab(crate::ui::MenuTab::Basic);
        }
    }

    pub fn typeset_profile(&self) -> TypesetProfile {
        self.typeset_profile
    }

    pub fn set_typeset_profile(&mut self, profile: TypesetProfile) {
        if self.typeset_profile != profile {
            self.drain_in_flight_save();
            self.typeset_profile = profile;
            self.fonts
                .set_vertical_gsub_lang_tag(profile.vertical_gsub_lang_tag);
            self.workspace.set_typeset_profile(profile);
            self.drafts.set_metrics_config(profile.metrics_config());
            self.display.bump_config_epoch();
            self.invalidate_display_state();
        }
    }

    pub fn lexicon(&self) -> &CompositeLexicon {
        &self.lexicon
    }

    pub fn lexicon_arc(&self) -> Arc<CompositeLexicon> {
        Arc::clone(&self.lexicon)
    }

    pub fn ime(&self) -> &dyn ImeEngine {
        self.ime.as_ref()
    }

    pub fn ime_mut(&mut self) -> &mut dyn ImeEngine {
        self.ime.as_mut()
    }

    pub fn drafts(&self) -> &DraftRepository {
        &self.drafts
    }

    pub fn drafts_mut(&mut self) -> &mut DraftRepository {
        &mut self.drafts
    }

    pub fn bt(&self) -> &BluetoothService {
        &self.bt
    }

    pub fn bt_mut(&mut self) -> &mut BluetoothService {
        &mut self.bt
    }

    pub fn device_state(&self) -> DeviceState {
        self.device_state
    }

    pub fn set_device_state(&mut self, state: DeviceState) {
        self.device_state = state;
    }

    pub fn active_keyboard_name(&self) -> Option<&str> {
        self.active_keyboard_name.as_deref()
    }

    /// Silent state sync for soft-sleep/wake transitions; live hotplug
    /// events must go through `handle_keyboard_lifecycle_changed`.
    pub fn set_active_keyboard_name(&mut self, name: Option<String>) {
        self.active_keyboard_name = name;
    }

    pub fn exit_requested(&self) -> bool {
        self.exit_requested
    }

    pub fn exit_reason(&self) -> Option<ExitReason> {
        self.exit_reason
    }

    // ---- Phase 4A workspace accessors (active pane/document views) ----

    /// Flags a document read-only (or clears the flag). Turning read-only
    /// on tears down any active editor overlay and discards IME composition
    /// and phantom gap in the active pane when the document is the active one.
    pub fn set_document_read_only(&mut self, document_id: DocumentId, read_only: bool) {
        if let Some(doc) = self.document_mut(document_id) {
            doc.set_read_only(read_only);
        }
        if read_only && document_id == self.active_document_id() {
            let _ = self.teardown_transient_modes(TeardownReason::WorkspaceOrDocChange);
        }
    }

    pub fn set_active_document_read_only(&mut self, read_only: bool) {
        let id = self.active_document_id();
        self.set_document_read_only(id, read_only);
    }

    pub fn has_active_pairing_prompt(&self) -> bool {
        self.bt.active_pairing_prompt().is_some()
    }

    pub fn clear_transient_notice(&mut self) {
        self.status_notice = None;
    }

    pub fn request_exit(&mut self, reason: ExitReason) {
        self.exit_requested = true;
        self.exit_reason = Some(reason);
    }

    pub fn mark_doc_dirty(&mut self) {
        let id = self.active_document_id();
        self.set_document_dirty(id, true);
    }

    pub(super) fn update_config(&mut self, update: impl FnOnce(&mut AppConfig)) {
        let before = self.config.clone();
        update(&mut self.config);
        if self.config != before {
            self.display.bump_config_epoch();
        }
        let now = self.now();
        self.persistence.sync_config_dirty(&self.config, now);
        if !self.config_dirty() {
            self.clear_dirty_since_if_clean();
        }
    }

    pub(super) fn now(&self) -> Instant {
        match self.sim_frozen_base {
            Some(base) => base + self.sim_time_offset,
            None => Instant::now() + self.sim_time_offset,
        }
    }

    /// Freezes the real-time base of `now()` at the current instant
    /// (test mode only; production never calls this). Afterwards
    /// `now()` advances exclusively through `advance_virtual_time`,
    /// making virtual-time boundary checks deterministic regardless
    /// of how much real time passes between test steps. Call once,
    /// right after construction.
    pub fn freeze_sim_clock(&mut self) {
        self.sim_frozen_base = Some(Instant::now());
    }

    pub fn advance_virtual_time(&mut self, delta: Duration) {
        self.observe_learning_dirty();
        self.sim_time_offset += delta;
    }

    pub fn has_phantom_gap(&self) -> bool {
        self.active_pane().phantom_gap().is_some()
    }

    pub fn last_candidate_bar(&self) -> Option<&CandidateBarLayout> {
        self.last_candidate_bar.as_ref()
    }

    pub fn last_furigana_layout(&self) -> Option<&FuriganaOverlayLayout> {
        match (
            self.editor_overlay.as_ref(),
            self.last_editor_overlay_layout.as_ref(),
        ) {
            (Some(EditorOverlay::FuriganaEdit(_)), Some(EditorOverlayLayout::Furigana(layout))) => {
                Some(layout)
            }
            _ => None,
        }
    }

    pub fn last_lexicon_layout(&self) -> Option<&LexiconOverlayLayout> {
        match (
            self.editor_overlay.as_ref(),
            self.last_editor_overlay_layout.as_ref(),
        ) {
            (Some(EditorOverlay::Lexicon(_)), Some(EditorOverlayLayout::Lexicon(layout))) => {
                Some(layout)
            }
            _ => None,
        }
    }

    pub fn last_zhuyin_layout(&self) -> Option<&ZhuyinOverlayLayout> {
        match (
            self.editor_overlay.as_ref(),
            self.last_editor_overlay_layout.as_ref(),
        ) {
            (Some(EditorOverlay::ZhuyinLookup(_)), Some(EditorOverlayLayout::Zhuyin(layout))) => {
                Some(layout)
            }
            _ => None,
        }
    }

    pub fn status_notice(&self) -> Option<&str> {
        self.status_notice.as_ref().map(|(s, _)| s.as_str())
    }

    pub fn save_error_notice(&self) -> Option<&str> {
        // Checks the active document first, then falls back to any other
        // open document so an inactive-pane failure stays visible.
        self.workspace.first_save_error_notice()
    }

    /// Clears the exit-save-failure latch only once no open document
    /// carries a save error any more (review P1-6).
    pub(super) fn clear_exit_save_failure_if_no_errors(&mut self) {
        if !self.workspace.has_any_save_error() {
            self.menu.clear_exit_save_failure();
        }
    }

    /// O(1) "current content == last persisted content" check (active doc).
    pub fn is_saved_state(&self) -> bool {
        self.active_document().is_saved_state()
    }

    /// Records the active document's current state as its save point.
    pub fn sync_last_saved_state(&mut self) {
        self.active_document_mut().sync_last_saved_state();
    }

    pub fn set_notice(&mut self, msg: impl Into<String>) {
        self.status_notice = Some((msg.into(), self.now() + NOTICE_DURATION));
    }
}

impl Drop for WriterApp {
    fn drop(&mut self) {
        self.drain_in_flight_save();
        self.persistence.shutdown_worker();
    }
}

#[cfg(test)]
mod tests;
