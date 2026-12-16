pub mod buffer;
pub mod cjk_rules;
pub mod drafts;
pub mod layout;
pub mod layout_cache;

pub use buffer::{AbsoluteClauseSpan, BufferEdit, WriterDocumentBuffer};
#[allow(unused_imports)]
pub use cjk_rules::{
    compute_genko_grid, compute_page_numbers, format_genko_sheets, map_for_vertical, measure_text,
    page_step_next, page_step_prev, TextMetrics, GENKO_CELLS_PER_SHEET, GENKO_COLS,
    GENKO_LINES_PER_SHEET,
};

pub use drafts::{DraftRepository, DraftSummary, RecoveryCandidate, RecoveryKind};

pub use layout::{
    measure_horizontal_paragraph_units, measure_vertical_paragraph_units, move_cursor_horizontal,
    move_cursor_vertical_rl, place_horizontal, place_horizontal_paragraph, place_vertical,
    place_vertical_paragraph, HorizontalClusterStop, ParagraphLayout, ParagraphPlaced,
    PhantomDeletionGap, PhantomLayoutView, PlacedHorizontalItem, PlacedVerticalItem,
    VerticalClusterStop,
};
pub use layout_cache::{
    LayoutKey, PaneLayoutCache, ParagraphInfo, UnitParaLocation, ViewportAnchor,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ime::KeyCode;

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
        let next = move_cursor_vertical_rl("あいう\nえおか", 0, 5, KeyCode::Left);
        assert_eq!(next, "あいう\n".len());
        let back = move_cursor_vertical_rl("あいう\nえおか", next, 5, KeyCode::Right);
        assert_eq!(back, 0);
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
