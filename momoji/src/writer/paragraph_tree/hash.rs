use super::node::TreeNode;
use crate::writer::cjk_rules::{
    detect_heading_level, measure_single_paragraph_with_config, TextMetricsConfig,
};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParaMeta {
    pub byte_len: u32,
    pub nl_len: u8,
    pub heading_level: u8,
    pub grapheme_count: u32,
    pub visible_grapheme_count: u32,
    pub genko_cells: u32,
    pub genko_lines: u32,
    pub content_hash: u64,
    pub doc_hash_hi: u64,
}

/// 128-bit order-sensitive whole-document hash, maintained through the
/// B-tree summaries in O(log P) per edit and readable in O(1). The
/// value depends only on the paragraph sequence — never on leaf
/// packing or tree height — and matches a streaming computation over
/// the normalized file bytes exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct DocHash {
    pub lo: u64,
    pub hi: u64,
}

const HASH_BASE_1: u64 = 0x9e37_79b9_7f4a_7c15;
const HASH_BASE_2: u64 = 0xbf58_476d_1ce4_e5b9;

/// Associative polynomial rolling-hash monoid over the paragraph
/// sequence. `combine` is the standard monoid multiplication for
/// concatenated sequences, so any grouping (leaf splits, internal
/// fan-out, streaming accumulation) yields the identical result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct HashMonoid {
    h1: u64,
    p1: u64,
    h2: u64,
    p2: u64,
}

impl HashMonoid {
    pub(super) const IDENTITY: Self = Self {
        h1: 0,
        p1: 1,
        h2: 0,
        p2: 1,
    };

    pub(super) fn combine(left: Self, right: Self) -> Self {
        Self {
            h1: left.h1.wrapping_mul(right.p1).wrapping_add(right.h1),
            p1: left.p1.wrapping_mul(right.p1),
            h2: left.h2.wrapping_mul(right.p2).wrapping_add(right.h2),
            p2: left.p2.wrapping_mul(right.p2),
        }
    }

    pub(super) fn to_doc_hash(self) -> DocHash {
        DocHash {
            lo: self.h1,
            hi: self.h2,
        }
    }
}

