//! Per-paragraph inline-annotation projection layer (strict explicit-only Ruby).
//!
//! # Status: Branch-by-Abstraction Staging (Phase 1)
//! Production default [`project_paragraph`] and [`WriterDocumentBuffer`]'s
//! default projection mode remain [`InlineProjectionMode::Plain`] in Phase 1
//! (layout geometry and side-annotation rendering activate in Phase 3).
//! [`InlineProjectionMode::ExplicitRuby`] implements the strict explicit-only
//! Ruby codec (`｜base《reading》`), external boundary caret stops, rewrite-based
//! edit planning ([`PlannedParagraphEdit`]), clipboard sanitization, and
//! lookup-target extraction, exercised exhaustively in unit tests.
//!
//! # Architecture Red Lines
//! - `DocHash`, `byte_len`, and `\n` paragraph splitting MUST always operate on
//!   normalized raw manuscript bytes and MUST NEVER pass through this module.
//! - `.index.tsv` (`# momoji-draft-index-v1`) stays unchanged at `v1` until
//!   Phase 3 enables Ruby in production and alters visible grapheme or
//!   genkō-yōshi cell counts (then bump to `v2`).
//! - [`project_paragraph`] and [`InlineProjectionMode::Plain`] always emit
//!   [`InlineRun::Plain`], keeping character counts, genkō grids, line
//!   breaking, and golden frames 100% bit-identical to pre-Ruby behavior.

mod codec;
mod edit;
mod model;
#[cfg(test)]
mod tests;

pub use codec::{format_ruby_span, sanitize_clipboard_slice, strip_ruby_markup};
pub(crate) use edit::{
    classify_cluster, unwrap_left_boundary, unwrap_right_boundary, WordCharClass,
};
pub use edit::{
    extract_lookup_target, plan_backspace, plan_deletion, plan_forward_delete, plan_insert,
    plan_replacement, LookupTarget, PlannedParagraphEdit,
};
pub use model::{
    InlineRun, ProjectedParagraph, VisibleCluster, VisibleSegment, VisibleSegmentsIter,
};

use model::RunStorage;

/// Controls how inline syntax inside a single paragraph body is projected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InlineProjectionMode {
    /// Treats all raw manuscript bytes as literal plain text (Phase 1 production default).
    #[default]
    Plain,
    /// Parses strict explicit-only Ruby spans (`｜base《reading》`).
    ExplicitRuby,
}

/// Projects a single paragraph body using the default [`InlineProjectionMode::Plain`].
pub fn project_paragraph(para_body: &str) -> ProjectedParagraph<'_> {
    project_paragraph_with_mode(para_body, InlineProjectionMode::Plain)
}

/// Projects a single paragraph body under an explicit [`InlineProjectionMode`].
pub fn project_paragraph_with_mode(
    para_body: &str,
    mode: InlineProjectionMode,
) -> ProjectedParagraph<'_> {
    let storage = match mode {
        InlineProjectionMode::Plain => {
            if para_body.is_empty() {
                RunStorage::Empty
            } else {
                RunStorage::Single(InlineRun::Plain {
                    raw_range: 0..para_body.len(),
                })
            }
        }
        InlineProjectionMode::ExplicitRuby => codec::parse_explicit_ruby(para_body),
    };
    ProjectedParagraph::from_storage(para_body, mode, storage)
}
