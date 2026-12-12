pub mod buffer;
pub mod cjk_rules;
pub mod drafts;
pub mod layout;

pub use buffer::{AbsoluteClauseSpan, WriterDocumentBuffer};
pub use cjk_rules::{
    compute_page_numbers, format_genko_sheets, map_for_vertical, page_step_next, page_step_prev,
};
pub use drafts::{DraftRepository, DraftSummary};
pub use layout::{
    move_cursor_horizontal, move_cursor_vertical_rl, place_horizontal, place_vertical,
    PhantomDeletionGap, PhantomLayoutView,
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
    fn vertical_layout_kinsoku_and_western_word_wrap() {
        let p = place_vertical("あいう。え", 3);
        // '。' is line-start prohibited so it hangs at row 3 of col 0
        let period = p.placed.iter().find(|c| c.text == "。").unwrap();
        assert_eq!(period.col, 0);
        assert_eq!(period.row, 3);

        // Western word wrapping in horizontal layout
        let hp = place_horizontal("hello world", 70.0, 20.0, |s| s.chars().count() as f32 * 10.0);
        let w_char = hp.placed.iter().find(|c| c.text == "w").unwrap();
        assert_eq!(w_char.line, 1);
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
        let dir = std::env::temp_dir().join(format!("kobodeck_draft_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut repo = DraftRepository::open(&dir);
        let rec = repo.create_new_draft();
        repo.save_draft(&rec.summary.id, "# 第一章\n吾輩は猫である。");
        let loaded = repo.load_draft(&rec.summary.id).unwrap();
        assert_eq!(loaded.summary.title_preview, "第一章");
        assert_eq!(loaded.content, "# 第一章\n吾輩は猫である。");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
