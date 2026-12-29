//! Copy-on-write packed-leaf B-tree over `\n`-separated paragraphs.
//!
//! The tree splits paragraphs only at `\n` (`nl_len` 0/1/2 for final/`\n`/`\r\n`),
//! so no grapheme cluster ever spans a leaf boundary (UAX #29 GB3/GB4/GB5) and
//! per-paragraph [`crate::writer::cjk_rules::measure_single_paragraph`] metrics
//! sum exactly to [`crate::writer::cjk_rules::measure_text`] of the full text.
//! Leaves pack many paragraphs into one contiguous `String`; updates path-copy
//! only the spine from the root to affected leaves, making snapshots O(1).
//!
//! `DocHash`, `byte_len`, `content_hash`, `doc_hash_hi`, and `\n` splitting
//! operate strictly on normalized raw bytes and never pass through `inline_text`.

mod hash;
mod node;
mod snapshot;
mod snapshot_diff;
pub(crate) mod stream;
mod tree;

#[cfg(test)]
mod tests;

use hash::{fnv1a64, fnv1a64_hi, make_meta, para_hash_monoid, HashMonoid};
pub use hash::{DocHash, ParaMeta, TreeSummary};
use node::{
    build_root, collect_headings, find_para_idx_at, find_para_meta, leaf_containing, pack_paras,
    rebuild_node_metrics, replace_in_node, split_span, summary_range_collect,
    tree_is_char_boundary, LeafNode, TreeNode,
};
pub(crate) use snapshot_diff::{ByteReplaceOp, SnapshotDiff};
pub(crate) use stream::{hash_normalized_reader, stream_normalized_paragraphs};

#[cfg(test)]
use crate::writer::cjk_rules::detect_heading_level;
use crate::writer::cjk_rules::{truncate_graphemes_with_ellipsis, TextMetricsConfig};
use crate::writer::inline_text::InlineProjectionMode;
use std::io;
use std::sync::Arc;

pub(crate) use node::{LEAF_MAX_BYTES, LEAF_MAX_PARAS};

const TITLE_MAX_CHARS: usize = 15;
/// Outline entry titles keep up to this many characters before the
/// ellipsis truncation; the panel renderer additionally clips by
/// measured pixel width, so wide screens show long chapter titles
/// in full instead of the 15-char draft-preview limit.
pub(crate) const OUTLINE_TITLE_MAX_CHARS: usize = 64;

/// Paragraph index in `ParagraphTree` coordinate space (`\n`-only splitting).
/// Distinct from [`crate::writer::LayoutParaIdx`] (which also splits at lone `\r`)
/// so mixing the two coordinate spaces fails at compile time.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct TreeParaIdx(pub usize);

impl TreeParaIdx {
    #[inline]
    pub const fn get(self) -> usize {
        self.0
    }

    #[inline]
    pub const fn checked_add(self, rhs: usize) -> Option<Self> {
        match self.0.checked_add(rhs) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }

    #[inline]
    pub const fn checked_sub(self, rhs: usize) -> Option<Self> {
        match self.0.checked_sub(rhs) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }

    #[inline]
    pub const fn saturating_add(self, rhs: usize) -> Self {
        Self(self.0.saturating_add(rhs))
    }

    #[inline]
    pub const fn saturating_sub(self, rhs: usize) -> Self {
        Self(self.0.saturating_sub(rhs))
    }

    #[inline]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }

    #[inline]
    pub const fn prev(self) -> Option<Self> {
        match self.0.checked_sub(1) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }

    #[inline]
    pub const fn offset_from(self, base: Self) -> Option<usize> {
        self.0.checked_sub(base.0)
    }
}

impl std::fmt::Display for TreeParaIdx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// One Markdown heading of the document, as collected by
/// [`ParagraphTree::collect_outline`] (Phase 4B outline mode).
///
/// `para_idx` indexes the `\n`-separated paragraphs of the
/// [`ParagraphTree`] only; callers bridging into layout caches must go
/// through `start_byte` (the paragraph's byte offset), never through
/// `para_idx`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineEntry {
    /// Paragraph index (`ParagraphTree` space) of the heading paragraph.
    pub para_idx: TreeParaIdx,
    /// Byte offset of the heading paragraph start.
    pub start_byte: usize,
    /// Heading level (`1..=6`) per [`crate::writer::cjk_rules::detect_heading_level`].
    pub level: u8,
    /// Heading text with the leading `#` run and following blanks
    /// removed, truncated; empty for a bare `#` heading (display layers apply
    /// `locale::active::UNTITLED_HEADING`).
    pub title: String,
    /// Exclusive paragraph index where this section ends: the next
    /// heading whose level is `<= level`, or the paragraph count.
    /// The whole section (including sub-headings) is
    /// `para_idx..section_end_para`.
    pub section_end_para: TreeParaIdx,
    /// Visible grapheme count of the whole section.
    pub section_chars: usize,
    /// Genkō-yōshi cells of the whole section.
    pub section_genko_cells: usize,
}

pub(super) fn outline_title(body: &str, level: u8, mode: InlineProjectionMode) -> String {
    // The leading '#' run is `level` ASCII bytes.
    let rest = &body[level as usize..];
    let stripped = crate::writer::inline_text::strip_ruby_markup(rest, mode);
    let title = stripped
        .trim_start_matches([' ', '\t', '\u{3000}'])
        .trim_end();
    if title.is_empty() {
        String::new()
    } else {
        truncate_title_to(title, OUTLINE_TITLE_MAX_CHARS)
    }
}

#[derive(Debug, Clone)]
pub struct ParagraphTree {
    root: Arc<TreeNode>,
    metrics_config: TextMetricsConfig,
}

/// O(1) copy-on-write snapshot sharing the tree's nodes.
#[derive(Debug, Clone)]
pub struct DocumentSnapshot {
    root: Arc<TreeNode>,
    metrics_config: TextMetricsConfig,
}

fn truncate_title(s: &str) -> String {
    truncate_title_to(s, TITLE_MAX_CHARS)
}

fn truncate_title_to(s: &str, max_chars: usize) -> String {
    truncate_graphemes_with_ellipsis(s, max_chars)
}

pub struct SnapshotChunks<'a> {
    stack: Vec<&'a TreeNode>,
}

impl<'a> Iterator for SnapshotChunks<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(node) = self.stack.pop() {
            match node {
                TreeNode::Leaf(leaf) => return Some(&leaf.text),
                TreeNode::Internal(internal) => {
                    for child in internal.children.iter().rev() {
                        self.stack.push(child);
                    }
                }
            }
        }
        None
    }
}
