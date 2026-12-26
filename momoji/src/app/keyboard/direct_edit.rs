//! Direct (non-IME) document edit, navigation, and phantom-deletion gap logic.

use crate::app::keymap::{direct_edit_op_for_stroke, DirectEditOp};
use crate::app::{RefreshMode, WriterApp};
use crate::kernel::{HardwareKeyStroke, KeyCode, WritingDirection};
use crate::writer::{
    project_paragraph_with_mode, CursorMoveDirection, HorizontalCursorMoveArgs, InlineRun,
    PhantomDeletionGap, WriterDocumentBuffer,
};
use std::time::Duration;

const DELETE_REFLOW_DELAY: Duration = Duration::from_millis(400);

fn edit_span_touches_ruby(
    buf: &WriterDocumentBuffer,
    span_start: usize,
    span_end: usize,
    deleted: &str,
) -> bool {
    if deleted.contains(['｜', '《', '》']) {
        return true;
    }
    let (para_start, body_end, _) = buf.paragraph_raw_bounds_at(span_start);
    if span_start >= body_end {
        return false;
    }
    let rel_start = span_start.saturating_sub(para_start);
    let rel_end = span_end.min(body_end).saturating_sub(para_start);
    let body = buf.slice_cow(para_start..body_end);
    let projected = project_paragraph_with_mode(&body, buf.projection_mode());
    if !projected.has_ruby() {
        return false;
    }
    projected.runs().iter().any(|run| match run {
        InlineRun::Ruby { raw_range, .. } => raw_range.start < rel_end && rel_start < raw_range.end,
        InlineRun::Plain { .. } => false,
    })
}

impl WriterApp {
    /// Post-IME fallback: classify the declined stroke and execute it
    /// as a direct edit (draft-focus/read-only guards still apply here,
    /// since the keymap routed this stroke to the IME first).
    pub(super) fn handle_direct_edit(
        &mut self,
        stroke: HardwareKeyStroke,
        was_menu_open: bool,
    ) -> RefreshMode {
        match direct_edit_op_for_stroke(stroke) {
            Some(op) => self.execute_direct_edit(op, stroke, was_menu_open),
            None => RefreshMode::None,
        }
    }

