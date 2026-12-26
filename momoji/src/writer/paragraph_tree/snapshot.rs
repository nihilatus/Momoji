use super::hash::{DocHash, TreeSummary};
use super::node::write_snapshot_node;
use super::snapshot_diff::{diff_snapshots, SnapshotDiff};
use super::{truncate_title, DocumentSnapshot, SnapshotChunks};
use crate::writer::cjk_rules::TextMetrics;
use std::io;

impl DocumentSnapshot {
    pub fn byte_len(&self) -> usize {
        self.root.summary().bytes
    }

    pub fn summary(&self) -> TreeSummary {
        *self.root.summary()
    }

    pub fn doc_hash(&self) -> DocHash {
        self.root.summary().doc_hash()
    }

    /// Computes the minimal sequential byte replacements transforming
    /// this snapshot into `next`, walking only changed CoW subtrees
    /// (`Arc::ptr_eq` pruning). Returns [`SnapshotDiff::TooLarge`]
    /// when the visited-node or inserted-byte budgets are exceeded —
    /// callers must fall back to a full compaction write in that case.
    pub(crate) fn diff_to(
        &self,
        next: &DocumentSnapshot,
        max_inserted_bytes: usize,
    ) -> SnapshotDiff {
        diff_snapshots(&self.root, &next.root, max_inserted_bytes)
    }

    pub fn text_metrics(&self) -> TextMetrics {
        let s = self.root.summary();
        TextMetrics {
            utf8_bytes: s.bytes,
            grapheme_count: s.grapheme_count,
            visible_grapheme_count: s.visible_grapheme_count,
            genko_cells: s.genko_cells,
            genko_lines: s.genko_lines,
        }
    }

    pub fn write_to<W: io::Write>(&self, writer: &mut W) -> io::Result<()> {
        write_snapshot_node(&self.root, writer)
    }

    pub fn chunks(&self) -> SnapshotChunks<'_> {
        SnapshotChunks {
            stack: vec![&self.root],
        }
    }

    pub fn first_title_preview(&self, file_name: &str) -> String {
        // Scan only leading paragraphs until the first non-blank title line.
        for chunk in self.chunks() {
            for line in chunk.lines() {
                let candidate = line.trim_start_matches(['#', ' ', '\t', '\u{3000}']).trim();
                if !candidate.is_empty() {
                    let stripped = crate::writer::inline_text::strip_ruby_markup(
                        candidate,
                        crate::writer::inline_text::InlineProjectionMode::ExplicitRuby,
                    );
                    let cleaned = stripped.trim();
                    if !cleaned.is_empty() {
                        return truncate_title(cleaned);
                    }
                }
            }
        }
        let base = file_name
            .strip_suffix(".md")
            .or_else(|| file_name.strip_suffix(".txt"))
            .unwrap_or(file_name);
        truncate_title(base)
    }
}
