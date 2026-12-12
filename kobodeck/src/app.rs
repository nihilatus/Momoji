use crate::bluetooth::{BluetoothService, BtCommand, BtEvent};
use crate::config::AppConfig;
use crate::fbink::FbInk;
use crate::hardware::{DeviceState, KoboHardware};
use crate::ime::{
    HardwareKeyStroke, ImeKeyOutcome, ImePhase, JapaneseImeController, KeyCode, WritingDirection,
};
use crate::render::{native_touch_to_logical, plan_dirty_rects, GrayCanvas, SwashFontEngine};
use crate::ui::{
    bt_badge_rect, hit_test_overlay_menu, menu_trigger_rect, render_overlay_menu,
    render_sleep_screen_native, render_writer_screen, CandidateBarLayout, CandidateTapAction,
    MenuTab, MenuTouchAction, OverlayMenuState, WriterRenderModel, WriterViewport,
    STATUS_BAR_HEIGHT,
};
use crate::writer::{
    move_cursor_horizontal, move_cursor_vertical_rl, DraftRepository, PhantomDeletionGap,
    WriterDocumentBuffer,
};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const AUTOSAVE_INTERVAL: Duration = Duration::from_secs(30);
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
    last_candidate_bar: Option<CandidateBarLayout>,
    phantom_gap: Option<PhantomDeletionGap>,
    phantom_deadline: Option<Instant>,
    status_notice: Option<(String, Instant)>,
    last_autosave_at: Instant,
    logical_canvas: GrayCanvas,
    prev_native_gray: Vec<u8>,
    curr_native_gray: Vec<u8>,
    native_w: usize,
    native_h: usize,
    has_drawn_once: bool,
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

    pub fn handle_key_stroke(&mut self, stroke: HardwareKeyStroke) -> RefreshMode {
        // 1. Global Ctrl shortcuts & Alt+Arrow paragraph moves
        if stroke.ctrl && !stroke.alt {
            let is_idle = self.ime.phase() == ImePhase::Idle;
            match stroke.key {
                KeyCode::R => {
                    self.clear_phantom_gap();
                    return RefreshMode::ForceFull;
                }
                KeyCode::O => {
                    self.clear_phantom_gap();
                    self.config.orientation = self.config.orientation.next();
                    self.save_config();
                    self.set_notice(format!("画面の向き: {}", self.config.orientation.jp_label()));
                    return RefreshMode::ForceFull;
                }
                KeyCode::L => {
                    self.clear_phantom_gap();
                    self.config.direction = match self.config.direction {
                        WritingDirection::VerticalRl => WritingDirection::Horizontal,
                        WritingDirection::Horizontal => WritingDirection::VerticalRl,
                    };
                    self.save_config();
                    return RefreshMode::ForceFull;
                }
                KeyCode::S => {
                    self.clear_phantom_gap();
                    self.flush_and_save_draft(true);
                    return RefreshMode::QualityGc16;
                }
                KeyCode::N => {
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
                    return RefreshMode::ForceFull;
                }
                KeyCode::D => {
                    self.config.draft_focus_mode = !self.config.draft_focus_mode;
                    self.save_config();
                    self.set_notice(if self.config.draft_focus_mode {
                        "集中打稿モード ON"
                    } else {
                        "通常編集モード"
                    });
                    return RefreshMode::QualityGc16;
                }
                KeyCode::A if is_idle && !self.config.draft_focus_mode => {
                    if self.doc_buffer.select_all() {
                        return RefreshMode::QualityGc16;
                    }
                    return RefreshMode::None;
                }
                KeyCode::C if is_idle && !self.config.draft_focus_mode => {
                    if let Some(res) = self.doc_buffer.copy_selection_or_paragraph() {
                        self.clipboard = res.text;
                        self.set_notice(if res.is_whole_paragraph {
                            "段落をコピーしました"
                        } else {
                            "コピーしました"
                        });
                        return RefreshMode::QualityGc16;
                    }
                    return RefreshMode::None;
                }
                KeyCode::X if is_idle && !self.config.draft_focus_mode => {
                    self.clear_phantom_gap();
                    if let Some(res) = self.doc_buffer.cut_selection_or_paragraph() {
                        self.clipboard = res.text;
                        self.doc_dirty = true;
                        self.set_notice(if res.is_whole_paragraph {
                            "段落を切り取りました"
                        } else {
                            "切り取りました"
                        });
                        return RefreshMode::QualityGc16;
                    }
                    return RefreshMode::None;
                }
                KeyCode::V if is_idle && !self.config.draft_focus_mode => {
                    self.clear_phantom_gap();
                    if !self.clipboard.is_empty() {
                        let text = self.clipboard.clone();
                        self.doc_buffer.insert(&text);
                        self.doc_dirty = true;
                        self.viewport.reset_to_cursor();
                        return RefreshMode::QualityGc16;
                    }
                    return RefreshMode::None;
                }
                KeyCode::Z if is_idle && !self.config.draft_focus_mode => {
                    self.clear_phantom_gap();
                    let ok = if stroke.shift {
                        self.doc_buffer.redo()
                    } else {
                        self.doc_buffer.undo()
                    };
                    if ok {
                        self.doc_dirty = true;
                        self.viewport.reset_to_cursor();
                        return RefreshMode::QualityGc16;
                    }
                    return RefreshMode::None;
                }
                KeyCode::Y if is_idle && !self.config.draft_focus_mode => {
                    self.clear_phantom_gap();
                    if self.doc_buffer.redo() {
                        self.doc_dirty = true;
                        self.viewport.reset_to_cursor();
                        return RefreshMode::QualityGc16;
                    }
                    return RefreshMode::None;
                }
                _ => {}
            }
        }

        // Alt + Arrow paragraph move
        if stroke.alt
            && !stroke.ctrl
            && self.ime.phase() == ImePhase::Idle
            && !self.config.draft_focus_mode
        {
            let dir = match self.config.direction {
                WritingDirection::Horizontal => match stroke.key {
                    KeyCode::Up => -1,
                    KeyCode::Down => 1,
                    _ => 0,
                },
                WritingDirection::VerticalRl => match stroke.key {
                    KeyCode::Right | KeyCode::Up => -1,
                    KeyCode::Left | KeyCode::Down => 1,
                    _ => 0,
                },
            };
            if dir != 0 {
                self.clear_phantom_gap();
                if self.doc_buffer.move_selected_paragraphs(dir) {
                    self.doc_dirty = true;
                    self.viewport.reset_to_cursor();
                    return RefreshMode::QualityGc16;
                }
                return RefreshMode::None;
            }
        }

        // Close overlay menu when typing starts
        let was_menu_open = self.menu_open;
        if was_menu_open {
            if stroke.key == KeyCode::Escape {
                self.menu_open = false;
                self.exit_confirm_armed = false;
                return RefreshMode::ForceFull;
            }
            self.menu_open = false;
            self.exit_confirm_armed = false;
        }

        // 2. Route through Japanese IME
        let was_idle_with_sel = self.ime.phase() == ImePhase::Idle && self.doc_buffer.has_selection();
        let was_converting = matches!(self.ime.phase(), ImePhase::InlineConvert | ImePhase::CandidateBar);
        let prev_jp_mode = self.ime.japanese_mode;
        let preceding = self.doc_buffer.preceding_context(4);
        let vis_range = self
            .last_candidate_bar
            .as_ref()
            .map(|b| b.visible_range.clone());

        let outcome = self.ime.handle_key(stroke, self.config.direction, &preceding, vis_range);
        if self.ime.japanese_mode != prev_jp_mode {
            self.config.japanese_mode = self.ime.japanese_mode;
            self.save_config();
        }

        match outcome {
            ImeKeyOutcome::Consumed {
                commit_text,
                delete_before_chars,
            } => {
                self.clear_phantom_gap();
                if !commit_text.is_empty() || delete_before_chars > 0 {
                    self.doc_buffer
                        .apply_ime_commit(&commit_text, delete_before_chars);
                    self.doc_dirty = true;
                    self.viewport.reset_to_cursor();
                } else if was_idle_with_sel && self.ime.phase() != ImePhase::Idle {
                    self.doc_buffer.delete_selection();
                    self.doc_dirty = true;
                    self.viewport.reset_to_cursor();
                } else {
                    self.viewport.reset_to_cursor();
                }
                if was_menu_open {
                    RefreshMode::ForceFull
                } else if (was_idle_with_sel && !self.doc_buffer.has_selection())
                    || (was_converting && !commit_text.is_empty())
                {
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::QualityGc16
                }
            }
            ImeKeyOutcome::NotHandled => self.handle_direct_edit(stroke, was_menu_open),
        }
    }

    fn handle_direct_edit(&mut self, stroke: HardwareKeyStroke, was_menu_open: bool) -> RefreshMode {
        if self.config.draft_focus_mode
            && matches!(
                stroke.key,
                KeyCode::Up
                    | KeyCode::Down
                    | KeyCode::Left
                    | KeyCode::Right
                    | KeyCode::Home
                    | KeyCode::End
                    | KeyCode::ForwardDelete
            )
        {
            return if was_menu_open {
                RefreshMode::ForceFull
            } else {
                RefreshMode::None
            };
        }

        let had_sel = self.doc_buffer.has_selection();
        match stroke.key {
            KeyCode::Escape => {
                if self.doc_buffer.clear_selection() {
                    return if was_menu_open {
                        RefreshMode::ForceFull
                    } else {
                        RefreshMode::QualityGc16
                    };
                }
                RefreshMode::None
            }
            KeyCode::Backspace => {
                let prev_cursor = self.doc_buffer.cursor();
                let prev_text = if !had_sel && prev_cursor > 0 {
                    Some(self.doc_buffer.text().to_string())
                } else {
                    None
                };
                if self.doc_buffer.backspace() {
                    self.doc_dirty = true;
                    self.viewport.reset_to_cursor();
                    if let Some(old_text) = prev_text {
                        let new_cursor = self.doc_buffer.cursor();
                        if new_cursor < self.doc_buffer.text().len() && new_cursor < prev_cursor {
                            let deleted = &old_text[new_cursor..prev_cursor];
                            self.record_phantom_delete(new_cursor, deleted, false);
                        } else {
                            self.clear_phantom_gap();
                        }
                    } else {
                        self.clear_phantom_gap();
                    }
                    return if was_menu_open {
                        RefreshMode::ForceFull
                    } else {
                        RefreshMode::QualityGc16
                    };
                }
                RefreshMode::None
            }
            KeyCode::ForwardDelete => {
                let prev_cursor = self.doc_buffer.cursor();
                let prev_text = if !had_sel && prev_cursor < self.doc_buffer.text().len() {
                    Some(self.doc_buffer.text().to_string())
                } else {
                    None
                };
                if self.doc_buffer.delete_forward() {
                    self.doc_dirty = true;
                    self.viewport.reset_to_cursor();
                    if let Some(old_text) = prev_text {
                        let del_len = old_text.len() - self.doc_buffer.text().len();
                        if prev_cursor < self.doc_buffer.text().len() && del_len > 0 {
                            let deleted = &old_text[prev_cursor..prev_cursor + del_len];
                            self.record_phantom_delete(prev_cursor, deleted, true);
                        } else {
                            self.clear_phantom_gap();
                        }
                    } else {
                        self.clear_phantom_gap();
                    }
                    return if was_menu_open {
                        RefreshMode::ForceFull
                    } else {
                        RefreshMode::QualityGc16
                    };
                }
                RefreshMode::None
            }
            KeyCode::Tab => {
                self.clear_phantom_gap();
                self.doc_buffer.insert("\u{3000}");
                self.doc_dirty = true;
                self.viewport.reset_to_cursor();
                RefreshMode::QualityGc16
            }
            KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right => {
                self.clear_phantom_gap();
                let moved = if stroke.ctrl {
                    match stroke.key {
                        KeyCode::Left | KeyCode::Up => self.doc_buffer.move_word_left(stroke.shift),
                        _ => self.doc_buffer.move_word_right(stroke.shift),
                    }
                } else {
                    let target = match self.config.direction {
                        WritingDirection::VerticalRl => move_cursor_vertical_rl(
                            self.doc_buffer.text(),
                            self.doc_buffer.cursor(),
                            self.viewport.last_rows_per_col,
                            stroke.key,
                        ),
                        WritingDirection::Horizontal => {
                            let fam = self.config.font_family;
                            let sz = self.config.font_size_px as f32;
                            let wt = self.config.font_weight;
                            let fonts = &mut self.fonts;
                            move_cursor_horizontal(
                                self.doc_buffer.text(),
                                self.doc_buffer.cursor(),
                                self.viewport.last_horizontal_max_width,
                                sz,
                                stroke.key,
                                |cl| fonts.measure_text(cl, fam, sz, wt),
                            )
                        }
                    };
                    self.doc_buffer.move_cursor(target, stroke.shift)
                };
                if moved {
                    self.viewport.reset_to_cursor();
                    if stroke.shift || had_sel {
                        RefreshMode::QualityGc16
                    } else {
                        RefreshMode::FastDu
                    }
                } else {
                    RefreshMode::None
                }
            }
            KeyCode::Home => {
                self.clear_phantom_gap();
                if self.doc_buffer.move_line_start(stroke.shift) {
                    self.viewport.reset_to_cursor();
                    if stroke.shift || had_sel {
                        RefreshMode::QualityGc16
                    } else {
                        RefreshMode::FastDu
                    }
                } else {
                    RefreshMode::None
                }
            }
            KeyCode::End => {
                self.clear_phantom_gap();
                if self.doc_buffer.move_line_end(stroke.shift) {
                    self.viewport.reset_to_cursor();
                    if stroke.shift || had_sel {
                        RefreshMode::QualityGc16
                    } else {
                        RefreshMode::FastDu
                    }
                } else {
                    RefreshMode::None
                }
            }
            KeyCode::PageUp => {
                if self.viewport.page_prev() {
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
            KeyCode::PageDown => {
                if self.viewport.page_next() {
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
            _ => RefreshMode::None,
        }
    }

    fn record_phantom_delete(&mut self, anchor_byte: usize, deleted: &str, forward: bool) {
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

    fn clear_phantom_gap(&mut self) {
        self.phantom_gap = None;
        self.phantom_deadline = None;
    }

    pub fn handle_touch_tap(
        &mut self,
        nx: u16,
        ny: u16,
        hw: &mut KoboHardware,
    ) -> RefreshMode {
        let (lw, lh) = self.config.orientation.logical_size(self.native_w, self.native_h);
        let (lx, ly) = native_touch_to_logical(
            self.config.orientation,
            self.native_w as u16,
            self.native_h as u16,
            nx,
            ny,
        );

        if self.menu_open {
            let state = self.build_menu_state();
            let action = hit_test_overlay_menu(lw, lh, &state, lx, ly);
            return self.apply_menu_action(action, hw);
        }

        // Bottom-right [ ☰ ] trigger
        if menu_trigger_rect(lw, lh).contains(lx, ly) {
            self.menu_open = true;
            self.exit_confirm_armed = false;
            self.bt.send(BtCommand::Refresh);
            return RefreshMode::QualityGc16;
        }

        // Candidate bar tap when active
        if let Some(ref bar) = self.last_candidate_bar.clone() {
            if let Some(tap) = bar.hit_test(lx, ly) {
                match tap {
                    CandidateTapAction::PickCandidate(idx) => {
                        if let Some(committed) = self.ime.pick_candidate_by_index(idx) {
                            if !committed.is_empty() {
                                self.doc_buffer.insert(&committed);
                                self.doc_dirty = true;
                            }
                            self.viewport.reset_to_cursor();
                            return RefreshMode::QualityGc16;
                        }
                    }
                    CandidateTapAction::FocusCandidate(idx) => {
                        if self.ime.focus_candidate_by_index(idx) {
                            return RefreshMode::QualityGc16;
                        }
                    }
                }
            }
        } else if bt_badge_rect(lw, lh).contains(lx, ly) {
            // Tapping the KB status badge opens the Bluetooth tab directly
            self.menu_open = true;
            self.active_tab = MenuTab::Bluetooth;
            self.exit_confirm_armed = false;
            self.bt.send(BtCommand::Refresh);
            return RefreshMode::QualityGc16;
        }

        // Body page turning zones (28% / 44% / 28%)
        let body_bottom = lh as f32 - STATUS_BAR_HEIGHT;
        if ly < body_bottom {
            let changed = match self.config.direction {
                WritingDirection::VerticalRl => {
                    let ratio_x = lx / (lw as f32);
                    if ratio_x >= 0.72 {
                        self.viewport.page_prev()
                    } else if ratio_x <= 0.28 {
                        self.viewport.page_next()
                    } else {
                        self.viewport.reset_to_cursor()
                    }
                }
                WritingDirection::Horizontal => {
                    let ratio_y = ly / body_bottom.max(1.0);
                    if ratio_y <= 0.28 {
                        self.viewport.page_prev()
                    } else if ratio_y >= 0.72 {
                        self.viewport.page_next()
                    } else {
                        self.viewport.reset_to_cursor()
                    }
                }
            };
            if changed {
                return RefreshMode::QualityGc16;
            }
        }

        RefreshMode::None
    }

    fn apply_menu_action(&mut self, action: MenuTouchAction, hw: &mut KoboHardware) -> RefreshMode {
        if !matches!(action, MenuTouchAction::ArmExitConfirm | MenuTouchAction::ConfirmExit) {
            self.exit_confirm_armed = false;
        }
        match action {
            MenuTouchAction::None => RefreshMode::None,
            MenuTouchAction::CloseMenu => {
                self.menu_open = false;
                RefreshMode::ForceFull
            }
            MenuTouchAction::SelectTab(tab) => {
                self.active_tab = tab;
                if tab == MenuTab::Bluetooth {
                    self.bt.send(BtCommand::Refresh);
                } else if tab == MenuTab::Draft {
                    self.drafts.refresh_index();
                }
                RefreshMode::QualityGc16
            }
            MenuTouchAction::SetBrightness(pct) => {
                self.config.brightness = Some(pct);
                hw.set_frontlight(Some(pct), None);
                self.device_state = hw.read_state();
                self.save_config();
                RefreshMode::QualityGc16
            }
            MenuTouchAction::SetWarmth(pct) => {
                self.config.warmth = Some(pct);
                hw.set_frontlight(None, Some(pct));
                self.device_state = hw.read_state();
                self.save_config();
                RefreshMode::QualityGc16
            }
            MenuTouchAction::SetDirection(dir) => {
                self.config.direction = dir;
                self.save_config();
                RefreshMode::QualityGc16
            }
            MenuTouchAction::SetOrientation(orient) => {
                self.config.orientation = orient;
                self.save_config();
                RefreshMode::ForceFull
            }
            MenuTouchAction::SetFontSize(sz) => {
                self.config.font_size_px = sz;
                self.save_config();
                RefreshMode::QualityGc16
            }
            MenuTouchAction::SetFontWeight(wt) => {
                self.config.font_weight = wt;
                self.save_config();
                RefreshMode::QualityGc16
            }
            MenuTouchAction::SetFontFamily(fam) => {
                self.config.font_family = fam;
                self.save_config();
                RefreshMode::QualityGc16
            }
            MenuTouchAction::SetJapaneseMode(en) => {
                self.ime.japanese_mode = en;
                self.config.japanese_mode = en;
                self.save_config();
                RefreshMode::QualityGc16
            }
            MenuTouchAction::SetKeyboardLayout(lay) => {
                self.ime.keyboard_layout = lay;
                self.config.keyboard_layout = lay;
                self.save_config();
                RefreshMode::QualityGc16
            }
            MenuTouchAction::SetSpaceWidthMode(m) => {
                self.ime.space_width_mode = m;
                self.config.space_width_mode = m;
                self.save_config();
                RefreshMode::QualityGc16
            }
            MenuTouchAction::SetVerticalArrowMode(m) => {
                self.ime.vertical_arrow_mode = m;
                self.config.vertical_arrow_mode = m;
                self.save_config();
                RefreshMode::QualityGc16
            }
            MenuTouchAction::SetDraftFocusMode(en) => {
                self.config.draft_focus_mode = en;
                self.save_config();
                RefreshMode::QualityGc16
            }
            MenuTouchAction::CreateNewDraft => {
                self.flush_and_save_draft(false);
                let rec = self.drafts.create_new_draft();
                self.current_draft_id = rec.summary.id;
                self.doc_buffer.set_text("", Some(0), true);
                self.doc_dirty = false;
                self.viewport.reset_to_cursor();
                self.menu_open = false;
                self.config.last_draft_id = Some(self.current_draft_id.clone());
                self.save_config();
                self.set_notice(format!("新規原稿: {}", self.current_draft_id));
                RefreshMode::ForceFull
            }
            MenuTouchAction::SaveCurrentDraft => {
                self.flush_and_save_draft(true);
                self.menu_open = false;
                RefreshMode::ForceFull
            }
            MenuTouchAction::ReloadUserDict => {
                let count = self.ime.kkc_engine.user_store.reload_user_dict();
                self.set_notice(format!("ユーザー辞書再読込: {}語", count));
                RefreshMode::QualityGc16
            }
            MenuTouchAction::SelectDraft(id) => {
                if id != self.current_draft_id {
                    self.flush_and_save_draft(false);
                    if let Some(rec) = self.drafts.load_draft(&id) {
                        self.current_draft_id = rec.summary.id;
                        self.doc_buffer.set_text(rec.content, None, true);
                        self.doc_dirty = false;
                        self.viewport.reset_to_cursor();
                        self.config.last_draft_id = Some(self.current_draft_id.clone());
                        self.save_config();
                    }
                }
                self.menu_open = false;
                RefreshMode::ForceFull
            }
            MenuTouchAction::SetDraftPage(p) => {
                self.draft_page = p;
                RefreshMode::QualityGc16
            }
            MenuTouchAction::BtTogglePower(on) => {
                self.bt.send(BtCommand::SetPowered(on));
                RefreshMode::QualityGc16
            }
            MenuTouchAction::BtToggleScan => {
                self.bt_page = 0;
                self.bt.send(BtCommand::ToggleScan);
                RefreshMode::QualityGc16
            }
            MenuTouchAction::BtConnectDevice(mac) => {
                self.bt.send(BtCommand::Connect(mac));
                RefreshMode::QualityGc16
            }
            MenuTouchAction::BtDisconnectDevice(mac) => {
                self.bt.send(BtCommand::Disconnect(mac));
                RefreshMode::QualityGc16
            }
            MenuTouchAction::BtCancelConnect => {
                self.bt.send(BtCommand::CancelOp);
                RefreshMode::QualityGc16
            }
            MenuTouchAction::BtRemoveDevice(mac) => {
                if self
                    .config
                    .bt_last_mac
                    .as_deref()
                    .map(|m| m.eq_ignore_ascii_case(&mac))
                    .unwrap_or(false)
                {
                    self.config.bt_last_mac = None;
                    self.config.bt_last_name = None;
                    self.save_config();
                }
                self.bt.send(BtCommand::Remove(mac));
                RefreshMode::QualityGc16
            }

            MenuTouchAction::BtSetPage(p) => {
                self.bt_page = p;
                RefreshMode::QualityGc16
            }
            MenuTouchAction::FullRefresh => {
                self.menu_open = false;
                RefreshMode::ForceFull
            }
            MenuTouchAction::ArmExitConfirm => {
                self.exit_confirm_armed = true;
                RefreshMode::QualityGc16
            }
            MenuTouchAction::ConfirmExit => {
                self.flush_and_save_draft(false);
                self.exit_requested = true;
                RefreshMode::None
            }
        }
    }

    pub fn tick_timers(&mut self) -> RefreshMode {
        let now = Instant::now();
        let mut refresh = RefreshMode::None;

        // 1. Poll Bluetooth worker events
        let bt_events = self.bt.poll_events();
        for ev in bt_events {
            match ev {
                BtEvent::StatusUpdated(_) => {
                    if self.menu_open && self.active_tab == MenuTab::Bluetooth {
                        refresh = refresh.merge(RefreshMode::QualityGc16);
                    }
                }
                BtEvent::DeviceConnected { mac, name, paired } => {
                    if paired {
                        self.config.bt_last_mac = Some(mac);
                        self.config.bt_last_name = Some(name);
                        self.save_config();
                    } else {
                        eprintln!(
                            "[app] Skipping bt_last_mac persistence for unbonded device {} ({})",
                            name, mac
                        );
                    }
                    refresh = refresh.merge(RefreshMode::QualityGc16);
                }
                BtEvent::BondInvalid { mac, reason } => {
                    eprintln!("[app] Bond invalid for {}: {}", mac, reason);
                    self.set_notice("ペア情報が無効です。解除して再ペアリングしてください");
                    refresh = refresh.merge(RefreshMode::QualityGc16);
                }
                BtEvent::Notice(msg) => {
                    self.set_notice(msg);
                    refresh = refresh.merge(RefreshMode::QualityGc16);
                }
            }
        }

        // 2. Phantom deletion deferred reflow
        if let Some(deadline) = self.phantom_deadline {
            if now >= deadline {
                self.clear_phantom_gap();
                refresh = refresh.merge(RefreshMode::QualityGc16);
            }
        }

        // 3. Expire transient status notice
        if let Some((_, expires)) = &self.status_notice {
            if now >= *expires {
                self.status_notice = None;
                if !self.menu_open {
                    refresh = refresh.merge(RefreshMode::QualityGc16);
                }
            }
        }

        // 4. 30-second silent background autosave (zero screen flash!)
        if self.doc_dirty && self.last_autosave_at.elapsed() >= AUTOSAVE_INTERVAL {
            let text_snapshot = self.doc_buffer.text().to_string();
            self.drafts.save_draft(&self.current_draft_id, &text_snapshot);
            self.doc_dirty = false;
            self.last_autosave_at = Instant::now();
            eprintln!("[autosave] Silently saved {}", self.current_draft_id);
        }

        refresh
    }

    pub fn render_and_flush(&mut self, fb: &FbInk, mode: RefreshMode) {
        if mode == RefreshMode::None {
            return;
        }
        let (lw, lh) = self.config.orientation.logical_size(self.native_w, self.native_h);
        self.logical_canvas.resize_and_clear(lw, lh, 0xFF);

        let ime_state = self.ime.render_state();
        let snap = self.doc_buffer.build_display_snapshot(&ime_state);
        let notice_str = self.status_notice.as_ref().map(|(s, _)| s.as_str());

        let model = WriterRenderModel {
            content: &snap.display_text,
            cursor_byte: snap.display_cursor_byte,
            clause_spans: &snap.clause_spans,
            selection_start_byte: snap.selection_start_byte,
            selection_end_byte: snap.selection_end_byte,
            file_name: &self.current_draft_id,
            doc_dirty: self.doc_dirty,
            committed_char_count: self.doc_buffer.char_count(),
            ime_mode_badge: ime_state.mode_badge(),
            draft_focus_mode: self.config.draft_focus_mode,
            battery_pct: self.device_state.battery_pct,
            is_charging: self.device_state.is_charging,
            bt_keyboard_connected: self.active_keyboard_name.is_some(),
            status_notice: notice_str,
            phantom_gap: self.phantom_gap.as_ref(),
            show_candidate_bar: !self.menu_open && ime_state.show_candidate_bar(),
            candidates: &ime_state.active_candidates,
            selected_candidate_index: ime_state.selected_candidate_index,
        };

        self.last_candidate_bar = render_writer_screen(
            &mut self.logical_canvas,
            &mut self.fonts,
            &mut self.viewport,
            self.config.direction,
            self.config.font_family,
            self.config.font_size_px as f32,
            self.config.font_weight,
            &model,
        );

        if self.menu_open {
            let menu_state = self.build_menu_state();
            render_overlay_menu(&mut self.logical_canvas, &mut self.fonts, &menu_state);
        }

        self.logical_canvas.project_to_native(
            self.config.orientation,
            self.native_w,
            self.native_h,
            &mut self.curr_native_gray,
        );

        let full_screen = !self.has_drawn_once || mode == RefreshMode::ForceFull;
        if full_screen {
            let _ = fb.draw_gray(
                &self.curr_native_gray,
                self.native_w as u16,
                self.native_h as u16,
                0,
                0,
                2,    // WFM_GC16
                true, // flashing full refresh
            );
            self.has_drawn_once = true;
        } else {
            let rects = plan_dirty_rects(
                &self.prev_native_gray,
                &self.curr_native_gray,
                self.native_w,
                self.native_h,
            );
            let wfm_code = match mode {
                RefreshMode::FastDu => 0,
                _ => 2, // non-flashing GC16 for sharp text & menus
            };
            for r in rects {
                let slice = r.extract_pixels(&self.curr_native_gray, self.native_w);
                let _ = fb.draw_gray(&slice, r.w, r.h, r.x, r.y, wfm_code, false);
            }
        }

        self.prev_native_gray.copy_from_slice(&self.curr_native_gray);
    }

    pub fn render_sleep_screen(&mut self) -> Vec<u8> {
        render_sleep_screen_native(
            self.native_w,
            self.native_h,
            self.config.orientation,
            self.config.direction,
            self.config.font_family,
            self.config.font_weight,
            &mut self.fonts,
        )
    }

    fn build_menu_state(&self) -> OverlayMenuState {
        let bt_snap = self.bt.latest();
        OverlayMenuState {
            active_tab: self.active_tab,
            exit_confirm_armed: self.exit_confirm_armed,
            brightness: self.device_state.brightness,
            warmth: self.device_state.warmth,
            has_brightness: self.device_state.has_brightness,
            has_warmth: self.device_state.has_warmth,
            battery_pct: self.device_state.battery_pct,
            is_charging: self.device_state.is_charging,
            direction: self.config.direction,
            orientation: self.config.orientation,
            font_size_px: self.config.font_size_px,
            font_weight: self.config.font_weight,
            font_family: self.config.font_family,
            japanese_mode: self.ime.japanese_mode,
            keyboard_layout: self.ime.keyboard_layout,
            space_width_mode: self.ime.space_width_mode,
            vertical_arrow_mode: self.ime.vertical_arrow_mode,
            draft_focus_mode: self.config.draft_focus_mode,
            drafts: self.drafts.summaries().to_vec(),
            current_draft_id: self.current_draft_id.clone(),
            draft_page: self.draft_page,
            user_dict_word_count: self.ime.kkc_engine.user_store.user_word_count(),
            bt_powered: bt_snap.powered,
            bt_scanning: bt_snap.scanning,
            bt_status_text: bt_snap.status_text.clone(),
            bt_passkey_hint: bt_snap.passkey_hint.clone(),
            bt_connecting_mac: bt_snap.connecting_mac.clone(),
            bt_active_keyboard_name: self.active_keyboard_name.clone(),
            bt_devices: bt_snap.devices.clone(),
            bt_page: self.bt_page,
        }
    }
}
