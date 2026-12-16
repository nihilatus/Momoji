use crate::ime::ImeRenderState;
use crate::writer::cjk_rules::{
    self, next_cluster_end, prev_cluster_start, snap_to_cluster_boundary, TextMetrics,
};
use std::borrow::Cow;
use std::cell::Cell;
use std::collections::VecDeque;
use unicode_segmentation::UnicodeSegmentation;

const MAX_UNDO_STEPS: usize = 500;
const MAX_COALESCED_CHARS: usize = 32;
const MAX_RECENT_EDITS: usize = 64;

/// A replacement in old-document coordinates, paired with its new-document end.
///
/// The unchanged prefix is `..start_byte`; the unchanged suffix starts at
/// `old_end_byte` in the old document and `new_end_byte` in the new document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BufferEdit {
    pub start_byte: usize,
    pub old_end_byte: usize,
    pub new_end_byte: usize,
}

impl BufferEdit {
    /// Composes two consecutive edits into one old-to-new replacement range.
    pub fn merge(self, next: Self) -> Self {
        Self {
            start_byte: self.start_byte.min(next.start_byte),
            old_end_byte: self.old_end_byte + next.old_end_byte.saturating_sub(self.new_end_byte),
            new_end_byte: next.new_end_byte + self.new_end_byte.saturating_sub(next.old_end_byte),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbsoluteClauseSpan {
    pub start_byte: usize,
    pub end_byte: usize,
    pub is_focused: bool,
}

#[derive(Debug, Clone)]
pub struct ComposedDisplaySnapshot<'a> {
    pub display_text: Cow<'a, str>,
    pub display_cursor_byte: usize,
    pub clause_spans: Vec<AbsoluteClauseSpan>,
    pub selection_start_byte: Option<usize>,
    pub selection_end_byte: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardOpResult {
    pub text: String,
    pub is_whole_paragraph: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentEditKind {
    Insert,
    Backspace,
    DeleteForward,
    Replace,
    Atomic,
}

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

#[derive(Debug, Clone)]
struct EditRecord {
    start: usize,
    removed_text: String,
    inserted_text: String,
    before_cursor: usize,
    before_sel_anchor: Option<usize>,
    after_cursor: usize,
    after_sel_anchor: Option<usize>,
    kind: DocumentEditKind,
}

/// Pure-Rust manuscript text buffer with UTF-8 cluster safety, diff-based coalescing Undo/Redo,
/// CJK word-group navigation, paragraph move, and line-level cut/copy.
pub struct WriterDocumentBuffer {
    text: String,
    cached_metrics: Cell<Option<TextMetrics>>,
    cursor: usize,
    selection_anchor: Option<usize>,
    undo_stack: VecDeque<EditRecord>,
    redo_stack: VecDeque<EditRecord>,
    doc_generation: u64,
    edit_version: u64,
    recent_edits: VecDeque<(u64, BufferEdit)>,
}

impl WriterDocumentBuffer {
    pub fn new(initial: impl Into<String>) -> Self {
        let text = initial.into();
        let cursor = text.len();
        Self {
            text,
            cached_metrics: Cell::new(None),
            cursor,
            selection_anchor: None,
            undo_stack: VecDeque::with_capacity(64),
            redo_stack: VecDeque::with_capacity(32),
            doc_generation: 1,
            edit_version: 0,
            recent_edits: VecDeque::with_capacity(MAX_RECENT_EDITS),
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn doc_generation(&self) -> u64 {
        self.doc_generation
    }

    pub fn edit_version(&self) -> u64 {
        self.edit_version
    }

    /// Returns the exact merged edit since `since_version`, or `Err(())` when
    /// the requested history has fallen outside the bounded edit window.
    #[allow(clippy::result_unit_err)]
    pub fn merged_edit_since(&self, since_version: u64) -> Result<Option<BufferEdit>, ()> {
        if since_version == self.edit_version {
            return Ok(None);
        }
        if since_version > self.edit_version {
            return Err(());
        }
        let first_version = since_version
            .checked_add(1)
            .expect("a version less than edit_version cannot overflow");
        let Some(&(front_version, _)) = self.recent_edits.front() else {
            return Err(());
        };
        if front_version > first_version {
            return Err(());
        }
        let mut merged: Option<BufferEdit> = None;
        let mut expected_version = first_version;
        for &(version, edit) in &self.recent_edits {
            if version < first_version {
                continue;
            }
            if version != expected_version {
                return Err(());
            }
            merged = Some(match merged {
                Some(previous) => previous.merge(edit),
                None => edit,
            });
            expected_version += 1;
        }
        if expected_version == self.edit_version + 1 {
            Ok(merged)
        } else {
            Err(())
        }
    }

    fn record_text_edit(&mut self, edit: BufferEdit) {
        self.edit_version += 1;
        self.recent_edits.push_back((self.edit_version, edit));
        if self.recent_edits.len() > MAX_RECENT_EDITS {
            self.recent_edits.pop_front();
        }
    }

    /// Computes UTF-8 byte length, grapheme counts, and genkō-yōshi metrics in one pass.
    pub fn text_metrics(&self) -> TextMetrics {
        if let Some(metrics) = self.cached_metrics.get() {
            return metrics;
        }
        let metrics = cjk_rules::measure_text(&self.text);
        self.cached_metrics.set(Some(metrics));
        metrics
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn has_selection(&self) -> bool {
        matches!(self.selection_anchor, Some(a) if a != self.cursor)
    }

    pub fn selection_range(&self) -> Option<(usize, usize)> {
        let a = self.selection_anchor?;
        if a == self.cursor {
            None
        } else {
            Some((a.min(self.cursor), a.max(self.cursor)))
        }
    }

    pub fn clear_selection(&mut self) -> bool {
        if self.selection_anchor.is_none() {
            return false;
        }
        self.selection_anchor = None;
        true
    }

    pub fn select_all(&mut self) -> bool {
        if self.text.is_empty() {
            return false;
        }
        if self.selection_anchor == Some(0) && self.cursor == self.text.len() {
            return false;
        }
        self.selection_anchor = Some(0);
        self.cursor = self.text.len();
        true
    }

    pub fn set_text(
        &mut self,
        new_text: impl Into<String>,
        new_cursor: Option<usize>,
        clear_history: bool,
    ) {
        let new_text = new_text.into();
        let target_cursor =
            snap_to_cluster_boundary(&new_text, new_cursor.unwrap_or(new_text.len()));
        if clear_history {
            self.text = new_text;
            self.cached_metrics.set(None);
            self.cursor = target_cursor;
            self.selection_anchor = None;
            self.undo_stack.clear();
            self.redo_stack.clear();
            self.doc_generation += 1;
            self.edit_version = 0;
            self.recent_edits.clear();
            return;
        }
        let end = self.text.len();
        self.replace_range(
            0,
            end,
            &new_text,
            Some(target_cursor),
            None,
            DocumentEditKind::Atomic,
        );
    }

    pub fn preceding_context(&self, max_graphemes: usize) -> String {
        let target_end = self
            .selection_range()
            .map(|(s, _)| s)
            .unwrap_or(self.cursor);
        let prefix = &self.text[..target_end];
        let clusters: Vec<&str> = prefix.graphemes(true).rev().take(max_graphemes).collect();
        let mut out = String::new();
        for cluster in clusters.into_iter().rev() {
            out.push_str(cluster);
        }
        out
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
        let safe_start = snap_to_cluster_boundary(&self.text, start.min(self.text.len()));
        let safe_end = snap_to_cluster_boundary(&self.text, end.clamp(safe_start, self.text.len()));
        let removed = self.text[safe_start..safe_end].to_string();
        if removed == replacement {
            return false;
        }

        let before_cursor = self.cursor;
        let before_sel_anchor = self.selection_anchor;

        self.text.replace_range(safe_start..safe_end, replacement);
        self.cached_metrics.set(None);
        self.record_text_edit(BufferEdit {
            start_byte: safe_start,
            old_end_byte: safe_end,
            new_end_byte: safe_start + replacement.len(),
        });

        let after_cursor = snap_to_cluster_boundary(
            &self.text,
            new_cursor.unwrap_or(safe_start + replacement.len()),
        );
        let after_sel_anchor = new_sel_anchor.map(|a| snap_to_cluster_boundary(&self.text, a));

        self.cursor = after_cursor;
        self.selection_anchor = after_sel_anchor;
        let rec = EditRecord {
            start: safe_start,
            removed_text: removed,
            inserted_text: replacement.to_string(),
            before_cursor,
            before_sel_anchor,
            after_cursor,
            after_sel_anchor,
            kind,
        };
        self.push_undo(rec);
        self.redo_stack.clear();
        true
    }

    fn push_undo(&mut self, rec: EditRecord) {
        if let Some(last) = self.undo_stack.back_mut() {
            if let Some(merged) = try_coalesce(last, &rec) {
                *last = merged;
                return;
            }
        }
        self.undo_stack.push_back(rec);
        if self.undo_stack.len() > MAX_UNDO_STEPS {
            self.undo_stack.pop_front();
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some(rec) = self.undo_stack.pop_back() else {
            return false;
        };
        let end = (rec.start + rec.inserted_text.len()).min(self.text.len());
        self.text.replace_range(rec.start..end, &rec.removed_text);
        self.cached_metrics.set(None);
        self.record_text_edit(BufferEdit {
            start_byte: rec.start,
            old_end_byte: end,
            new_end_byte: rec.start + rec.removed_text.len(),
        });
        self.cursor = snap_to_cluster_boundary(&self.text, rec.before_cursor);
        self.selection_anchor = rec
            .before_sel_anchor
            .map(|a| snap_to_cluster_boundary(&self.text, a));
        self.redo_stack.push_back(rec);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(rec) = self.redo_stack.pop_back() else {
            return false;
        };
        let end = (rec.start + rec.removed_text.len()).min(self.text.len());
        self.text.replace_range(rec.start..end, &rec.inserted_text);
        self.cached_metrics.set(None);
        self.record_text_edit(BufferEdit {
            start_byte: rec.start,
            old_end_byte: end,
            new_end_byte: rec.start + rec.inserted_text.len(),
        });
        self.cursor = snap_to_cluster_boundary(&self.text, rec.after_cursor);
        self.selection_anchor = rec
            .after_sel_anchor
            .map(|a| snap_to_cluster_boundary(&self.text, a));
        self.undo_stack.push_back(rec);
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
                start = prev_cluster_start(&self.text, start);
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
        let prev = prev_cluster_start(&self.text, self.cursor);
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
        if self.cursor >= self.text.len() {
            return false;
        }
        let next = next_cluster_end(&self.text, self.cursor);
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
        let snapped = snap_to_cluster_boundary(&self.text, target_byte.min(self.text.len()));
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
        let prev = prev_cluster_start(&self.text, self.cursor);
        self.move_cursor(prev, extend_selection)
    }

    pub fn move_word_left(&mut self, extend_selection: bool) -> bool {
        let mut pos = self.cursor;
        if pos == 0 {
            return self.move_cursor(0, extend_selection);
        }
        pos = prev_cluster_start(&self.text, pos);
        let target_class = char_class_at(&self.text, pos);
        while pos > 0 {
            let p = prev_cluster_start(&self.text, pos);
            if char_class_at(&self.text, p) != target_class {
                break;
            }
            pos = p;
        }
        self.move_cursor(pos, extend_selection)
    }

    pub fn move_word_right(&mut self, extend_selection: bool) -> bool {
        let len = self.text.len();
        let mut pos = self.cursor;
        if pos >= len {
            return self.move_cursor(len, extend_selection);
        }
        let target_class = char_class_at(&self.text, pos);
        pos = next_cluster_end(&self.text, pos);
        while pos < len && char_class_at(&self.text, pos) == target_class {
            pos = next_cluster_end(&self.text, pos);
        }
        self.move_cursor(pos, extend_selection)
    }

    pub fn move_line_start(&mut self, extend_selection: bool) -> bool {
        let start = self.text[..self.cursor]
            .rfind('\n')
            .map(|i| i + 1)
            .unwrap_or(0);
        self.move_cursor(start, extend_selection)
    }

    pub fn move_line_end(&mut self, extend_selection: bool) -> bool {
        let end = self.text[self.cursor..]
            .find('\n')
            .map(|i| self.cursor + i)
            .unwrap_or(self.text.len());
        self.move_cursor(end, extend_selection)
    }

    pub fn copy_selection_or_paragraph(&self) -> Option<ClipboardOpResult> {
        if let Some((s, e)) = self.selection_range() {
            return Some(ClipboardOpResult {
                text: self.text[s..e].to_string(),
                is_whole_paragraph: false,
            });
        }
        if self.text.is_empty() {
            return None;
        }
        let (p_start, p_end) = self.paragraph_bounds(self.cursor);
        let mut out = self.text[p_start..p_end].to_string();
        if p_end < self.text.len() && self.text.as_bytes()[p_end] == b'\n' {
            out.push('\n');
        }
        Some(ClipboardOpResult {
            text: out,
            is_whole_paragraph: true,
        })
    }

    pub fn cut_selection_or_paragraph(&mut self) -> Option<ClipboardOpResult> {
        if let Some((s, e)) = self.selection_range() {
            let cut = self.text[s..e].to_string();
            self.replace_range(s, e, "", Some(s), None, DocumentEditKind::Atomic);
            return Some(ClipboardOpResult {
                text: cut,
                is_whole_paragraph: false,
            });
        }
        if self.text.is_empty() {
            return None;
        }
        let (p_start, p_end) = self.paragraph_bounds(self.cursor);
        let del_end = if p_end < self.text.len() && self.text.as_bytes()[p_end] == b'\n' {
            p_end + 1
        } else {
            p_end
        };
        let del_start = if del_end == self.text.len()
            && p_start > 0
            && self.text.as_bytes()[p_start - 1] == b'\n'
        {
            p_start - 1
        } else {
            p_start
        };
        let cut = self.text[p_start..del_end].to_string();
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

    pub fn move_selected_paragraphs(&mut self, direction: isize) -> bool {
        if direction == 0 || self.text.is_empty() {
            return false;
        }
        let (sel_start, sel_end) = self.selection_range().unwrap_or((self.cursor, self.cursor));
        let block_start = self.text[..sel_start]
            .rfind('\n')
            .map(|i| i + 1)
            .unwrap_or(0);
        let eff_end =
            if sel_end > sel_start && self.text.as_bytes().get(sel_end - 1) == Some(&b'\n') {
                sel_end - 1
            } else {
                sel_end
            };
        let block_end = self.text[eff_end..]
            .find('\n')
            .map(|i| eff_end + i)
            .unwrap_or(self.text.len());

        if direction < 0 {
            if block_start == 0 {
                return false;
            }
            let prev_end = block_start - 1;
            let prev_start = self.text[..prev_end]
                .rfind('\n')
                .map(|i| i + 1)
                .unwrap_or(0);
            let prev_para = &self.text[prev_start..prev_end];
            let cur_block = &self.text[block_start..block_end];
            let replacement = format!("{}\n{}", cur_block, prev_para);
            let shift = block_start - prev_start;
            let new_cursor = self.cursor.saturating_sub(shift);
            let new_anchor = self.selection_anchor.map(|a| a.saturating_sub(shift));
            self.replace_range(
                prev_start,
                block_end,
                &replacement,
                Some(new_cursor),
                new_anchor,
                DocumentEditKind::Atomic,
            )
        } else {
            if block_end >= self.text.len() {
                return false;
            }
            let next_start = block_end + 1;
            let next_end = self.text[next_start..]
                .find('\n')
                .map(|i| next_start + i)
                .unwrap_or(self.text.len());
            let cur_block = &self.text[block_start..block_end];
            let next_para = &self.text[next_start..next_end];
            let replacement = format!("{}\n{}", next_para, cur_block);
            let shift = next_para.len() + 1;
            let new_cursor = self.cursor + shift;
            let new_anchor = self.selection_anchor.map(|a| a + shift);
            self.replace_range(
                block_start,
                next_end,
                &replacement,
                Some(new_cursor),
                new_anchor,
                DocumentEditKind::Atomic,
            )
        }
    }

    pub fn build_display_snapshot(&self, ime: &ImeRenderState) -> ComposedDisplaySnapshot<'_> {
        if !ime.is_composing() {
            let (sel_s, sel_e) = match self.selection_range() {
                Some((s, e)) => (Some(s), Some(e)),
                None => (None, None),
            };
            return ComposedDisplaySnapshot {
                display_text: Cow::Borrowed(&self.text),
                display_cursor_byte: self.cursor,
                clause_spans: Vec::new(),
                selection_start_byte: sel_s,
                selection_end_byte: sel_e,
            };
        }

        let insert_at = self.cursor;
        let mut display = String::with_capacity(self.text.len() + ime.inline_text.len());
        display.push_str(&self.text[..insert_at]);
        display.push_str(&ime.inline_text);
        display.push_str(&self.text[insert_at..]);

        let spans = ime
            .clause_spans
            .iter()
            .map(|s| AbsoluteClauseSpan {
                start_byte: insert_at + s.start_byte,
                end_byte: insert_at + s.end_byte,
                is_focused: s.is_focused,
            })
            .collect();

        ComposedDisplaySnapshot {
            display_text: Cow::Owned(display),
            display_cursor_byte: insert_at + ime.inline_cursor_byte,
            clause_spans: spans,
            selection_start_byte: None,
            selection_end_byte: None,
        }
    }

    fn paragraph_bounds(&self, at: usize) -> (usize, usize) {
        let start = self.text[..at].rfind('\n').map(|i| i + 1).unwrap_or(0);
        let end = self.text[at..]
            .find('\n')
            .map(|i| at + i)
            .unwrap_or(self.text.len());
        (start, end)
    }
}

fn try_coalesce(prev: &EditRecord, next: &EditRecord) -> Option<EditRecord> {
    if prev.kind != next.kind {
        return None;
    }
    match prev.kind {
        DocumentEditKind::Insert => {
            if prev.removed_text.is_empty()
                && next.removed_text.is_empty()
                && next.start == prev.start + prev.inserted_text.len()
                && !next.inserted_text.contains('\n')
                && cjk_rules::grapheme_count(&prev.inserted_text)
                    + cjk_rules::grapheme_count(&next.inserted_text)
                    <= MAX_COALESCED_CHARS
            {
                let mut merged = prev.clone();
                merged.inserted_text.push_str(&next.inserted_text);
                merged.after_cursor = next.after_cursor;
                merged.after_sel_anchor = next.after_sel_anchor;
                return Some(merged);
            }
        }
        DocumentEditKind::Backspace => {
            if prev.inserted_text.is_empty()
                && next.inserted_text.is_empty()
                && next.start + next.removed_text.len() == prev.start
                && !next.removed_text.contains('\n')
                && cjk_rules::grapheme_count(&prev.removed_text)
                    + cjk_rules::grapheme_count(&next.removed_text)
                    <= MAX_COALESCED_CHARS
            {
                let mut merged = prev.clone();
                merged.start = next.start;
                merged.removed_text = format!("{}{}", next.removed_text, prev.removed_text);
                merged.after_cursor = next.after_cursor;
                merged.after_sel_anchor = next.after_sel_anchor;
                return Some(merged);
            }
        }
        DocumentEditKind::DeleteForward
            if prev.inserted_text.is_empty()
                && next.inserted_text.is_empty()
                && next.start == prev.start
                && !next.removed_text.contains('\n')
                && cjk_rules::grapheme_count(&prev.removed_text)
                    + cjk_rules::grapheme_count(&next.removed_text)
                    <= MAX_COALESCED_CHARS =>
        {
            let mut merged = prev.clone();
            merged.removed_text.push_str(&next.removed_text);
            merged.after_cursor = next.after_cursor;
            merged.after_sel_anchor = next.after_sel_anchor;
            return Some(merged);
        }
        _ => {}
    }
    None
}

fn char_class_at(text: &str, byte_idx: usize) -> CharClass {
    let Some(ch) = text[byte_idx..].chars().next() else {
        return CharClass::Punctuation;
    };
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

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_metrics_match_text(buf: &WriterDocumentBuffer) {
        assert_eq!(buf.text_metrics(), cjk_rules::measure_text(buf.text()));
    }

    #[test]
    fn cached_text_metrics_follow_document_edits() {
        let mut buf = WriterDocumentBuffer::new("あ");
        assert_metrics_match_text(&buf);

        assert!(buf.insert("い"));
        assert_metrics_match_text(&buf);
        assert!(buf.backspace());
        assert_metrics_match_text(&buf);
        assert!(buf.undo());
        assert_metrics_match_text(&buf);
        assert!(buf.redo());
        assert_metrics_match_text(&buf);

        buf.set_text("か\nき", None, true);
        assert_metrics_match_text(&buf);
    }

    fn assert_edit_sequence(original: &str, replacements: &[(&str, &str)]) {
        let mut old = original.to_string();
        let mut merged: Option<BufferEdit> = None;
        for (removed, inserted) in replacements {
            let start = old.find(removed).unwrap_or(0);
            let end = start + removed.len();
            let edit = BufferEdit {
                start_byte: start,
                old_end_byte: end,
                new_end_byte: start + inserted.len(),
            };
            old.replace_range(start..end, inserted);
            merged = Some(match merged {
                Some(previous) => previous.merge(edit),
                None => edit,
            });
        }
        let merged = merged.unwrap();
        assert_eq!(&original[..merged.start_byte], &old[..merged.start_byte]);
        assert_eq!(
            &original[merged.old_end_byte..],
            &old[merged.new_end_byte..]
        );
        let mut reapplied = original.to_string();
        reapplied.replace_range(
            merged.start_byte..merged.old_end_byte,
            &old[merged.start_byte..merged.new_end_byte],
        );
        assert_eq!(reapplied, old);
    }

    #[test]
    fn buffer_edit_merge_covers_adjacent_nested_disjoint_and_undo_redo_sequences() {
        assert_edit_sequence("abcdef", &[("cd", "X"), ("e", "YZ")]);
        assert_edit_sequence("abcdef", &[("bc", "WXYZ"), ("WXYZ", "Q")]);
        assert_edit_sequence("abcdef", &[("ab", "X"), ("ef", "Y")]);
        assert_edit_sequence("abcdef", &[("bcd", ""), ("a", "AA"), ("f", "FF")]);
        assert_edit_sequence("abcdef", &[("c", "C"), ("C", ""), ("", "Z")]);

        let mut buf = WriterDocumentBuffer::new("abc");
        assert_eq!(buf.merged_edit_since(0), Ok(None));
        buf.insert("D");
        buf.backspace();
        buf.undo();
        buf.redo();
        let merged = buf.merged_edit_since(0).unwrap().unwrap();
        let original = "abc";
        assert_eq!(
            &original[..merged.start_byte],
            &buf.text()[..merged.start_byte]
        );
        assert_eq!(
            &original[merged.old_end_byte..],
            &buf.text()[merged.new_end_byte..]
        );
        for _ in 0..super::MAX_RECENT_EDITS + 2 {
            buf.insert("x");
        }
        assert_eq!(buf.merged_edit_since(0), Err(()));
        assert_eq!(buf.merged_edit_since(buf.edit_version() + 1), Err(()));
        let generation = buf.doc_generation();
        buf.set_text("reset", None, true);
        assert_eq!(buf.doc_generation(), generation + 1);
        assert_eq!(buf.edit_version(), 0);
        assert_eq!(buf.merged_edit_since(0), Ok(None));
    }

    #[test]
    fn inserted_windows_line_endings_are_normalized() {
        let mut buf = WriterDocumentBuffer::new("");
        assert!(buf.insert("甲\r\n乙\r丙"));
        assert_eq!(buf.text(), "甲\n乙\n丙");
        assert_metrics_match_text(&buf);
    }

    #[test]
    fn display_snapshot_borrows_when_idle_and_owns_when_composing() {
        use crate::ime::controller::{ImePhase, InlineClauseSpan};

        let mut buf = WriterDocumentBuffer::new("あいうえお");
        buf.move_cursor("あ".len(), false);
        buf.move_cursor("あい".len(), true);

        let idle_ime = ImeRenderState {
            phase: ImePhase::Idle,
            inline_text: String::new(),
            inline_cursor_byte: 0,
            clause_spans: Vec::new(),
            active_candidates: Vec::new(),
            selected_candidate_index: 0,
        };
        let idle_snap = buf.build_display_snapshot(&idle_ime);
        assert!(matches!(idle_snap.display_text, Cow::Borrowed(_)));
        assert!(std::ptr::eq(
            idle_snap.display_text.as_ptr(),
            buf.text().as_ptr()
        ));
        assert_eq!(idle_snap.selection_start_byte, Some("あ".len()));
        assert_eq!(idle_snap.selection_end_byte, Some("あい".len()));

        buf.clear_selection();
        buf.move_cursor("あ".len(), false);
        let composing_ime = ImeRenderState {
            phase: ImePhase::InlineConvert,
            inline_text: "漢字".to_string(),
            inline_cursor_byte: "漢字".len(),
            clause_spans: vec![InlineClauseSpan {
                start_byte: 0,
                end_byte: "漢字".len(),
                is_focused: true,
            }],
            active_candidates: Vec::new(),
            selected_candidate_index: 0,
        };
        let comp_snap = buf.build_display_snapshot(&composing_ime);
        assert!(matches!(comp_snap.display_text, Cow::Owned(_)));
        assert_eq!(comp_snap.display_text.as_ref(), "あ漢字いうえお");
        assert_eq!(comp_snap.display_cursor_byte, "あ漢字".len());
        assert_eq!(
            comp_snap.clause_spans,
            vec![AbsoluteClauseSpan {
                start_byte: "あ".len(),
                end_byte: "あ漢字".len(),
                is_focused: true,
            }]
        );
        assert_eq!(comp_snap.selection_start_byte, None);
        assert_eq!(comp_snap.selection_end_byte, None);
    }
}