    pub(super) fn execute_direct_edit(
        &mut self,
        op: DirectEditOp,
        stroke: HardwareKeyStroke,
        was_menu_open: bool,
    ) -> RefreshMode {
        if self.config().draft_focus_mode
            && matches!(
                op,
                DirectEditOp::Arrow(_)
                    | DirectEditOp::Home
                    | DirectEditOp::End
                    | DirectEditOp::ForwardDelete
            )
        {
            return if was_menu_open {
                RefreshMode::ForceFull
            } else {
                RefreshMode::None
            };
        }

        let had_sel = self.doc_buffer().has_selection();
        match op {
            DirectEditOp::ClearSelection => {
                if self.doc_buffer_mut().clear_selection() {
                    if was_menu_open {
                        RefreshMode::ForceFull
                    } else {
                        RefreshMode::QualityGc16
                    }
                } else {
                    RefreshMode::None
                }
            }
            DirectEditOp::Backspace => {
                if let Some(mode) = self.reject_if_read_only(was_menu_open) {
                    return mode;
                }
                let prev_cursor = self.doc_buffer().cursor();
                let pending_deleted =
                    if !had_sel && prev_cursor > 0 && prev_cursor < self.doc_buffer().byte_len() {
                        self.doc_buffer().prev_cluster_before(prev_cursor).map(
                            |(expected_cursor, deleted)| {
                                let touches_ruby = edit_span_touches_ruby(
                                    self.doc_buffer(),
                                    expected_cursor,
                                    prev_cursor,
                                    &deleted,
                                );
                                (expected_cursor, deleted, touches_ruby)
                            },
                        )
                    } else {
                        None
                    };
                if self.doc_buffer_mut().backspace() {
                    self.mark_doc_dirty();
                    self.viewport_mut().reset_to_cursor();
                    if let Some((expected_cursor, deleted, touches_ruby)) = pending_deleted {
                        let new_cursor = self.doc_buffer().cursor();
                        if !touches_ruby
                            && new_cursor == expected_cursor
                            && new_cursor < self.doc_buffer().byte_len()
                        {
                            self.record_phantom_delete(new_cursor, &deleted, false);
                        } else {
                            self.clear_phantom_gap();
                        }
                    } else {
                        self.clear_phantom_gap();
                    }
                    if was_menu_open {
                        RefreshMode::ForceFull
                    } else {
                        RefreshMode::QualityGc16
                    }
                } else {
                    RefreshMode::None
                }
            }
            DirectEditOp::ForwardDelete => {
                if let Some(mode) = self.reject_if_read_only(was_menu_open) {
                    return mode;
                }
                let prev_cursor = self.doc_buffer().cursor();
                let old_len = self.doc_buffer().byte_len();
                let pending_deleted = if !had_sel && prev_cursor < old_len {
                    self.doc_buffer()
                        .next_cluster_at(prev_cursor)
                        .filter(|(next, _)| *next < old_len)
                        .map(|(next_end, deleted)| {
                            let touches_ruby = edit_span_touches_ruby(
                                self.doc_buffer(),
                                prev_cursor,
                                next_end,
                                &deleted,
                            );
                            (next_end, deleted, touches_ruby)
                        })
                } else {
                    None
                };
                if self.doc_buffer_mut().delete_forward() {
                    self.mark_doc_dirty();
                    self.viewport_mut().reset_to_cursor();
                    if let Some((_next_end, deleted, touches_ruby)) = pending_deleted {
                        let del_len = old_len.saturating_sub(self.doc_buffer().byte_len());
                        if !touches_ruby
                            && self.doc_buffer().cursor() == prev_cursor
                            && prev_cursor < self.doc_buffer().byte_len()
                            && del_len == deleted.len()
                        {
                            self.record_phantom_delete(prev_cursor, &deleted, true);
                        } else {
                            self.clear_phantom_gap();
                        }
                    } else {
                        self.clear_phantom_gap();
                    }
                    if was_menu_open {
                        RefreshMode::ForceFull
                    } else {
                        RefreshMode::QualityGc16
                    }
                } else {
                    RefreshMode::None
                }
            }
            DirectEditOp::InsertTab => {
                if let Some(mode) = self.reject_if_read_only(was_menu_open) {
                    return mode;
                }
                self.clear_phantom_gap();
                self.doc_buffer_mut().insert("\u{3000}");
                self.mark_doc_dirty();
                self.viewport_mut().reset_to_cursor();
                RefreshMode::QualityGc16
            }
            DirectEditOp::Arrow(arrow_key) => {
                self.clear_phantom_gap();
                let moved = if stroke.ctrl {
                    match arrow_key {
                        KeyCode::Left | KeyCode::Up => {
                            self.doc_buffer_mut().move_word_left(stroke.shift)
                        }
                        _ => self.doc_buffer_mut().move_word_right(stroke.shift),
                    }
                } else {
                    let typography = self.writer_typography();
                    let cursor_dir = match arrow_key {
                        KeyCode::Up => CursorMoveDirection::Up,
                        KeyCode::Down => CursorMoveDirection::Down,
                        KeyCode::Left => CursorMoveDirection::Left,
                        _ => CursorMoveDirection::Right,
                    };
                    let target = {
                        let (pane, doc) = self.workspace.active_pane_and_doc_mut();
                        match typography.direction {
                            WritingDirection::VerticalRl => {
                                pane.layout_cache.move_cursor_vertical_rl(
                                    &doc.buffer,
                                    pane.viewport.last_rows_per_col,
                                    typography.ruby_scale_permille,
                                    cursor_dir,
                                )
                            }
                            WritingDirection::Horizontal => {
                                pane.layout_cache.move_cursor_horizontal(
                                    &doc.buffer,
                                    HorizontalCursorMoveArgs {
                                        max_width: pane.viewport.last_horizontal_max_width,
                                        font_family: typography.family,
                                        font_size_px: typography.font_size_px,
                                        font_weight: typography.weight_level,
                                        ruby_scale_permille: typography.ruby_scale_permille,
                                        dir: cursor_dir,
                                    },
                                    &mut self.fonts,
                                )
                            }
                        }
                    };
                    self.doc_buffer_mut().move_cursor(target, stroke.shift)
                };
                if moved {
                    self.viewport_mut().reset_to_cursor();
                    if stroke.shift || had_sel {
                        RefreshMode::QualityGc16
                    } else {
                        RefreshMode::FastDu
                    }
                } else {
                    RefreshMode::None
                }
            }
            DirectEditOp::Home => {
                self.clear_phantom_gap();
                if self.doc_buffer_mut().move_line_start(stroke.shift) {
                    self.viewport_mut().reset_to_cursor();
                    if stroke.shift || had_sel {
                        RefreshMode::QualityGc16
                    } else {
                        RefreshMode::FastDu
                    }
                } else {
                    RefreshMode::None
                }
            }
            DirectEditOp::End => {
                self.clear_phantom_gap();
                if self.doc_buffer_mut().move_line_end(stroke.shift) {
                    self.viewport_mut().reset_to_cursor();
                    if stroke.shift || had_sel {
                        RefreshMode::QualityGc16
                    } else {
                        RefreshMode::FastDu
                    }
                } else {
                    RefreshMode::None
                }
            }
            DirectEditOp::PageUp => {
                if self.viewport_mut().page_prev() {
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
            DirectEditOp::PageDown => {
                if self.viewport_mut().page_next() {
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                }
            }
        }
    }

    pub(in crate::app) fn record_phantom_delete(
        &mut self,
        anchor_byte: usize,
        deleted: &str,
        forward: bool,
    ) {
        if deleted.contains(['\n', '｜', '《', '》']) {
            self.clear_phantom_gap();
            return;
        }
        let pane = self.active_pane_mut();
        match pane.phantom_gap.as_mut() {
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
                pane.phantom_gap = Some(PhantomDeletionGap {
                    anchor_byte,
                    hidden_text: deleted.to_string(),
                    cursor_at_gap_end: forward,
                });
            }
        }
        let deadline = self.now() + DELETE_REFLOW_DELAY;
        self.active_pane_mut().phantom_deadline = Some(deadline);
    }

    pub(in crate::app) fn clear_phantom_gap(&mut self) {
        self.active_pane_mut().clear_phantom();
    }
}
