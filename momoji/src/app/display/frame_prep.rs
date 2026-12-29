use crate::app::{PaneId, Workspace, WriterApp};
use crate::kernel::{ImeRenderState, RectF, TextMeasurer};
use crate::ui::{ParaDiffMark, PreparedDiffMarks, STATUS_BAR_HEIGHT};
use crate::writer::{
    diff_hunk_index_at, diff_projected_paragraph_inline_with_stats, map_para_across_diff,
    prepare_visible_window, project_paragraph_with_mode, virtual_para_start_unit, BodyInsets,
    DiffHunk, DiffKind, InlineDiffCache, InlineDiffKey, InlineOverlayInput, PaneLayoutCache,
    ParaMeta, ParagraphTree, PhantomDeletionGap, PreparedWindow, WindowPrepInput,
    WriterDocumentBuffer, WriterTypography, WriterViewport, DEFAULT_RUBY_SCALE_PERMILLE,
};
use std::ops::Range;

pub(super) struct PanePrepRequest<'a> {
    pub body_rect: RectF,
    pub typography: WriterTypography,
    pub buf: &'a WriterDocumentBuffer,
    pub ime: &'a ImeRenderState,
    pub phantom_gap: Option<&'a PhantomDeletionGap>,
}

struct DiffPrepContext<'a> {
    hunks: &'a [DiffHunk],
    from_left: bool,
    other_tree: &'a ParagraphTree,
    /// Tier-2 inline-diff memo shared by both panes; `None` recomputes
    /// `diff_projected_paragraph_inline_with_stats` directly.
    inline_cache: Option<&'a mut InlineDiffCache>,
}

pub(super) fn single_pane_body_rect(logical_w: usize, logical_h: usize) -> RectF {
    RectF::new(
        0.0,
        0.0,
        logical_w as f32,
        logical_h as f32 - STATUS_BAR_HEIGHT,
    )
}

fn inline_diff_key(left: &ParaMeta, right: &ParaMeta) -> InlineDiffKey {
    (
        left.content_hash,
        left.doc_hash_hi,
        left.byte_len.saturating_sub(left.nl_len as u32),
        right.content_hash,
        right.doc_hash_hi,
        right.byte_len.saturating_sub(right.nl_len as u32),
    )
}

fn compute_para_diff_mark(
    buf: &WriterDocumentBuffer,
    diff: &mut DiffPrepContext<'_>,
    layout_para_start_byte: usize,
    layout_body_len: usize,
    include_inline: bool,
) -> Option<ParaDiffMark> {
    let tree = buf.paragraph_tree();
    if tree.para_count() == 0 {
        return None;
    }
    // Byte-offset bridge: layout paragraphs (\r-aware) must never be
    // equated with ParagraphTree paragraphs (\n-only).
    let tree_para = tree.para_idx_at_byte(layout_para_start_byte.min(tree.byte_len()));
    let hunk_idx = diff_hunk_index_at(diff.hunks, diff.from_left, tree_para)?;
    let hunk = &diff.hunks[hunk_idx];
    if hunk.kind == DiffKind::Equal {
        return None;
    }
    let mut inline_ranges: Vec<Range<usize>> = Vec::new();
    if include_inline && hunk.kind == DiffKind::Modified {
        let (tree_start, this_meta) = tree.paragraph_meta(tree_para);
        let rel_start = layout_para_start_byte.saturating_sub(tree_start);
        let rel_end = rel_start.saturating_add(layout_body_len);
        let other_para = map_para_across_diff(diff.hunks, diff.from_left, tree_para);
        if other_para.get() < diff.other_tree.para_count() {
            let (_, other_meta) = diff.other_tree.paragraph_meta(other_para);
            // Canonical (baseline, current) order regardless of which
            // pane is rendering, so both panes share cache entries.
            let (left_tree, left_para, left_meta, right_tree, right_para, right_meta) =
                if diff.from_left {
                    (
                        tree,
                        tree_para,
                        &this_meta,
                        diff.other_tree,
                        other_para,
                        &other_meta,
                    )
                } else {
                    (
                        diff.other_tree,
                        other_para,
                        &other_meta,
                        tree,
                        tree_para,
                        &this_meta,
                    )
                };
            // The compute closure fetches paragraph bodies lazily, so a
            // cache hit skips both B-tree body lookups as well as the LCS.
            let mode = buf.projection_mode();
            let compute = || {
                let left = project_paragraph_with_mode(left_tree.paragraph_body(left_para), mode);
                let right =
                    project_paragraph_with_mode(right_tree.paragraph_body(right_para), mode);
                diff_projected_paragraph_inline_with_stats(&left, &right)
            };
            let (left_ranges, right_ranges) = match diff.inline_cache.as_deref_mut() {
                Some(cache) => {
                    cache.get_or_compute_with_stats(inline_diff_key(left_meta, right_meta), || {
                        let (ranges, stats) = compute();
                        (ranges, Some(stats))
                    })
                }
                None => compute().0,
            };
            let ranges = if diff.from_left {
                &left_ranges
            } else {
                &right_ranges
            };
            for range in ranges {
                let start = range.start.max(rel_start);
                let end = range.end.min(rel_end);
                if start < end {
                    inline_ranges.push((start - rel_start)..(end - rel_start));
                }
            }
        }
    }
    Some(ParaDiffMark {
        kind: hunk.kind,
        inline_ranges,
    })
}

