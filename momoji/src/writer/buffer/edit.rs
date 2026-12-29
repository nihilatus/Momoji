use super::history::{EditPayload, EditRecord};
use super::{BufferEdit, ClipboardOpResult, DocumentEditKind, WriterDocumentBuffer};
use crate::writer::inline_text::{
    classify_cluster, plan_replacement, project_paragraph_with_mode, sanitize_clipboard_slice,
    unwrap_left_boundary, unwrap_right_boundary, InlineProjectionMode, PlannedParagraphEdit,
    WordCharClass,
};
use crate::writer::paragraph_tree::ParagraphTree;

impl WriterDocumentBuffer {
    /// Sets cursor and selection anchor together, snapping both to editable
    /// cluster boundaries. Used to restore a pane's independent cursor when
    /// two panes share one document buffer. An anchor equal to the cursor
    /// is normalized away, matching `move_cursor` semantics.
    pub fn set_cursor_and_selection(&mut self, cursor: usize, anchor: Option<usize>) {
        let snapped_cursor = self.snap_to_editable_position_at(cursor.min(self.byte_len()));
        let snapped_anchor = anchor
            .map(|a| self.snap_to_editable_position_at(a.min(self.byte_len())))
            .filter(|&a| a != snapped_cursor);
        self.cursor = snapped_cursor;
        self.selection_anchor = snapped_anchor;
    }

    pub fn clear_selection(&mut self) -> bool {
        if self.selection_anchor.is_none() {
            return false;
        }
        self.selection_anchor = None;
        true
    }

    pub fn select_all(&mut self) -> bool {
        let len = self.byte_len();
        if len == 0 {
            return false;
        }
        if self.selection_anchor == Some(0) && self.cursor == len {
            return false;
        }
        self.selection_anchor = Some(0);
        self.cursor = len;
        true
    }

    pub fn set_text(
        &mut self,
        new_text: impl Into<String>,
        new_cursor: Option<usize>,
        clear_history: bool,
    ) {
        self.pending_swaps.clear();
        let new_text = new_text.into();
        if clear_history {
            self.tree = ParagraphTree::from_str(&new_text);
            let target_cursor = new_cursor.unwrap_or_else(|| self.byte_len());
            self.cursor = self.snap_to_editable_position_at(target_cursor);
            self.selection_anchor = None;
            self.undo_stack.clear();
            self.redo_stack.clear();
            self.undo_bytes = 0;
            self.doc_generation += 1;
            self.edit_version = 0;
            self.recent_edits.clear();
            self.content_state_id = self.alloc_state_id();
            self.coalesce_barrier_state = Some(self.content_state_id);
            return;
        }
        let end = self.byte_len();
        self.replace_range(
            0,
            end,
            &new_text,
            new_cursor,
            None,
            DocumentEditKind::Atomic,
        );
    }

    pub fn replace_range(
        &mut self,
        start: usize,
        end: usize,
        replacement: &str,
        new_cursor: Option<usize>,
        new_sel_anchor: Option<usize>,
        kind: DocumentEditKind,
    ) -> bool {
        let len = self.byte_len();
        let safe_start = self.snap_to_cluster_boundary_at(start.min(len));
        let safe_end = self.snap_to_cluster_boundary_at(end.min(len).max(safe_start));
        let removed = self.slice_cow(safe_start..safe_end).into_owned();
        if removed == replacement {
            return false;
        }

        let before_cursor = self.cursor;
        let before_sel_anchor = self.selection_anchor;
        let before_state_id = self.content_state_id;
        let after_state_id = self.alloc_state_id();

        self.tree
            .replace_byte_range(safe_start, safe_end, replacement);
        self.record_text_edit(BufferEdit {
            start_byte: safe_start,
            old_end_byte: safe_end,
            new_end_byte: safe_start + replacement.len(),
        });

        let after_cursor = self.snap_to_editable_position_at(
            new_cursor
                .unwrap_or(safe_start + replacement.len())
                .min(self.byte_len()),
        );
        let after_sel_anchor = new_sel_anchor.map(|a| self.snap_to_editable_position_at(a));

        self.cursor = after_cursor;
        self.selection_anchor = after_sel_anchor;
        self.content_state_id = after_state_id;
        let rec = EditRecord {
            payload: EditPayload::Replace {
                start: safe_start,
                removed_text: removed,
                inserted_text: replacement.to_string(),
            },
            before_cursor,
            before_sel_anchor,
            after_cursor,
            after_sel_anchor,
            kind,
            before_state_id,
            after_state_id,
        };
        self.push_undo(rec);
        self.redo_stack.clear();
        true
    }

