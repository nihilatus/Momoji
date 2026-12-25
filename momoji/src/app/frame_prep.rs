use super::{PaneId, Workspace, WorkspaceMode, WriterApp};
use crate::ime::ImeRenderState;
use crate::kernel::{RectF, TextMeasurer};
use crate::ui::{DiffRenderContext, STATUS_BAR_HEIGHT};
use crate::writer::{
    prepare_visible_window, BodyInsets, InlineClauseSpan, InlineOverlayInput, PaneLayoutCache,
    PhantomDeletionGap, PreparedWindow, WindowPrepInput, WriterDocumentBuffer, WriterTypography,
    WriterViewport,
};

pub(super) struct PanePrepRequest<'a> {
    pub body_rect: RectF,
    pub typography: WriterTypography,
    pub buf: &'a WriterDocumentBuffer,
    pub ime: &'a ImeRenderState,
    pub phantom_gap: Option<&'a PhantomDeletionGap>,
}

pub(super) fn single_pane_body_rect(logical_w: usize, logical_h: usize) -> RectF {
    RectF::new(
        0.0,
        0.0,
        logical_w as f32,
        logical_h as f32 - STATUS_BAR_HEIGHT,
    )
}

fn fill_inline_clause_spans(ime: &ImeRenderState, out: &mut Vec<InlineClauseSpan>) {
    out.clear();
    out.extend(ime.clause_spans.iter().map(|span| InlineClauseSpan {
        start_byte: span.start_byte,
        end_byte: span.end_byte,
        is_focused: span.is_focused,
    }));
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
    let mut clause_spans = Vec::new();
    let inline = if req.ime.is_composing() {
        fill_inline_clause_spans(req.ime, &mut clause_spans);
        Some(InlineOverlayInput {
            text: &req.ime.inline_text,
            cursor_byte: req.ime.inline_cursor_byte,
            clause_spans: clause_spans.as_slice(),
        })
    } else {
        None
    };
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

/// Builds the optional split-diff context by borrowing only `&Workspace` so
/// `app/display.rs` can simultaneously borrow the canvas and font engine.
/// Callers must call `ensure_diff_cache()` before invoking this helper.
pub(super) fn build_pane_diff_context(
    workspace: &Workspace,
    pane_id: PaneId,
) -> Option<DiffRenderContext<'_>> {
    let WorkspaceMode::Split { diff: Some(state) } = &workspace.mode else {
        return None;
    };
    let (from_left, other_doc_id) = if pane_id == PaneId::Secondary {
        (true, workspace.panes[PaneId::Primary.index()].document_id)
    } else {
        (
            false,
            workspace.panes[PaneId::Secondary.index()].document_id,
        )
    };
    let other_idx = workspace.document_index(other_doc_id)?;
    Some(DiffRenderContext {
        hunks: &state.cache.hunks,
        from_left,
        other_tree: workspace.documents[other_idx].buffer.paragraph_tree(),
        inline_cache: Some(&state.cache.inline_cache),
    })
}

impl WriterApp {
    pub(super) fn writer_typography(&self) -> WriterTypography {
        WriterTypography {
            direction: self.config().direction,
            family: self.config().font_family,
            font_size_px: self.config().font_size_px as f32,
            weight_level: self.config().font_weight,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ime::{controller::InlineClauseSpan as ImeClauseSpan, ImePhase};

    #[test]
    fn single_pane_body_rect_subtracts_status_bar() {
        let rect = single_pane_body_rect(1448, 1072);
        assert_eq!(rect.left, 0.0);
        assert_eq!(rect.top, 0.0);
        assert_eq!(rect.right, 1448.0);
        assert_eq!(rect.bottom, 1072.0 - STATUS_BAR_HEIGHT);
    }

    #[test]
    fn fill_inline_clause_spans_preserves_offsets_and_focus() {
        let ime = ImeRenderState {
            phase: ImePhase::InlineConvert,
            inline_text: "変換かな".into(),
            inline_cursor_byte: 6,
            clause_spans: vec![
                ImeClauseSpan {
                    start_byte: 0,
                    end_byte: 6,
                    is_focused: true,
                },
                ImeClauseSpan {
                    start_byte: 6,
                    end_byte: 12,
                    is_focused: false,
                },
            ],
            active_candidates: Vec::new(),
            selected_candidate_index: 0,
        };
        let mut out = Vec::new();
        fill_inline_clause_spans(&ime, &mut out);
        assert_eq!(
            out,
            vec![
                InlineClauseSpan {
                    start_byte: 0,
                    end_byte: 6,
                    is_focused: true,
                },
                InlineClauseSpan {
                    start_byte: 6,
                    end_byte: 12,
                    is_focused: false,
                },
            ]
        );
    }
}