fn prepare_window_diff_marks(
    buf: &WriterDocumentBuffer,
    cache: &PaneLayoutCache,
    window: &PreparedWindow,
    diff: &mut DiffPrepContext<'_>,
) -> PreparedDiffMarks {
    let overlay = window.overlay.as_ref();
    let end_unit = *window.visible_units.end();
    let mut marks = Vec::new();
    let mut para_idx = window.first_para_idx;
    while para_idx.get() < cache.total_paras() {
        let para_start_unit = virtual_para_start_unit(cache, overlay, para_idx);
        if para_start_unit > end_unit {
            break;
        }
        let info = cache.paragraph_info(para_idx).unwrap();
        // Transient overlay patches paint only their side bar (no inline diff
        // ranges), matching `ui::writer_view::for_each_visible_para`.
        let include_inline = overlay.and_then(|o| o.patch_for_para(para_idx)).is_none();
        let body_len = info.para_body_end_byte.saturating_sub(info.para_start_byte);
        marks.push(compute_para_diff_mark(
            buf,
            diff,
            info.para_start_byte,
            body_len,
            include_inline,
        ));
        para_idx = para_idx.next();
    }
    PreparedDiffMarks::new(window.first_para_idx, marks)
}

/// Converts `ImeRenderState` into neutral `writer/viewport` overlay input and
/// converges `viewport` + `cache` into a read-only `PreparedWindow`, returning
/// the prep duration in microseconds when perf debugging is enabled.
pub(super) fn prepare_pane_window<M: TextMeasurer + ?Sized>(
    viewport: &mut WriterViewport,
    cache: &mut PaneLayoutCache,
    measurer: &mut M,
    req: &PanePrepRequest<'_>,
) -> (PreparedWindow, u64) {
    let t0 = crate::sys_util::perf_debug_enabled().then(std::time::Instant::now);
    let inline = req.ime.is_composing().then_some(InlineOverlayInput {
        text: &req.ime.inline_text,
        cursor_byte: req.ime.inline_cursor_byte,
        clause_spans: req.ime.clause_spans.as_slice(),
    });
    let window = prepare_visible_window(
        viewport,
        cache,
        measurer,
        &WindowPrepInput {
            body_rect: req.body_rect,
            insets: BodyInsets::DEFAULT,
            typography: req.typography,
            buf: req.buf,
            inline,
            phantom_gap: req.phantom_gap,
        },
    );
    let prep_us = t0
        .map(|t| crate::sys_util::duration_us(t.elapsed()))
        .unwrap_or(0);
    (window, prep_us)
}

/// Precomputes read-only diff marks for `window` via disjoint borrows on
/// `workspace` (including Tier-2 inline diffs through `&mut InlineDiffCache`),
/// returning the owned marks and prep duration in microseconds when perf
/// debugging is enabled. Callers must call `ensure_diff_cache()` first.
pub(super) fn prepare_pane_diff_marks(
    workspace: &mut Workspace,
    pane_id: PaneId,
    window: &PreparedWindow,
) -> (Option<PreparedDiffMarks>, u64) {
    let Some(parts) = workspace.split_diff_prep_parts_mut(pane_id) else {
        return (None, 0);
    };
    let t0 = crate::sys_util::perf_debug_enabled().then(std::time::Instant::now);
    let mut diff = DiffPrepContext {
        hunks: parts.hunks,
        from_left: parts.from_left,
        other_tree: parts.other_tree,
        inline_cache: Some(parts.inline_cache),
    };
    let marks = prepare_window_diff_marks(parts.this_buf, parts.cache, window, &mut diff);
    let diff_us = t0
        .map(|t| crate::sys_util::duration_us(t.elapsed()))
        .unwrap_or(0);
    (Some(marks), diff_us)
}