impl Default for HashMonoid {
    fn default() -> Self {
        Self::IDENTITY
    }
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// Monoid atom for one paragraph. The empty final paragraph is the
/// identity so `doc_hash` of an empty document is `{0, 0}`; every
/// other paragraph mixes both content hashes with its byte length and
/// line-terminator length via splitmix64.
pub(super) fn para_hash_monoid(
    content_hash: u64,
    doc_hash_hi: u64,
    byte_len: u32,
    nl_len: u8,
) -> HashMonoid {
    if byte_len == 0 && nl_len == 0 {
        return HashMonoid::IDENTITY;
    }
    let len_mix = splitmix64(
        u64::from(byte_len).wrapping_add(u64::from(nl_len).wrapping_mul(0x9e37_79b9_7f4a_7c15)),
    );
    HashMonoid {
        h1: splitmix64(content_hash ^ len_mix),
        p1: HASH_BASE_1.wrapping_pow(byte_len),
        h2: splitmix64(doc_hash_hi ^ len_mix.rotate_left(32) ^ 0xa076_1d64_78bd_642f),
        p2: HASH_BASE_2.wrapping_pow(byte_len),
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TreeSummary {
    pub bytes: usize,
    pub para_count: usize,
    pub grapheme_count: usize,
    pub visible_grapheme_count: usize,
    pub genko_cells: usize,
    pub genko_lines: usize,
    pub heading_count: usize,
    doc_hash_monoid: HashMonoid,
}

impl TreeSummary {
    pub fn doc_hash(&self) -> DocHash {
        self.doc_hash_monoid.to_doc_hash()
    }

    pub(super) fn add_meta(&mut self, meta: &ParaMeta) {
        // Strict left-to-right monoid accumulation (tree-shape independent).
        let atom = para_hash_monoid(
            meta.content_hash,
            meta.doc_hash_hi,
            meta.byte_len,
            meta.nl_len,
        );
        self.doc_hash_monoid = HashMonoid::combine(self.doc_hash_monoid, atom);
        self.bytes += meta.byte_len as usize;
        self.para_count += 1;
        self.grapheme_count += meta.grapheme_count as usize;
        self.visible_grapheme_count += meta.visible_grapheme_count as usize;
        self.genko_cells += meta.genko_cells as usize;
        self.genko_lines += meta.genko_lines as usize;
        if meta.heading_level > 0 {
            self.heading_count += 1;
        }
    }

    pub(super) fn add_summary(&mut self, other: &TreeSummary) {
        self.doc_hash_monoid = HashMonoid::combine(self.doc_hash_monoid, other.doc_hash_monoid);
        self.bytes += other.bytes;
        self.para_count += other.para_count;
        self.grapheme_count += other.grapheme_count;
        self.visible_grapheme_count += other.visible_grapheme_count;
        self.genko_cells += other.genko_cells;
        self.genko_lines += other.genko_lines;
        self.heading_count += other.heading_count;
    }

    pub(super) fn from_metas(metas: &[ParaMeta]) -> Self {
        let mut summary = TreeSummary::default();
        for meta in metas {
            summary.add_meta(meta);
        }
        summary
    }

    pub(super) fn from_children(children: &[Arc<TreeNode>]) -> Self {
        let mut summary = TreeSummary::default();
        for child in children {
            summary.add_summary(child.summary());
        }
        summary
    }
}

pub(super) fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Second independent 64-bit FNV-1a-style hash for the high half of
/// [`DocHash`]: different offset basis and multiplier from
/// [`fnv1a64`] so a collision in one stream does not imply one in the
/// other.
pub(super) fn fnv1a64_hi(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0x8422_2325_cbf2_9ce4;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    hash
}

/// Builds paragraph metadata. `byte_len`, `content_hash`, and `doc_hash_hi`
/// strictly operate on normalized raw bytes (never via `inline_text`).
pub(super) fn make_meta(raw_para: &str, nl_len: u8, config: TextMetricsConfig) -> ParaMeta {
    let body_len = raw_para.len() - nl_len as usize;
    let body = &raw_para[..body_len];
    let m = measure_single_paragraph_with_config(raw_para, nl_len, config);
    ParaMeta {
        byte_len: u32::try_from(raw_para.len()).expect("paragraph exceeds 32-bit length"),
        nl_len,
        heading_level: detect_heading_level(body),
        grapheme_count: u32::try_from(m.grapheme_count).unwrap_or(u32::MAX),
        visible_grapheme_count: u32::try_from(m.visible_grapheme_count).unwrap_or(u32::MAX),
        genko_cells: u32::try_from(m.genko_cells).unwrap_or(u32::MAX),
        genko_lines: u32::try_from(m.genko_lines).unwrap_or(u32::MAX),
        content_hash: fnv1a64(body.as_bytes()),
        doc_hash_hi: fnv1a64_hi(body.as_bytes()),
    }
}

/// Recomputes projection/grid-dependent counters on an existing [`ParaMeta`]
/// while preserving raw-byte `byte_len`, `nl_len`, `heading_level`,
/// `content_hash`, and `doc_hash_hi`.
pub(super) fn remeasure_meta(
    meta: ParaMeta,
    raw_para: &str,
    config: TextMetricsConfig,
) -> ParaMeta {
    let m = measure_single_paragraph_with_config(raw_para, meta.nl_len, config);
    ParaMeta {
        grapheme_count: u32::try_from(m.grapheme_count).unwrap_or(u32::MAX),
        visible_grapheme_count: u32::try_from(m.visible_grapheme_count).unwrap_or(u32::MAX),
        genko_cells: u32::try_from(m.genko_cells).unwrap_or(u32::MAX),
        genko_lines: u32::try_from(m.genko_lines).unwrap_or(u32::MAX),
        ..meta
    }
}