    fn plan_doc_replacement(
        &self,
        start: usize,
        end: usize,
        replacement: &str,
    ) -> PlannedParagraphEdit {
        let len = self.byte_len();
        let s = start.min(len);
        let e = end.min(len).max(s);
        if self.projection_mode == InlineProjectionMode::Plain {
            return PlannedParagraphEdit {
                raw_span: s..e,
                replacement: replacement.to_string(),
                post_cursor: s + replacement.len(),
            };
        }
        let (sp_start, sp_body_end, _) = self.paragraph_raw_bounds_at(s);
        let (ep_start, ep_body_end, _) = self.paragraph_raw_bounds_at(e);
        if sp_start == ep_start && e <= sp_body_end {
            let body = self.slice_cow(sp_start..sp_body_end);
            let projected = project_paragraph_with_mode(&body, self.projection_mode);
            let mut plan =
                plan_replacement(&projected, (s - sp_start)..(e - sp_start), replacement);
            plan.raw_span.start += sp_start;
            plan.raw_span.end += sp_start;
            plan.post_cursor += sp_start;
            return plan;
        }

        // Cross-paragraph (or includes line ending): unwrap any Ruby touched
        // by either end in one atomic edit so unselected base characters on
        // both ends are never silently destroyed.
        let mut span_start = s;
        let mut left_prefix = String::new();
        if s < sp_body_end {
            let body = self.slice_cow(sp_start..sp_body_end);
            let projected = project_paragraph_with_mode(&body, self.projection_mode);
            let (local_s, prefix) = unwrap_left_boundary(&projected, s - sp_start);
            span_start = sp_start + local_s;
            if !prefix.is_empty() {
                left_prefix.push_str(prefix);
            }
        }
        let mut span_end = e;
        let mut right_suffix = String::new();
        if ep_start != sp_start && e > ep_start && e <= ep_body_end {
            let body = self.slice_cow(ep_start..ep_body_end);
            let projected = project_paragraph_with_mode(&body, self.projection_mode);
            let (local_e, suffix) = unwrap_right_boundary(&projected, e - ep_start);
            span_end = ep_start + local_e;
            if !suffix.is_empty() {
                right_suffix.push_str(suffix);
            }
        }
        let mut out =
            String::with_capacity(left_prefix.len() + replacement.len() + right_suffix.len());
        out.push_str(&left_prefix);
        out.push_str(replacement);
        out.push_str(&right_suffix);
        PlannedParagraphEdit {
            raw_span: span_start..span_end,
            replacement: out,
            post_cursor: span_start + left_prefix.len() + replacement.len(),
        }
    }

    pub fn insert(&mut self, s: &str) -> bool {
        let inserted = crate::writer::drafts::normalize_line_endings(s);
        let had_sel = self.has_selection();
        if inserted.is_empty() && !had_sel {
            return false;
        }
        let (start, end) = self.selection_range().unwrap_or((self.cursor, self.cursor));
        let plan = self.plan_doc_replacement(start, end, &inserted);
        if plan.raw_span.is_empty() && plan.replacement.is_empty() {
            return had_sel && self.clear_selection();
        }
        let kind = if start != end {
            DocumentEditKind::Replace
        } else {
            DocumentEditKind::Insert
        };
        self.replace_range(
            plan.raw_span.start,
            plan.raw_span.end,
            &plan.replacement,
            Some(plan.post_cursor),
            None,
            kind,
        )
    }

    pub fn delete_selection(&mut self) -> bool {
        let Some((raw_s, raw_e)) = self.selection_range() else {
            return false;
        };
        let plan = self.plan_doc_replacement(raw_s, raw_e, "");
        if plan.raw_span.is_empty() && plan.replacement.is_empty() {
            return self.clear_selection();
        }
        self.replace_range(
            plan.raw_span.start,
            plan.raw_span.end,
            &plan.replacement,
            Some(plan.post_cursor),
            None,
            DocumentEditKind::Replace,
        )
    }

    pub fn apply_ime_commit(&mut self, commit_text: &str, delete_before_chars: usize) -> bool {
        let (base_start, base_end) = self.selection_range().unwrap_or((self.cursor, self.cursor));
        let mut start = base_start;
        if base_start == base_end && delete_before_chars > 0 {
            for _ in 0..delete_before_chars {
                start = self.step_editable_position_backward(start);
            }
        }
        if start == base_end && commit_text.is_empty() {
            return false;
        }
        let plan = self.plan_doc_replacement(start, base_end, commit_text);
        if plan.raw_span.is_empty() && plan.replacement.is_empty() {
            return self.has_selection() && self.clear_selection();
        }
        let kind = if start == base_end {
            DocumentEditKind::Insert
        } else {
            DocumentEditKind::Replace
        };
        self.replace_range(
            plan.raw_span.start,
            plan.raw_span.end,
            &plan.replacement,
            Some(plan.post_cursor),
            None,
            kind,
        )
    }