impl WriterApp {
    pub(in crate::app) fn writer_typography(&self) -> WriterTypography {
        WriterTypography {
            direction: self.config().direction,
            family: self.config().font_family,
            font_size_px: self.config().font_size_px as f32,
            weight_level: self.config().font_weight,
            ruby_scale_permille: DEFAULT_RUBY_SCALE_PERMILLE,
            profile: self.typeset_profile,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::{ImePhase, WriterFontFamily, WritingDirection};
    use crate::render::SwashFontEngine;
    use crate::writer::{diff_paragraph_trees, LayoutParaIdx};

    #[test]
    fn single_pane_body_rect_subtracts_status_bar() {
        let rect = single_pane_body_rect(1448, 1072);
        assert_eq!(rect.left, 0.0);
        assert_eq!(rect.top, 0.0);
        assert_eq!(rect.right, 1448.0);
        assert_eq!(rect.bottom, 1072.0 - STATUS_BAR_HEIGHT);
    }

    #[test]
    fn long_paragraph_diff_marks_track_edits_and_survive_cache_clear() {
        // Two long paragraphs differing only in the first and last
        // characters, separated by 700 identical Japanese clusters.
        let middle = "あ".repeat(700);
        let left_text = format!("x{middle}x");
        let right_text = format!("y{middle}y");
        let tail = 1 + middle.len();
        let left_tree = ParagraphTree::from_str(&left_text);
        let right_tree = ParagraphTree::from_str(&right_text);
        let hunks = diff_paragraph_trees(&left_tree, &right_tree);
        let right_buf = WriterDocumentBuffer::new(&right_text);
        let mut cache = InlineDiffCache::new();
        let mut ctx = DiffPrepContext {
            hunks: &hunks,
            from_left: false,
            other_tree: &left_tree,
            inline_cache: Some(&mut cache),
        };

        let mark = compute_para_diff_mark(&right_buf, &mut ctx, 0, right_text.len(), true)
            .expect("modified paragraph must carry a diff mark");
        assert_eq!(mark.kind, DiffKind::Modified);
        assert_eq!(mark.inline_ranges, vec![0..1, tail..tail + 1]);
        assert_eq!(ctx.inline_cache.as_deref().unwrap().len(), 1);

        // A second frame hits the cache and returns identical marks.
        let mark_hit = compute_para_diff_mark(&right_buf, &mut ctx, 0, right_text.len(), true)
            .expect("modified paragraph must carry a diff mark");
        assert_eq!(mark_hit.inline_ranges, mark.inline_ranges);
        assert_eq!(ctx.inline_cache.as_deref().unwrap().len(), 1);

        // Editing the first character to match the baseline must drop the
        // head range on the next frame (hash-keyed invalidation), leaving
        // only the tail difference.
        let right_text2 = format!("x{middle}y");
        let right_tree2 = ParagraphTree::from_str(&right_text2);
        let hunks2 = diff_paragraph_trees(&left_tree, &right_tree2);
        let right_buf2 = WriterDocumentBuffer::new(&right_text2);
        let mut ctx2 = DiffPrepContext {
            hunks: &hunks2,
            from_left: false,
            other_tree: &left_tree,
            inline_cache: Some(&mut cache),
        };
        let mark2 = compute_para_diff_mark(&right_buf2, &mut ctx2, 0, right_text2.len(), true)
            .expect("modified paragraph must carry a diff mark");
        assert_eq!(mark2.inline_ranges, vec![tail..tail + 1]);

        // Toggling diff comparison off/on is modelled by clearing the
        // cache; recomputation reproduces the identical marks, as does
        // rendering without a cache at all.
        cache.clear();
        assert!(cache.is_empty());
        let mut ctx3 = DiffPrepContext {
            hunks: &hunks2,
            from_left: false,
            other_tree: &left_tree,
            inline_cache: Some(&mut cache),
        };
        let mark3 = compute_para_diff_mark(&right_buf2, &mut ctx3, 0, right_text2.len(), true)
            .expect("modified paragraph must carry a diff mark");
        assert_eq!(mark3.inline_ranges, mark2.inline_ranges);

        let mut ctx_none = DiffPrepContext {
            hunks: &hunks2,
            from_left: false,
            other_tree: &left_tree,
            inline_cache: None,
        };
        let mark4 = compute_para_diff_mark(&right_buf2, &mut ctx_none, 0, right_text2.len(), true)
            .expect("modified paragraph must carry a diff mark");
        assert_eq!(mark4.inline_ranges, mark2.inline_ranges);
    }

    #[test]
    fn prepare_window_diff_marks_preserves_include_inline_and_clips_lone_cr() {
        let left_text = "共通\n前A\r変更前の文です\n間隔\n末尾";
        let right_text = "共通\n後A\r変更後の文です\n間隔\n新行\n末尾";
        let left_tree = ParagraphTree::from_str(left_text);
        let right_tree = ParagraphTree::from_str(right_text);
        let hunks = diff_paragraph_trees(&left_tree, &right_tree);

        let mut buf = WriterDocumentBuffer::new(right_text);
        buf.move_cursor("共通\n後".len(), false);
        let ime = ImeRenderState {
            phase: ImePhase::InlineConvert,
            inline_text: "かな".into(),
            inline_cursor_byte: "かな".len(),
            clause_spans: Vec::new(),
            active_candidates: Vec::new(),
            selected_candidate_index: 0,
        };
        let mut viewport = WriterViewport::default();
        let mut layout_cache = PaneLayoutCache::new();
        let mut fonts = SwashFontEngine::empty();
        let (window, _) = prepare_pane_window(
            &mut viewport,
            &mut layout_cache,
            &mut fonts,
            &PanePrepRequest {
                body_rect: RectF::new(0.0, 0.0, 800.0, 600.0 - STATUS_BAR_HEIGHT),
                typography: WriterTypography::new(
                    WritingDirection::VerticalRl,
                    WriterFontFamily::Mincho,
                    44.0,
                    0,
                ),
                buf: &buf,
                ime: &ime,
                phantom_gap: None,
            },
        );
        let mut inline_cache = InlineDiffCache::new();
        let mut diff = DiffPrepContext {
            hunks: &hunks,
            from_left: false,
            other_tree: &left_tree,
            inline_cache: Some(&mut inline_cache),
        };
        let marks = prepare_window_diff_marks(&buf, &layout_cache, &window, &mut diff);

        // Layout para 0: `共通` (Equal) -> None.
        assert_eq!(marks.mark_for_para(LayoutParaIdx(0)), None);
        // Layout para 1: `後A` has the IME overlay patch -> include_inline = false.
        let patched = marks
            .mark_for_para(LayoutParaIdx(1))
            .expect("patched modified para must keep side bar mark");
        assert_eq!(patched.kind, DiffKind::Modified);
        assert!(patched.inline_ranges.is_empty());
        // Layout para 2: `変更後の文です` (second half of lone-\r Modified para) -> clipped range.
        let clipped = marks
            .mark_for_para(LayoutParaIdx(2))
            .expect("lone-CR modified tail must carry clipped inline range");
        assert_eq!(clipped.kind, DiffKind::Modified);
        assert_eq!(clipped.inline_ranges, vec!["変更".len().."変更後".len()]);
        // Layout para 3: `間隔` (Equal anchor) -> None.
        assert_eq!(marks.mark_for_para(LayoutParaIdx(3)), None);
        // Layout para 4: `新行` (Inserted) -> side bar only.
        let inserted = marks
            .mark_for_para(LayoutParaIdx(4))
            .expect("inserted para must carry mark");
        assert_eq!(inserted.kind, DiffKind::Inserted);
        assert!(inserted.inline_ranges.is_empty());
        // Layout para 5: `末尾` (Equal) -> None.
        assert_eq!(marks.mark_for_para(LayoutParaIdx(5)), None);
        assert_eq!(inline_cache.len(), 1);
    }

    #[test]
    fn compute_para_diff_mark_respects_buffer_projection_mode() {
        let left_text = "甲｜乙《丙》";
        let right_text = "甲｜乙《丁》";
        let left_tree = ParagraphTree::from_str(left_text);
        let right_tree = ParagraphTree::from_str(right_text);
        let hunks = diff_paragraph_trees(&left_tree, &right_tree);

        // In Plain mode (TYPESET_PROFILE_ZH_TW), only the differing reading glyph inside 《...》 is marked.
        let right_buf_plain = WriterDocumentBuffer::new_with_profile(
            right_text,
            crate::writer::TYPESET_PROFILE_ZH_TW,
        );
        let mut cache_plain = InlineDiffCache::new();
        let mut ctx_plain = DiffPrepContext {
            hunks: &hunks,
            from_left: false,
            other_tree: &left_tree,
            inline_cache: Some(&mut cache_plain),
        };
        let mark_plain =
            compute_para_diff_mark(&right_buf_plain, &mut ctx_plain, 0, right_text.len(), true)
                .expect("modified paragraph must carry a diff mark");
        assert_eq!(
            mark_plain.inline_ranges,
            vec!["甲｜乙《".len().."甲｜乙《丁".len()]
        );

        // In ExplicitRuby mode (TYPESET_PROFILE_JA), the differing Ruby reading highlights its base range `乙`.
        let right_buf_ruby =
            WriterDocumentBuffer::new_with_profile(right_text, crate::writer::TYPESET_PROFILE_JA);
        let mut cache_ruby = InlineDiffCache::new();
        let mut ctx_ruby = DiffPrepContext {
            hunks: &hunks,
            from_left: false,
            other_tree: &left_tree,
            inline_cache: Some(&mut cache_ruby),
        };
        let mark_ruby =
            compute_para_diff_mark(&right_buf_ruby, &mut ctx_ruby, 0, right_text.len(), true)
                .expect("modified paragraph must carry a diff mark");
        assert_eq!(mark_ruby.inline_ranges, vec!["甲｜".len().."甲｜乙".len()]);
    }
}
