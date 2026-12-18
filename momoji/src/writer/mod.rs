pub mod buffer;
pub mod cjk_rules;
pub mod diff;
pub mod drafts;
pub mod layout;
pub mod layout_cache;
pub mod paragraph_tree;
pub(crate) mod save_worker;
pub mod wal;

pub use buffer::{
    translate_position_through_edit, AbsoluteClauseSpan, BufferEdit, WriterDocumentBuffer,
};
pub use cjk_rules::detect_heading_level;
#[allow(unused_imports)] // public re-export surface for drafting callers and tests
pub use cjk_rules::{
    char_roles, char_roles_for_cluster, compute_genko_grid, compute_page_numbers,
    format_genko_sheets, map_for_vertical, measure_text, page_step_next, page_step_prev,
    vertical_glyph_offset, CharRoles, TextMetrics, TypesetMetrics, TypesetPolicy, VerticalGlyph,
    DEFAULT_TYPESET_METRICS, DEFAULT_TYPESET_POLICY, GENKO_CELLS_PER_SHEET, GENKO_COLS,
    GENKO_LINES_PER_SHEET, HANGING_ALLOWED, INSEPARABLE, NO_LINE_END, NO_LINE_START,
    ROTATE_VERTICAL, SMALL_KANA, UPPER_RIGHT_PUNCT,
};
pub use paragraph_tree::{
    DocHash, DocumentSnapshot, OutlineEntry, ParaMeta, ParagraphTree, TreeSummary,
};

pub use diff::{
    diff_hunk_index_at, diff_kind_at, diff_paragraph_inline, diff_paragraph_trees,
    diff_paragraph_trees_timed, map_para_across_diff, next_diff_hunk, prev_diff_hunk, DiffHunk,
    DiffKind, DiffTreePerfStats, InlineDiffCache, InlineDiffKey, MAX_INLINE_DIFF_CLUSTERS,
};
pub use drafts::{
    DraftRepository, DraftSummary, DraftTreeRecord, RecoveryCandidate, RecoveryKind,
    WalReconcileEvent,
};