    pub fn backspace(&mut self) -> bool {
        if self.has_selection() {
            return self.delete_selection();
        }
        let Some(plan) = self.backspace_plan_at(self.cursor) else {
            return false;
        };
        self.replace_range(
            plan.raw_span.start,
            plan.raw_span.end,
            &plan.replacement,
            Some(plan.post_cursor),
            None,
            DocumentEditKind::Backspace,
        )
    }

    pub fn delete_forward(&mut self) -> bool {
        if self.has_selection() {
            return self.delete_selection();
        }
        let Some(plan) = self.forward_delete_plan_at(self.cursor) else {
            return false;
        };
        self.replace_range(
            plan.raw_span.start,
            plan.raw_span.end,
            &plan.replacement,
            Some(plan.post_cursor),
            None,
            DocumentEditKind::DeleteForward,
        )
    }

    pub fn move_cursor(&mut self, target_byte: usize, extend_selection: bool) -> bool {
        let snapped = self.snap_to_editable_position_at(target_byte.min(self.byte_len()));
        if extend_selection {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(self.cursor);
            }
            if snapped == self.cursor {
                return false;
            }
            self.cursor = snapped;
            if self.selection_anchor == Some(self.cursor) {
                self.selection_anchor = None;
            }
            return true;
        }
        let had_sel = self.selection_anchor.is_some();
        self.selection_anchor = None;
        if snapped == self.cursor && !had_sel {
            return false;
        }
        self.cursor = snapped;
        true
    }

    #[cfg(test)]
    pub fn move_left(&mut self, extend_selection: bool) -> bool {
        if !extend_selection {
            if let Some((s, _)) = self.selection_range() {
                self.selection_anchor = None;
                self.cursor = self.snap_to_editable_position_at(s);
                return true;
            }
        }
        let prev = self.step_editable_position_backward(self.cursor);
        self.move_cursor(prev, extend_selection)
    }

    fn paragraph_visible_word_steps(
        &self,
        para_idx: crate::writer::paragraph_tree::TreeParaIdx,
    ) -> (Vec<WordCharClass>, Vec<usize>) {
        let (p_start, meta) = self.tree.paragraph_meta(para_idx);
        let body_len = meta.byte_len as usize - meta.nl_len as usize;
        let body = self.slice_cow(p_start..p_start + body_len);
        let projected = project_paragraph_with_mode(&body, self.projection_mode);
        let classes = projected
            .iter_visible_clusters()
            .map(|c| classify_cluster(c.text))
            .collect();
        let stops = projected
            .editable_caret_stops()
            .into_iter()
            .map(|rel| p_start + rel)
            .collect();
        (classes, stops)
    }

    pub fn move_word_left(&mut self, extend_selection: bool) -> bool {
        let pos = self.snap_to_editable_position_at(self.cursor);
        if pos == 0 {
            return self.move_cursor(0, extend_selection);
        }
        let para_idx = self.tree.para_idx_at_byte(pos);
        let (para_start, body_end, _para_end) = self.paragraph_raw_bounds_at(pos);
        if pos > body_end {
            return self.move_cursor(body_end, extend_selection);
        }
        if pos == para_start {
            let prev_para = self.tree.para_idx_at_byte(para_start - 1);
            let (prev_start, prev_meta) = self.tree.paragraph_meta(prev_para);
            let prev_body_end =
                prev_start + prev_meta.byte_len as usize - prev_meta.nl_len as usize;
            return self.move_cursor(prev_body_end, extend_selection);
        }
        let (classes, stops) = self.paragraph_visible_word_steps(para_idx);
        if classes.is_empty() {
            return self.move_cursor(para_start, extend_selection);
        }
        let idx = stops
            .binary_search(&pos)
            .unwrap_or_else(|i| i.min(classes.len()));
        if idx == 0 {
            return self.move_cursor(para_start, extend_selection);
        }
        let mut i = idx - 1;
        let target_class = classes[i];
        while i > 0 && classes[i - 1] == target_class {
            i -= 1;
        }
        self.move_cursor(stops[i], extend_selection)
    }

    pub fn move_word_right(&mut self, extend_selection: bool) -> bool {
        let len = self.byte_len();
        let pos = self.snap_to_editable_position_at(self.cursor);
        if pos >= len {
            return self.move_cursor(len, extend_selection);
        }
        let para_idx = self.tree.para_idx_at_byte(pos);
        let (_para_start, body_end, para_end) = self.paragraph_raw_bounds_at(pos);
        if pos >= body_end {
            return self.move_cursor(para_end, extend_selection);
        }
        let (classes, stops) = self.paragraph_visible_word_steps(para_idx);
        let idx = stops
            .binary_search(&pos)
            .unwrap_or_else(|i| i.min(classes.len()));
        if idx >= classes.len() {
            return self.move_cursor(para_end, extend_selection);
        }
        let target_class = classes[idx];
        let mut i = idx + 1;
        while i < classes.len() && classes[i] == target_class {
            i += 1;
        }
        self.move_cursor(stops[i], extend_selection)
    }

    pub fn move_line_start(&mut self, extend_selection: bool) -> bool {
        let start = self.paragraph_bounds_at(self.cursor).0;
        self.move_cursor(start, extend_selection)
    }

    pub fn move_line_end(&mut self, extend_selection: bool) -> bool {
        let end = self.paragraph_bounds_at(self.cursor).1;
        self.move_cursor(end, extend_selection)
    }

    fn extract_sanitized_clipboard_range(&self, start: usize, end: usize) -> String {
        let len = self.byte_len();
        let s = start.min(len);
        let e = end.min(len).max(s);
        if s == e {
            return String::new();
        }
        if self.projection_mode == InlineProjectionMode::Plain {
            return self.slice_cow(s..e).into_owned();
        }
        let start_para = self.tree.para_idx_at_byte(s);
        let end_para = self.tree.para_idx_at_byte(e.saturating_sub(1));
        let mut out = String::with_capacity(e - s);
        for para_idx in start_para.get()..=end_para.get() {
            let (p_start, meta) = self
                .tree
                .paragraph_meta(crate::writer::paragraph_tree::TreeParaIdx(para_idx));
            let p_end = p_start + meta.byte_len as usize;
            let body_end = p_end - meta.nl_len as usize;
            let seg_s = s.max(p_start);
            let seg_e = e.min(p_end);
            if seg_s < body_end {
                let body_e = seg_e.min(body_end);
                let body = self.slice_cow(p_start..body_end);
                out.push_str(&sanitize_clipboard_slice(
                    &body,
                    (seg_s - p_start)..(body_e - p_start),
                    self.projection_mode,
                ));
            }
            if seg_e > body_end {
                let nl_s = seg_s.max(body_end);
                out.push_str(&self.slice_cow(nl_s..seg_e));
            }
        }
        out
    }

    pub fn copy_selection_or_paragraph(&self) -> Option<ClipboardOpResult> {
        if let Some((s, e)) = self.selection_range() {
            return Some(ClipboardOpResult {
                text: self.extract_sanitized_clipboard_range(s, e),
                is_whole_paragraph: false,
            });
        }
        if self.byte_len() == 0 {
            return None;
        }
        let para_idx = self.tree.para_idx_at_byte(self.cursor);
        let (p_start, meta) = self.tree.paragraph_meta(para_idx);
        let text = self
            .slice_cow(p_start..p_start + meta.byte_len as usize)
            .into_owned();
        Some(ClipboardOpResult {
            text,
            is_whole_paragraph: true,
        })
    }

    pub fn cut_selection_or_paragraph(&mut self) -> Option<ClipboardOpResult> {
        if let Some((raw_s, raw_e)) = self.selection_range() {
            let cut = self.extract_sanitized_clipboard_range(raw_s, raw_e);
            let plan = self.plan_doc_replacement(raw_s, raw_e, "");
            if plan.raw_span.is_empty() && plan.replacement.is_empty() {
                self.clear_selection();
                return None;
            }
            self.replace_range(
                plan.raw_span.start,
                plan.raw_span.end,
                &plan.replacement,
                Some(plan.post_cursor),
                None,
                DocumentEditKind::Atomic,
            );
            return Some(ClipboardOpResult {
                text: cut,
                is_whole_paragraph: false,
            });
        }
        if self.byte_len() == 0 {
            return None;
        }
        let para_idx = self.tree.para_idx_at_byte(self.cursor);
        let (p_start, meta) = self.tree.paragraph_meta(para_idx);
        let del_end = p_start + meta.byte_len as usize;
        let del_start = if del_end == self.byte_len() && p_start > 0 {
            p_start - 1
        } else {
            p_start
        };
        let cut = self.slice_cow(p_start..del_end).into_owned();
        self.replace_range(
            del_start,
            del_end,
            "",
            Some(del_start),
            None,
            DocumentEditKind::Atomic,
        );
        Some(ClipboardOpResult {
            text: cut,
            is_whole_paragraph: true,
        })
    }
}
