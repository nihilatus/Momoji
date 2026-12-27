//! Per-paragraph inline-annotation projection layer (strict explicit-only Ruby).
//!
//! # Status: Production Active (`ExplicitRuby`)
//! Production default [`project_paragraph`] and [`WriterDocumentBuffer`]'s
//! default projection mode use [`InlineProjectionMode::ExplicitRuby`] with
//! zero-reflow overlay Ruby layout (`layout/annotation.rs`) and rendering.
//! [`InlineProjectionMode::Plain`] remains available explicitly for opt-out
//! and unit tests.
//!
//! # Architecture Red Lines
//! - `DocHash`, `byte_len`, and `\n` paragraph splitting MUST always operate on
//!   normalized raw manuscript bytes and MUST NEVER pass through this module.
//! - `.index.tsv` uses `# momoji-draft-index-v2` so cached draft summaries
//!   measure visible grapheme and genkō-yōshi cell counts with Ruby stripped.
//! - Fast-path plain paragraphs (no `｜`/`《`) still borrow zero-copy with
//!   zero heap allocation.

mod codec;
mod edit;
mod model;
#[cfg(test)]
mod tests;

pub(crate) use codec::{contains_ruby_forbidden_char, RubySkipTracker};
pub use codec::{format_ruby_span, sanitize_clipboard_slice, strip_ruby_markup};
pub(crate) use edit::{
    classify_cluster, is_plain_cluster, unwrap_left_boundary, unwrap_right_boundary, WordCharClass,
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
    /// Treats all raw manuscript bytes as literal plain text (explicit opt-out).
    Plain,
    /// Parses strict explicit-only Ruby spans (`｜base《reading》`) (production default).
    #[default]
    ExplicitRuby,
}

/// Projects a single paragraph body using the production default
/// [`InlineProjectionMode::ExplicitRuby`].
pub fn project_paragraph(para_body: &str) -> ProjectedParagraph<'_> {
    project_paragraph_with_mode(para_body, InlineProjectionMode::ExplicitRuby)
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
