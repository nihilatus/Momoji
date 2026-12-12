mod display;
mod keyboard;
mod menu;
mod timers;

use crate::bluetooth::{BluetoothService, BtCommand};
use crate::config::AppConfig;
use crate::hardware::DeviceState;
use crate::ime::JapaneseImeController;
use crate::render::{GrayCanvas, SwashFontEngine};
use crate::ui::{CandidateBarLayout, MenuTab, WriterViewport};
use crate::writer::{DraftRepository, PhantomDeletionGap, WriterDocumentBuffer};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub(super) const AUTOSAVE_INTERVAL: Duration = Duration::from_secs(30);
const DELETE_REFLOW_DELAY: Duration = Duration::from_millis(400);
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

pub struct WriterApp {
    pub config: AppConfig,
    pub config_path: PathBuf,
    pub doc_buffer: WriterDocumentBuffer,
    pub ime: JapaneseImeController,
    pub drafts: DraftRepository,
    pub current_draft_id: String,
    pub doc_dirty: bool,
    pub viewport: WriterViewport,
    pub fonts: SwashFontEngine,
    pub bt: BluetoothService,
    pub clipboard: String,
    pub menu_open: bool,
    pub active_tab: MenuTab,
    pub exit_confirm_armed: bool,
    pub draft_page: usize,
    pub bt_page: usize,
    pub active_keyboard_name: Option<String>,
    pub device_state: DeviceState,
    pub exit_requested: bool,
    pub did_sleep: bool,
    pub(super) last_candidate_bar: Option<CandidateBarLayout>,
    pub(super) phantom_gap: Option<PhantomDeletionGap>,
    pub(super) phantom_deadline: Option<Instant>,
    pub(super) status_notice: Option<(String, Instant)>,
    pub(super) last_autosave_at: Instant,
    pub(super) logical_canvas: GrayCanvas,
    pub(super) prev_native_gray: Vec<u8>,
    pub(super) curr_native_gray: Vec<u8>,
    pub(super) native_w: usize,
    pub(super) native_h: usize,
    pub(super) has_drawn_once: bool,
}

impl WriterApp {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: AppConfig,
        config_path: PathBuf,
        mut ime: JapaneseImeController,
        mut drafts: DraftRepository,
        fonts: SwashFontEngine,
        bt: BluetoothService,
        device_state: DeviceState,
        native_w: usize,
        native_h: usize,
    ) -> Self {
        ime.japanese_mode = config.japanese_mode;
        ime.keyboard_layout = config.keyboard_layout;
        ime.space_width_mode = config.space_width_mode;
        ime.vertical_arrow_mode = config.vertical_arrow_mode;

        let initial = drafts.load_or_create_initial(config.last_draft_id.as_deref());
        let doc_buffer = WriterDocumentBuffer::new(initial.content);
        let (lw, lh) = config.orientation.logical_size(native_w, native_h);

        Self {
            config,
            config_path,
            doc_buffer,
            ime,
            drafts,
            current_draft_id: initial.summary.id,
            doc_dirty: false,
            viewport: WriterViewport::default(),
            fonts,
            bt,
            clipboard: String::new(),
            menu_open: false,
            active_tab: MenuTab::Basic,
            exit_confirm_armed: false,
            draft_page: 0,
            bt_page: 0,
            active_keyboard_name: None,
            device_state,
            exit_requested: false,
            did_sleep: false,
            last_candidate_bar: None,
            phantom_gap: None,
            phantom_deadline: None,
            status_notice: None,
            last_autosave_at: Instant::now(),
            logical_canvas: GrayCanvas::new(lw, lh),
            prev_native_gray: vec![0xFFu8; native_w * native_h],
            curr_native_gray: vec![0xFFu8; native_w * native_h],
            native_w,
            native_h,
            has_drawn_once: false,
        }
    }

    pub fn save_config(&self) {
        let _ = self.config.save_file(&self.config_path);
    }

    pub fn flush_and_save_draft(&mut self, show_notice: bool) {
        let flushed = self.ime.flush_and_commit_all();
        if !flushed.is_empty() {
            self.doc_buffer.insert(&flushed);
            self.doc_dirty = true;
        }
        self.drafts
            .save_draft(&self.current_draft_id, self.doc_buffer.text());
        self.doc_dirty = false;
        self.last_autosave_at = Instant::now();
        self.config.last_draft_id = Some(self.current_draft_id.clone());
        self.save_config();
        if show_notice {
            self.set_notice(format!("保存しました: {}", self.current_draft_id));
        }
    }

    pub(super) fn create_and_switch_new_draft(&mut self) {
        self.clear_phantom_gap();
        self.flush_and_save_draft(false);
        let rec = self.drafts.create_new_draft();
        self.current_draft_id = rec.summary.id;
        self.doc_buffer.set_text("", Some(0), true);
        self.doc_dirty = false;
        self.viewport.reset_to_cursor();
        self.config.last_draft_id = Some(self.current_draft_id.clone());
        self.save_config();
        self.set_notice(format!("新規原稿: {}", self.current_draft_id));
    }

    pub fn set_notice(&mut self, msg: impl Into<String>) {
        self.status_notice = Some((msg.into(), Instant::now() + NOTICE_DURATION));
    }

    pub fn handle_keyboard_state_changed(&mut self, active_name: Option<String>) -> RefreshMode {
        if self.active_keyboard_name == active_name {
            return RefreshMode::None;
        }
        eprintln!("[app] Active keyboard changed -> {:?}", active_name);
        let connected = active_name.is_some();
        self.active_keyboard_name = active_name.clone();
        match active_name {
            Some(name) => self.set_notice(format!("キーボード接続: {}", name)),
            None => self.set_notice("キーボード切断"),
        }
        // Inform BT worker so host-side backoff reconnect can kick in after unexpected disconnect
        // (and cancel pending retries as soon as the keyboard comes back on its own).
        self.bt.send(BtCommand::NotifyEvdevState { connected });
        // Keep the Bluetooth tab's D-Bus device list in sync with live evdev attach/detach
        if self.menu_open && self.active_tab == MenuTab::Bluetooth {
            self.bt.send(BtCommand::Refresh);
        }
        RefreshMode::QualityGc16
    }

    pub(super) fn record_phantom_delete(&mut self, anchor_byte: usize, deleted: &str, forward: bool) {
        if deleted.contains('\n') {
            self.clear_phantom_gap();
            return;
        }
        match self.phantom_gap.as_mut() {
            Some(existing) if !forward && existing.anchor_byte == anchor_byte + deleted.len() => {
                existing.anchor_byte = anchor_byte;
                existing.hidden_text.insert_str(0, deleted);
                existing.cursor_at_gap_end = false;
            }
            Some(existing) if forward && existing.anchor_byte == anchor_byte => {
                existing.hidden_text.push_str(deleted);
                existing.cursor_at_gap_end = true;
            }
            _ => {
                self.phantom_gap = Some(PhantomDeletionGap {
                    anchor_byte,
                    hidden_text: deleted.to_string(),
                    cursor_at_gap_end: forward,
                });
            }
        }
        self.phantom_deadline = Some(Instant::now() + DELETE_REFLOW_DELAY);
    }

    pub(super) fn clear_phantom_gap(&mut self) {
        self.phantom_gap = None;
        self.phantom_deadline = None;
    }
}