pub use layout::{
    measure_horizontal_paragraph_units, measure_horizontal_paragraph_units_with_policy,
    measure_vertical_paragraph_units, measure_vertical_paragraph_units_with_policy,
    place_horizontal, place_horizontal_paragraph, place_horizontal_paragraph_with_policy,
    place_horizontal_with_policy, place_vertical, place_vertical_paragraph,
    place_vertical_paragraph_with_policy, place_vertical_with_policy, CursorMoveDirection,
    HorizontalClusterStop, ParagraphLayout, ParagraphPlaced, PhantomDeletionGap, PhantomLayoutView,
    PlacedHorizontalItem, PlacedVerticalItem, TextMeasurer, VerticalClusterStop,
};
/// Whole-text cursor movement is a test-only reference; production movement
/// uses `PaneLayoutCache::move_cursor_*`.
#[cfg(test)]
pub use layout::{move_cursor_horizontal, move_cursor_vertical_rl};
pub use layout_cache::{
    LayoutKey, PaneLayoutCache, ParagraphInfo, UnitParaLocation, ViewportAnchor,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_buffer_undo_redo_and_paragraph_move() {
        let mut buf = WriterDocumentBuffer::new("第一段落\n第二段落\n第三段落");
        buf.move_cursor(0, false);
        assert!(buf.move_selected_paragraphs(1));
        assert_eq!(buf.text(), "第二段落\n第一段落\n第三段落");
        assert!(buf.undo());
        assert_eq!(buf.text(), "第一段落\n第二段落\n第三段落");
        assert!(buf.redo());
        assert_eq!(buf.text(), "第二段落\n第一段落\n第三段落");
    }

    #[test]
    fn grapheme_navigation_and_separated_text_metrics() {
        let initial = "か\u{3099}葛\u{E0100}👍\u{1F3FD}👨\u{200D}👩\u{200D}👧\u{200D}👦🇯🇵\n2026年";
        let buf = WriterDocumentBuffer::new(initial);

        let m = buf.text_metrics();
        assert_eq!(m.utf8_bytes, initial.len());
        // Line 1: が, 葛󠄀, 👍🏽, 👨‍👩‍👧‍👦, 🇯🇵 (5) + \n (1) + Line 2: 2,0,2,6,年 (5) = 11 graphemes
        assert_eq!(m.grapheme_count, 11);
        assert_eq!(m.visible_grapheme_count, 10);
        // Line 1: 5 cells padded to 20 by newline; Line 2: 2026 (2 cells) + 年 (1 cell) = 3 cells
        assert_eq!(m.genko_cells, 23);

        // Cursor & Backspace treat multi-codepoint clusters atomically
        let mut edit = WriterDocumentBuffer::new("か\u{3099}🇯🇵👨\u{200D}👩\u{200D}👧\u{200D}👦");
        assert!(edit.backspace());
        assert_eq!(edit.text(), "か\u{3099}🇯🇵");
        assert!(edit.move_left(false));
        assert_eq!(edit.cursor(), "か\u{3099}".len());
        assert!(edit.backspace());
        assert_eq!(edit.text(), "🇯🇵");
    }

    #[test]
    fn vertical_layout_kinsoku_and_western_word_wrap() {
        let p = place_vertical("あいう。え", 3);
        // '。' is line-start prohibited so it hangs at row 3 of col 0
        let period = p
            .placed
            .iter()
            .find(|c| c.as_str("あいう。え") == "。")
            .unwrap();
        assert_eq!(period.col, 0);
        assert_eq!(period.row, 3);

        // Western word wrapping in horizontal layout
        let hp = place_horizontal("hello world", 70.0, 20.0, |s| {
            s.chars().count() as f32 * 10.0
        });
        let w_char = hp
            .placed
            .iter()
            .find(|c| c.as_str("hello world") == "w")
            .unwrap();
        assert_eq!(w_char.line, 1);
    }

    #[test]
    fn both_layout_directions_handle_all_line_endings() {
        let content = "甲\r\n乙\r丙";
        let vertical = place_vertical(content, 20);
        assert_eq!(vertical.total_cols, 3);
        assert_eq!(vertical.stop_cols.len(), content.len() + 1);
        assert_eq!(vertical.stop_rows.len(), content.len() + 1);
        assert!(vertical
            .stop_cols
            .iter()
            .all(|&col| col < vertical.total_cols));

        let horizontal = place_horizontal(content, 1000.0, 20.0, |_| 20.0);
        assert_eq!(horizontal.total_lines, 3);
        assert_eq!(horizontal.stop_lines.len(), content.len() + 1);
        assert_eq!(horizontal.stop_x.len(), content.len() + 1);
        assert!(horizontal
            .stop_lines
            .iter()
            .all(|&line| line < horizontal.total_lines));
    }

    #[test]
    fn phantom_deletion_gap_preserves_tail_positions() {
        let gap = PhantomDeletionGap {
            anchor_byte: "あ".len(),
            hidden_text: "い".to_string(),
            cursor_at_gap_end: false,
        };
        let view = PhantomLayoutView::build("あう", "あ".len(), Some(&gap));
        assert_eq!(view.layout_content, "あいう");
        assert!(view.is_hidden("あ".len()));
        assert!(!view.is_hidden("あい".len()));
    }

    #[test]
    fn vertical_visual_cursor_navigation() {
        let next = move_cursor_vertical_rl("あいう\nえおか", 0, 5, CursorMoveDirection::Left);
        assert_eq!(next, "あいう\n".len());
        let back = move_cursor_vertical_rl("あいう\nえおか", next, 5, CursorMoveDirection::Right);
        assert_eq!(back, 0);
    }

    #[test]
    fn million_char_document_edits_snapshot_streaming_and_cache_stability() {
        let para_body = "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほ";
        let mut original = String::new();
        for i in 0..28_000 {
            original.push_str(&format!("{i:05}:{para_body}\n"));
        }
        assert!(original.chars().count() > 1_000_000);
        assert!(original.len() > 2_500_000);
        let mut reference = original.clone();
        let mut buf = WriterDocumentBuffer::new(original.clone());
        assert_eq!(buf.text_metrics(), measure_text(&reference));
        assert_eq!(buf.paragraph_tree().para_count(), 28_001);

        // Head edit.
        buf.move_cursor(0, false);
        assert!(buf.insert("頭"));
        reference.insert(0, '頭');
        // Middle edit (snap through the buffer so both sides agree).
        let mid = buf.byte_len() / 2;
        buf.move_cursor(mid, false);
        let mid = buf.cursor();
        assert!(buf.insert("中"));
        reference.insert(mid, '中');
        // Tail edit.
        buf.move_cursor(buf.byte_len(), false);
        assert!(buf.insert("尾"));
        reference.push('尾');

        assert_eq!(buf.to_string_full(), reference);
        assert_eq!(buf.text_metrics(), measure_text(&reference));

        // Undo the three independent inserts.
        assert!(buf.undo() && buf.undo() && buf.undo());
        assert_eq!(buf.to_string_full(), original);
        assert_eq!(buf.text_metrics(), measure_text(&original));

        // O(1) snapshot streams back the exact bytes with no 3 MB buffer.
        let snapshot = buf.snapshot();
        let mut streamed = Vec::new();
        snapshot.write_to(&mut streamed).unwrap();
        assert_eq!(streamed, original.as_bytes());

        // Phase-2 layout cache: a head edit keeps paragraph identities stable
        // beyond the touched paragraph and paragraph count unchanged.
        let mut cache = PaneLayoutCache::new();
        cache.set_layout_key(LayoutKey::vertical(18));
        cache.sync_with_buffer(&buf);
        let total_before = cache.total_paras();
        let tail_para_id = cache.paragraph_info(total_before - 2).unwrap().para_id;
        buf.move_cursor(0, false);
        assert!(buf.insert("X"));
        cache.sync_with_buffer(&buf);
        assert_eq!(cache.total_paras(), total_before);
        assert_eq!(
            cache.paragraph_info(total_before - 2).unwrap().para_id,
            tail_para_id
        );
        // Directional cursor movement through the cache still works.
        let target = cache.move_cursor_vertical_rl(&buf, 18, CursorMoveDirection::Left);
        assert!(target > 0);
    }

    #[test]
    fn draft_repository_atomic_save_and_reload() {
        let dir = std::env::temp_dir().join(format!("momoji_draft_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut repo = DraftRepository::open(&dir);
        let rec = repo.create_new_draft().unwrap();
        repo.save_draft(&rec.summary.id, "# 第一章\n吾輩は猫である。")
            .unwrap();
        let loaded = repo.load_draft(&rec.summary.id).unwrap();
        assert_eq!(loaded.summary.title_preview, "第一章");
        assert_eq!(loaded.content, "# 第一章\n吾輩は猫である。");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
