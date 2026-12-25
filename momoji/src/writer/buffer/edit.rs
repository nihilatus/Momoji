use super::history::{EditPayload, EditRecord};
use super::{BufferEdit, ClipboardOpResult, DocumentEditKind, WriterDocumentBuffer};
use crate::writer::cjk_rules::snap_to_cluster_boundary;
use crate::writer::paragraph_tree::ParagraphTree;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Newline,
    Whitespace,
    Kanji,
    Hiragana,
    Katakana,
    LatinDigit,
    Punctuation,
}

fn char_class_of(ch: char) -> CharClass {
    if ch == '\n' {
        return CharClass::Newline;
    }
    if ch.is_whitespace() || ch == '\u{3000}' {
        return CharClass::Whitespace;
    }
    let cp = ch as u32;
    if (0x3041..=0x309F).contains(&cp) {
        return CharClass::Hiragana;
    }
    if (0x30A0..=0x30FF).contains(&cp) || (0xFF66..=0xFF9F).contains(&cp) {
        return CharClass::Katakana;
    }
    if (0x4E00..=0x9FFF).contains(&cp)
        || (0x3400..=0x4DBF).contains(&cp)
        || (0x20000..=0x2EBEF).contains(&cp)
    {
        return CharClass::Kanji;
    }
    if ch.is_ascii_alphanumeric() {
        return CharClass::LatinDigit;
    }
    CharClass::Punctuation
}

impl WriterDocumentBuffer {
    /// Sets cursor and selection anchor together, snapping both to grapheme
    /// cluster boundaries. Used to restore a pane's independent cursor when
    /// two panes share one document buffer. An anchor equal to the cursor
    /// is normalized away, matching `move_cursor` semantics.
    pub fn set_cursor_and_selection(&mut self, cursor: usize, anchor: Option<usize>) {
        let snapped_cursor = self.snap_to_cluster_boundary_at(cursor.min(self.byte_len()));
        let snapped_anchor = anchor
            .map(|a| self.snap_to_cluster_boundary_at(a.min(self.byte_len())))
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
        let target_cursor =
            snap_to_cluster_boundary(&new_text, new_cursor.unwrap_or(new_text.len()));
        if clear_history {
            self.tree = ParagraphTree::from_str(&new_text);
            self.cursor = target_cursor;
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
            Some(target_cursor),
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

        let after_cursor = self.snap_to_cluster_boundary_at(
            new_cursor
                .unwrap_or(safe_start + replacement.len())
                .min(self.byte_len()),
        );
        let after_sel_anchor = new_sel_anchor.map(|a| self.snap_to_cluster_boundary_at(a));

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

    pub fn insert(&mut self, s: &str) -> bool {
        let inserted = crate::writer::drafts::normalize_line_endings(s);
        if inserted.is_empty() && !self.has_selection() {
            return false;
        }
        let (start, end) = self.selection_range().unwrap_or((self.cursor, self.cursor));
        let kind = if start != end {
            DocumentEditKind::Replace
        } else {
            DocumentEditKind::Insert
        };
        self.replace_range(start, end, &inserted, None, None, kind)
    }

    pub fn delete_selection(&mut self) -> bool {
        let Some((s, e)) = self.selection_range() else {
            return false;
        };
        self.replace_range(s, e, "", Some(s), None, DocumentEditKind::Replace)
    }

    pub fn apply_ime_commit(&mut self, commit_text: &str, delete_before_chars: usize) -> bool {
        let (base_start, base_end) = self.selection_range().unwrap_or((self.cursor, self.cursor));
        let mut start = base_start;
        if base_start == base_end && delete_before_chars > 0 {
            for _ in 0..delete_before_chars {
                start = self.prev_cluster_start_at(start);
            }
        }
        if start == base_end && commit_text.is_empty() {
            return false;
        }
        let kind = if start == base_end {
            DocumentEditKind::Insert
        } else {
            DocumentEditKind::Replace
        };
        self.replace_range(start, base_end, commit_text, None, None, kind)
    }

    pub fn backspace(&mut self) -> bool {
        if self.has_selection() {
            return self.delete_selection();
        }
        if self.cursor == 0 {
            return false;
        }
        let prev = self.prev_cluster_start_at(self.cursor);
        self.replace_range(
            prev,
            self.cursor,
            "",
            Some(prev),
            None,
            DocumentEditKind::Backspace,
        )
    }

    pub fn delete_forward(&mut self) -> bool {
        if self.has_selection() {
            return self.delete_selection();
        }
        if self.cursor >= self.byte_len() {
            return false;
        }
        let next = self.next_cluster_end_at(self.cursor);
        self.replace_range(
            self.cursor,
            next,
            "",
            Some(self.cursor),
            None,
            DocumentEditKind::DeleteForward,
        )
    }

    pub fn move_cursor(&mut self, target_byte: usize, extend_selection: bool) -> bool {
        let snapped = self.snap_to_cluster_boundary_at(target_byte.min(self.byte_len()));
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
                self.cursor = s;
                return true;
            }
        }
        let prev = self.prev_cluster_start_at(self.cursor);
        self.move_cursor(prev, extend_selection)
    }

    pub fn move_word_left(&mut self, extend_selection: bool) -> bool {
        let mut pos = self.cursor;
        if pos == 0 {
            return self.move_cursor(0, extend_selection);
        }
        pos = self.prev_cluster_start_at(pos);
        let target_class = self.char_class_at_byte(pos);
        while pos > 0 {
            let p = self.prev_cluster_start_at(pos);
            if self.char_class_at_byte(p) != target_class {
                break;
            }
            pos = p;
        }
        self.move_cursor(pos, extend_selection)
    }

    pub fn move_word_right(&mut self, extend_selection: bool) -> bool {
        let len = self.byte_len();
        let mut pos = self.cursor;
        if pos >= len {
            return self.move_cursor(len, extend_selection);
        }
        let target_class = self.char_class_at_byte(pos);
        pos = self.next_cluster_end_at(pos);
        while pos < len && self.char_class_at_byte(pos) == target_class {
            pos = self.next_cluster_end_at(pos);
        }
        self.move_cursor(pos, extend_selection)
    }

    pub fn move_line_start(&mut self, extend_selection: bool) -> bool {
        let start = self.paragraph_bounds_at(self.cursor).0;
        self.move_cursor(start, extend_selection)
    }

    pub fn move_line_end(&mut self, extend_selection: bool) -> bool {
        let end = self.paragraph_bounds_at(self.cursor).1;
        self.move_cursor(end, extend_selection)
    }

    pub fn copy_selection_or_paragraph(&self) -> Option<ClipboardOpResult> {
        if let Some((s, e)) = self.selection_range() {
            return Some(ClipboardOpResult {
                text: self.slice_cow(s..e).into_owned(),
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
        if let Some((s, e)) = self.selection_range() {
            let cut = self.slice_cow(s..e).into_owned();
            self.replace_range(s, e, "", Some(s), None, DocumentEditKind::Atomic);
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

    fn char_class_at_byte(&self, byte_idx: usize) -> CharClass {
        if byte_idx >= self.byte_len() {
            return CharClass::Punctuation;
        }
        let (leaf_start, leaf_text) = self.tree.leaf_containing(byte_idx);
        let Some(ch) = leaf_text[byte_idx - leaf_start..].chars().next() else {
            return CharClass::Punctuation;
        };
        char_class_of(ch)
    }
}
