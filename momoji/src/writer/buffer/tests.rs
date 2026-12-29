use super::*;
use crate::writer::{cjk_rules, TreeParaIdx};

fn assert_metrics_match_text(buf: &WriterDocumentBuffer) {
    assert_eq!(buf.text_metrics(), cjk_rules::measure_text(&buf.text()));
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

#[test]
fn preceding_context_returns_last_n_grapheme_clusters_including_cross_leaf() {
    // Multi-codepoint clusters (NFD dakuten, IVS, ZWJ sequence, regional
    // -indicator flag) repeated over many leaves: walking back from any
    // cursor must land on grapheme boundaries and copy whole clusters.
    let para = "あか\u{3099}葛\u{E0100}👨\u{200D}👩🇯🇵\n";
    let text = para.repeat(200);
    let boundaries = cjk_rules::grapheme_boundaries(&text);
    let mut buf = WriterDocumentBuffer::new(&text);
    for (idx, &cursor) in boundaries.iter().enumerate() {
        buf.move_cursor(cursor, false);
        for n in [0usize, 1, 3, 7, 64] {
            let start = boundaries[idx.saturating_sub(n)];
            assert_eq!(
                buf.preceding_context(n),
                &text[start..cursor],
                "cursor={cursor} n={n}"
            );
        }
    }
    // With an active selection the context ends at the selection start.
    buf.move_cursor(boundaries[10], false);
    buf.move_cursor(boundaries[20], true);
    assert_eq!(
        buf.preceding_context(3),
        &text[boundaries[7]..boundaries[10]]
    );
    assert_eq!(buf.preceding_context(0), "");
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
fn six_hundred_undo_and_redo_steps_roundtrip() {
    let mut buf = WriterDocumentBuffer::new("");
    let mut expected = String::new();
    // Newline-terminated chunks stay separate undo steps (no
    // coalescing); 600 steps exceed the former 500-step cap.
    for i in 0..600 {
        let line = format!("文{i}\n");
        assert!(buf.insert(&line));
        expected.push_str(&line);
    }
    assert_eq!(buf.text(), expected.as_str());
    let end_cursor = buf.cursor();
    assert_eq!(end_cursor, expected.len());

    for _ in 0..600 {
        assert!(buf.undo());
    }
    assert_eq!(buf.text(), "");
    assert_eq!(buf.cursor(), 0);
    assert!(!buf.undo());

    for _ in 0..600 {
        assert!(buf.redo());
    }
    assert_eq!(buf.text(), expected.as_str());
    assert_eq!(buf.cursor(), end_cursor);
    assert!(!buf.redo());
}

#[test]
fn undo_budget_evicts_oldest_beyond_eight_megabytes_but_keeps_minimum_steps() {
    let mut buf = WriterDocumentBuffer::new("");
    // Newline-terminated paragraph chunks: each insert stays leaf-local
    // and the embedded `\n` also prevents undo coalescing.
    let chunk = format!("{}\n", "あ".repeat(10_000)); // 30_001 bytes per record
    for _ in 0..300 {
        assert!(buf.insert(&chunk));
    }
    assert!(
        buf.undo_bytes <= MAX_UNDO_BYTES,
        "undo_bytes={} exceeds budget",
        buf.undo_bytes
    );
    assert!(buf.undo_stack.len() >= MIN_GUARANTEED_UNDO_STEPS);
    // The newest steps remain undoable.
    for _ in 0..MIN_GUARANTEED_UNDO_STEPS {
        assert!(buf.undo());
    }
}

#[test]
fn mark_save_point_prevents_coalescing_across_the_barrier() {
    let mut buf = WriterDocumentBuffer::new("");
    assert!(buf.insert("a"));
    let saved_state = buf.content_state_id();
    buf.mark_save_point();
    assert!(buf.insert("b"));
    assert_ne!(buf.content_state_id(), saved_state);
    assert_eq!(buf.text().as_ref(), "ab");
    assert!(buf.undo());
    assert_eq!(buf.text().as_ref(), "a");
    assert_eq!(buf.content_state_id(), saved_state);
    assert!(buf.redo());
    assert_eq!(buf.text().as_ref(), "ab");
}

#[test]
fn paragraph_copy_cut_on_consecutive_empty_lines_preserves_lines() {
    let mut buf = WriterDocumentBuffer::new("甲\n\n乙");
    buf.move_cursor("甲\n".len(), false);
    let copied = buf.copy_selection_or_paragraph().unwrap();
    assert_eq!(copied.text, "\n");
    assert!(copied.is_whole_paragraph);
    // Cut the empty middle paragraph: the following line must survive.
    let cut = buf.cut_selection_or_paragraph().unwrap();
    assert!(cut.is_whole_paragraph);
    assert_eq!(buf.text().as_ref(), "甲\n乙");
}

/// Paragraph index of the heading line `marker` in `text`.
fn heading_para(text: &str, marker: &str) -> TreeParaIdx {
    TreeParaIdx(
        text.split('\n')
            .position(|line| line.trim_end_matches('\r') == marker)
            .expect("heading line must exist"),
    )
}

#[test]
fn move_section_swaps_sibling_sections_with_subheadings_atomically() {
    let original = "# 第一章\n本文一\n## 1-1\n本文1-1\n## 1-2\n本文1-2\n\
                        # 第二章\n本文二\n# 第三章\n本文三";
    // Middle chapter up: the whole first chapter (with its
    // sub-headings) travels with it, still intact and in order.
    let mut buf = WriterDocumentBuffer::new(original);
    let second = heading_para(original, "# 第二章");
    assert_eq!(buf.move_section(second, -1), Some(TreeParaIdx(0)));
    let moved_up = "# 第二章\n本文二\n# 第一章\n本文一\n## 1-1\n本文1-1\n\
                        ## 1-2\n本文1-2\n# 第三章\n本文三";
    assert_eq!(buf.text().as_ref(), moved_up);
    assert_metrics_match_text(&buf);
    // One undo restores the exact original; no second record exists.
    assert!(buf.undo());
    assert_eq!(buf.text().as_ref(), original);
    assert!(!buf.undo(), "chapter move must be a single Atomic edit");
    assert!(buf.redo());
    assert_eq!(buf.text().as_ref(), moved_up);

    // Middle chapter down (no trailing '\n' in the document).
    let mut buf = WriterDocumentBuffer::new(original);
    assert_eq!(buf.move_section(second, 1), Some(TreeParaIdx(8)));
    let moved_down = "# 第一章\n本文一\n## 1-1\n本文1-1\n## 1-2\n本文1-2\n\
                          # 第三章\n本文三\n# 第二章\n本文二";
    assert_eq!(buf.text().as_ref(), moved_down);
    assert!(!buf.text().as_ref().ends_with('\n'));
    assert_metrics_match_text(&buf);
    assert!(buf.undo());
    assert_eq!(buf.text().as_ref(), original);
    assert!(!buf.undo());

    // First chapter up / last chapter down are no-ops, as is a
    // non-heading paragraph.
    let mut buf = WriterDocumentBuffer::new(original);
    assert_eq!(
        buf.move_section(heading_para(original, "# 第一章"), -1),
        None
    );
    assert_eq!(
        buf.move_section(heading_para(original, "# 第三章"), 1),
        None
    );
    assert_eq!(buf.move_section(TreeParaIdx(1), -1), None);
    assert_eq!(buf.text().as_ref(), original);
    assert!(!buf.undo());

    // Sub-sections swap among themselves only.
    let mut buf = WriterDocumentBuffer::new(original);
    let sub12 = heading_para(original, "## 1-2");
    assert_eq!(buf.move_section(sub12, -1), Some(TreeParaIdx(2)));
    assert_eq!(
        buf.text().as_ref(),
        "# 第一章\n本文一\n## 1-2\n本文1-2\n## 1-1\n本文1-1\n\
             # 第二章\n本文二\n# 第三章\n本文三"
    );
    assert!(buf.undo());
    assert_eq!(buf.text().as_ref(), original);

    let mut buf = WriterDocumentBuffer::new(original);
    let sub11 = heading_para(original, "## 1-1");
    assert_eq!(buf.move_section(sub11, 1), Some(TreeParaIdx(4)));
    assert_eq!(
        buf.text().as_ref(),
        "# 第一章\n本文一\n## 1-2\n本文1-2\n## 1-1\n本文1-1\n\
             # 第二章\n本文二\n# 第三章\n本文三"
    );
    // First sub-section cannot move up past its parent heading;
    // last sub-section cannot move down past the next chapter.
    let mut buf = WriterDocumentBuffer::new(original);
    assert_eq!(buf.move_section(sub11, -1), None);
    let sub12 = heading_para(original, "## 1-2");
    assert_eq!(buf.move_section(sub12, 1), None);
    assert_eq!(buf.text().as_ref(), original);
}

#[test]
fn move_large_section_undo_redo_restores_text_without_retaining_chapters() {
    let first_body = "あ".repeat(10_000);
    let second_body = "い".repeat(10_000);
    let original = format!("# 第一章\n{first_body}\n# 第二章\n{second_body}\n");
    let swapped = format!("# 第二章\n{second_body}\n# 第一章\n{first_body}\n");

    let mut buf = WriterDocumentBuffer::new(&original);
    let second = heading_para(&original, "# 第二章");
    assert_eq!(buf.move_section(second, -1), Some(TreeParaIdx(0)));
    assert_eq!(buf.text().as_ref(), swapped);
    // The undo record is the 40-byte swap op, not two chapter copies.
    assert_eq!(buf.undo_bytes, std::mem::size_of::<SwapBlocksOp>());

    assert!(buf.undo());
    assert_eq!(buf.text().as_ref(), original);
    assert!(buf.redo());
    assert_eq!(buf.text().as_ref(), swapped);
    assert_eq!(buf.undo_bytes, std::mem::size_of::<SwapBlocksOp>());
    assert_metrics_match_text(&buf);
}

#[test]
fn move_section_down_to_last_chapter_excludes_terminal_empty_para() {
    // With a trailing '\n', the last chapter's section range
    // includes the terminal empty paragraph; the reported new
    // heading position must exclude it, pointing at the heading
    // paragraph itself.
    let original = "# 第一章\n本文一\n# 第二章\n本文二\n";
    let mut buf = WriterDocumentBuffer::new(original);
    assert_eq!(buf.move_section(TreeParaIdx(0), 1), Some(TreeParaIdx(2)));
    assert_eq!(buf.text().as_ref(), "# 第二章\n本文二\n# 第一章\n本文一\n");
    assert_eq!(
        buf.paragraph_tree().paragraph_body(TreeParaIdx(2)),
        "# 第一章"
    );
    assert_metrics_match_text(&buf);
    assert!(buf.undo());
    assert_eq!(buf.text().as_ref(), original);
    assert!(!buf.undo());

    // Moving the last chapter up reports the prev sibling's
    // heading position symmetrically.
    let mut buf = WriterDocumentBuffer::new(original);
    assert_eq!(buf.move_section(TreeParaIdx(2), -1), Some(TreeParaIdx(0)));
    assert_eq!(buf.text().as_ref(), "# 第二章\n本文二\n# 第一章\n本文一\n");
    assert!(buf.undo());
    assert_eq!(buf.text().as_ref(), original);
}

#[test]
fn move_section_preserves_trailing_newline_status_and_cursor() {
    let terminated = "# 第一章\n本文一\n# 第二章\n本文二\n# 第三章\n本文三\n";
    // Last chapter (with '\n'-terminated document) up: the trailing
    // '\n' stays at the very end, no extra empty line appears.
    let mut buf = WriterDocumentBuffer::new(terminated);
    let third = heading_para(terminated, "# 第三章");
    // Park the cursor inside the third chapter's body.
    let body_at = terminated.find("本文三").unwrap();
    buf.move_cursor(body_at, false);
    assert_eq!(buf.move_section(third, -1), Some(TreeParaIdx(2)));
    let expected = "# 第一章\n本文一\n# 第三章\n本文三\n# 第二章\n本文二\n";
    assert_eq!(buf.text().as_ref(), expected);
    assert_eq!(buf.cursor(), expected.find("本文三").unwrap());
    assert_metrics_match_text(&buf);
    assert!(buf.undo());
    assert_eq!(buf.text().as_ref(), terminated);
    assert_eq!(buf.cursor(), body_at);
    assert!(!buf.undo());

    // First chapter down onto the '\n'-terminated last chapter.
    let mut buf = WriterDocumentBuffer::new(terminated);
    assert_eq!(buf.move_section(TreeParaIdx(0), 1), Some(TreeParaIdx(2)));
    assert_eq!(
        buf.text().as_ref(),
        "# 第二章\n本文二\n# 第一章\n本文一\n# 第三章\n本文三\n"
    );
    assert!(buf.undo());
    assert_eq!(buf.text().as_ref(), terminated);

    // Without trailing '\n': moving the first chapter after the
    // unterminated last chapter keeps it on its own line and does
    // not append a trailing '\n'.
    let unterminated = "# 第一章\n本文一\n# 第二章\n本文二";
    let mut buf = WriterDocumentBuffer::new(unterminated);
    assert_eq!(buf.move_section(TreeParaIdx(0), 1), Some(TreeParaIdx(2)));
    let expected = "# 第二章\n本文二\n# 第一章\n本文一";
    assert_eq!(buf.text().as_ref(), expected);
    assert!(buf.undo());
    assert_eq!(buf.text().as_ref(), unterminated);
    assert!(!buf.undo());

    // Moving the unterminated last chapter to the front likewise.
    let mut buf = WriterDocumentBuffer::new(unterminated);
    assert_eq!(buf.move_section(TreeParaIdx(2), -1), Some(TreeParaIdx(0)));
    assert_eq!(buf.text().as_ref(), "# 第二章\n本文二\n# 第一章\n本文一");
    assert!(buf.undo());
    assert_eq!(buf.text().as_ref(), unterminated);

    // CRLF documents keep their terminators through the swap.
    let crlf = "# 一\r\n本文一\r\n# 二\r\n本文二\r\n";
    let mut buf = WriterDocumentBuffer::new(crlf);
    assert_eq!(buf.move_section(TreeParaIdx(2), -1), Some(TreeParaIdx(0)));
    assert_eq!(buf.text().as_ref(), "# 二\r\n本文二\r\n# 一\r\n本文一\r\n");
    assert!(buf.undo());
    assert_eq!(buf.text().as_ref(), crlf);
    assert_metrics_match_text(&buf);
}

#[test]
fn explicit_ruby_buffer_navigation_and_typing_respect_external_boundary_stops() {
    use crate::writer::inline_text::InlineProjectionMode;

    // Production default buffer mode is ExplicitRuby.
    let mut buf = WriterDocumentBuffer::new("前｜漢字《かんじ》後");
    assert_eq!(buf.projection_mode(), InlineProjectionMode::ExplicitRuby);

    // Switching from Plain with a mid-markup cursor to ExplicitRuby re-snaps cleanly.
    buf.set_projection_mode(InlineProjectionMode::Plain);
    buf.move_cursor(15, false); // inside reading `かんじ`
    buf.set_projection_mode(InlineProjectionMode::ExplicitRuby);
    assert_eq!(buf.cursor(), 27);

    // Leading, middle, trailing, and adjacent Ruby navigation.
    let leading = "｜漢字《かんじ》";
    buf.set_text(leading, Some(3), true);
    assert_eq!(buf.cursor(), 0);
    assert!(buf.insert("先"));
    assert_eq!(buf.text().as_ref(), "先｜漢字《かんじ》");

    let raw = "前｜漢字《かんじ》後";
    buf.set_text(raw, Some(6), true); // base_start maps to r.start (3)
    assert_eq!(buf.cursor(), 3);
    assert!(buf.insert("X"));
    assert_eq!(buf.text().as_ref(), "前X｜漢字《かんじ》後");

    // Step backward across adjacent Rubies never lands inside delimiters/readings.
    let adj = "｜漢《かん》｜字《じ》";
    buf.set_text(adj, None, true);
    let mut stops = vec![buf.cursor()];
    while buf.move_left(false) {
        stops.push(buf.cursor());
    }
    stops.reverse();
    assert_eq!(stops, vec![0, 18, 33]);

    // Typing at `raw_start` of adjacent Ruby inserts outside `｜`.
    buf.move_cursor(18, false);
    assert!(buf.insert("中"));
    assert_eq!(buf.text().as_ref(), "｜漢《かん》中｜字《じ》");

    // Partial base Backspace / Forward Delete / full-base removal.
    buf.set_text(raw, Some(27), true);
    assert!(buf.backspace());
    assert_eq!(buf.text().as_ref(), "前｜漢《かんじ》後");
    assert_eq!(buf.cursor(), 24);
    assert!(buf.backspace());
    assert_eq!(buf.text().as_ref(), "前後");
    assert_eq!(buf.cursor(), 3);

    buf.set_text(raw, Some(3), true);
    assert!(buf.delete_forward());
    assert_eq!(buf.text().as_ref(), "前｜字《かんじ》後");
    assert_eq!(buf.cursor(), 3);
    assert!(buf.delete_forward());
    assert_eq!(buf.text().as_ref(), "前後");
    assert_eq!(buf.cursor(), 3);

    // Adjacent Ruby deletion preserves neighbor intact.
    buf.set_text(adj, Some(18), true);
    buf.set_cursor_and_selection(18, Some(0));
    assert!(buf.delete_selection());
    assert_eq!(buf.text().as_ref(), "｜字《じ》");
    assert_eq!(buf.cursor(), 0);
}

#[test]
fn explicit_ruby_word_navigation_does_not_trap_behind_closing_bracket() {
    use crate::writer::inline_text::InlineProjectionMode;

    let mut buf = WriterDocumentBuffer::new("前｜漢字《かんじ》後");
    buf.set_projection_mode(InlineProjectionMode::ExplicitRuby);
    buf.move_cursor(30, false);
    assert!(buf.move_word_left(false));
    assert_eq!(buf.cursor(), 0);
    assert!(buf.move_word_right(false));
    assert_eq!(buf.cursor(), 30);

    // Mixed char classes: Hiragana / Kanji-Ruby / Hiragana.
    let mixed = "あいう｜漢字《かんじ》えお";
    buf.set_text(mixed, None, true);
    assert_eq!(buf.cursor(), mixed.len());
    assert!(buf.move_word_left(false));
    assert_eq!(buf.cursor(), 33); // just after `》`, before `えお`
    assert!(buf.move_word_left(false));
    assert_eq!(buf.cursor(), 9); // jumps across `漢字《かんじ》`, no trap behind `》`
    assert!(buf.move_word_left(false));
    assert_eq!(buf.cursor(), 0);

    assert!(buf.move_word_right(false));
    assert_eq!(buf.cursor(), 9);
    assert!(buf.move_word_right(false));
    assert_eq!(buf.cursor(), 33);
    assert!(buf.move_word_right(false));
    assert_eq!(buf.cursor(), mixed.len());
}

#[test]
fn explicit_ruby_ime_commit_partial_edits_and_context_never_corrupt_markup() {
    use crate::writer::inline_text::InlineProjectionMode;

    let raw = "前｜漢字《かんじ》後";
    let mut buf = WriterDocumentBuffer::new(raw);
    buf.set_projection_mode(InlineProjectionMode::ExplicitRuby);

    // preceding_context at raw_end returns visible base chars, never `じ》`.
    buf.move_cursor(27, false);
    assert_eq!(buf.preceding_context(2), "漢字");
    assert_eq!(buf.preceding_context(3), "前漢字");

    // Cross-paragraph preceding_context skips Ruby reading bytes cleanly.
    let multi_ctx = "｜漢字《かんじ》\n次";
    buf.set_text(multi_ctx, None, true);
    assert_eq!(buf.preceding_context(4), "漢字\n次");

    // IME commit deleting 1 char at raw_end replaces `字` inside base, NOT `》`.
    buf.set_text(raw, Some(27), true);
    assert!(buf.apply_ime_commit("語", 1));
    assert_eq!(buf.text().as_ref(), "前｜漢語《かんじ》後");

    // IME commit over partial Ruby selection `0..9` ("前漢") preserves `字`.
    buf.set_text(raw, Some(9), true);
    buf.set_cursor_and_selection(9, Some(0));
    assert!(buf.apply_ime_commit("替", 0));
    assert_eq!(buf.text().as_ref(), "替字後");
    assert_eq!(buf.cursor(), "替".len());

    // Selecting `前漢` (`0..9`): Backspace, Delete, and Insert("X") all preserve `字`.
    buf.set_text(raw, None, true);
    buf.set_cursor_and_selection(9, Some(0));
    assert!(buf.backspace());
    assert_eq!(buf.text().as_ref(), "字後");
    assert!(buf.undo());
    assert_eq!(buf.text().as_ref(), raw);
    assert_eq!(buf.selection_range(), Some((0, 9)));
    assert!(buf.redo());
    assert_eq!(buf.text().as_ref(), "字後");

    buf.set_text(raw, None, true);
    buf.set_cursor_and_selection(9, Some(0));
    assert!(buf.delete_forward());
    assert_eq!(buf.text().as_ref(), "字後");

    buf.set_text(raw, None, true);
    buf.set_cursor_and_selection(9, Some(0));
    assert!(buf.insert("X"));
    assert_eq!(buf.text().as_ref(), "X字後");
    assert_eq!(buf.cursor(), 1);
}

#[test]
fn explicit_ruby_multi_paragraph_delimiter_unwrap_and_clipboard_sanitization() {
    use crate::writer::inline_text::InlineProjectionMode;

    // Multi-paragraph selection starting mid-Ruby and ending mid-Ruby preserves both ends atomically.
    let multi = "甲｜漢字《かんじ》\n｜東京《とうきょう》乙";
    let mut buf = WriterDocumentBuffer::new(multi);
    buf.set_projection_mode(InlineProjectionMode::ExplicitRuby);
    let p0_mid = "甲｜漢".len();
    let p1_mid = "甲｜漢字《かんじ》\n｜東".len();
    buf.set_cursor_and_selection(p1_mid, Some(p0_mid));

    let copied = buf.copy_selection_or_paragraph().unwrap();
    assert_eq!(copied.text, "字\n東");
    assert!(!copied.is_whole_paragraph);

    assert!(buf.delete_selection());
    assert_eq!(buf.text().as_ref(), "甲漢京乙");
    assert!(buf.undo());
    assert_eq!(buf.text().as_ref(), multi);
    assert!(
        !buf.undo(),
        "multi-paragraph unwrap must be one atomic edit"
    );
    assert!(buf.redo());
    assert_eq!(buf.text().as_ref(), "甲漢京乙");

    // Pressing Enter or typing delimiters strictly inside base unwraps atomically.
    let raw = "前｜漢字《かんじ》後";
    for (ins, expected) in [
        ("\n", "前漢\n字後"),
        ("｜", "前漢｜字後"),
        ("《", "前漢《字後"),
        ("》", "前漢》字後"),
    ] {
        buf.set_text(raw, Some(9), true);
        assert!(buf.insert(ins));
        assert_eq!(buf.text().as_ref(), expected, "ins={ins:?}");
        assert!(buf.undo());
        assert_eq!(buf.text().as_ref(), raw, "undo ins={ins:?}");
    }

    // Clipboard preserves complete Ruby and strips broken partial delimiters.
    buf.set_text(raw, None, true);
    buf.set_cursor_and_selection(27, Some(3));
    let full = buf.copy_selection_or_paragraph().unwrap();
    assert_eq!(full.text, "｜漢字《かんじ》");

    buf.set_cursor_and_selection(30, Some(9));
    let partial = buf.copy_selection_or_paragraph().unwrap();
    assert_eq!(partial.text, "字後");

    let cut = buf.cut_selection_or_paragraph().unwrap();
    assert_eq!(cut.text, "字後");
    assert_eq!(buf.text().as_ref(), "前漢");
    assert!(buf.undo());
    assert_eq!(buf.text().as_ref(), raw);
    assert_eq!(buf.cursor(), 30);
}
