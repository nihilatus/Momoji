//! Mozc OSS dictionary filtering and optional MMLX v2 lexicon fusion.

use momoji::lexicon::zhuyin::{
    is_cjk_ideograph, kanji_skeleton, ZHUYIN_FLAG_HAS_OKURIGANA, ZHUYIN_FLAG_IN_LEXICON,
};
use momoji::lexicon::LexiconStore;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::Path;

const MAX_MOZC_COST: i32 = 8_000;
const MAX_CLAMPED_RANK: i32 = 12_000;
const LENGTH_PENALTY_PER_EXTRA_CHAR: u16 = 25;
const LEXICON_RANK_BOOST: u16 = 1_500;
const LEXICON_ONLY_RANK: u16 = 2_500;
const MAX_NON_LEXICON_PER_SKELETON: usize = 16;
const MIN_SKELETON_LEN: usize = 1;
const MAX_SKELETON_LEN: usize = 8;

const EXCLUDED_NOUN_SUBS: &[&str] = &[
    "人名",
    "地名",
    "組織",
    "固有名詞",
    "数",
    "接尾",
    "非自立",
    "代名詞",
    "特殊",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledZhuyinEntry {
    pub surface: String,
    pub reading: String,
    pub rank: u16,
    pub flags: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledSkeleton {
    pub skeleton: String,
    pub entries: Vec<CompiledZhuyinEntry>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CorpusStats {
    pub mozc_entries_kept: usize,
    pub lexicon_entries_seen: usize,
    pub lexicon_fused_hits: usize,
    pub lexicon_only_added: usize,
    pub skeleton_count: usize,
    pub entry_count: usize,
}

struct EntryAccum {
    rank: u16,
    flags: u8,
}

pub fn build_corpus(
    mozc_dir: &Path,
    lexicon_path: Option<&Path>,
) -> io::Result<(Vec<CompiledSkeleton>, CorpusStats)> {
    let allowed_pos = load_allowed_pos_ids(&mozc_dir.join("id.def"))?;
    let mut stats = CorpusStats::default();
    let mut dedup: HashMap<(String, String), EntryAccum> = HashMap::new();

    for idx in 0..10 {
        let dict_path = mozc_dir.join(format!("dictionary{idx:02}.txt"));
        ingest_mozc_dict_file(&dict_path, &allowed_pos, &mut dedup, &mut stats)?;
    }

    if let Some(path) = lexicon_path {
        fuse_lexicon(path, &mut dedup, &mut stats)?;
    }

    let mut by_skeleton: HashMap<String, Vec<CompiledZhuyinEntry>> = HashMap::new();
    for ((surface, reading), accum) in dedup {
        let skel = kanji_skeleton(&surface);
        let skel_len = skel.chars().count();
        if !(MIN_SKELETON_LEN..=MAX_SKELETON_LEN).contains(&skel_len) {
            continue;
        }
        by_skeleton
            .entry(skel)
            .or_default()
            .push(CompiledZhuyinEntry {
                surface,
                reading,
                rank: accum.rank,
                flags: accum.flags,
            });
    }

    let mut skeletons = Vec::with_capacity(by_skeleton.len());
    let mut total_entries = 0usize;
    let mut fused_in_output = 0usize;
    for (skeleton, mut entries) in by_skeleton {
        entries.sort_by(|a, b| {
            a.rank
                .cmp(&b.rank)
                .then_with(|| a.surface.cmp(&b.surface))
                .then_with(|| a.reading.cmp(&b.reading))
        });

        let mut kept = Vec::with_capacity(entries.len().min(MAX_NON_LEXICON_PER_SKELETON + 4));
        let mut non_lexicon_kept = 0usize;
        for entry in entries {
            let in_lexicon = (entry.flags & ZHUYIN_FLAG_IN_LEXICON) != 0;
            if in_lexicon {
                fused_in_output += 1;
                kept.push(entry);
            } else if non_lexicon_kept < MAX_NON_LEXICON_PER_SKELETON {
                non_lexicon_kept += 1;
                kept.push(entry);
            }
        }
        if !kept.is_empty() {
            total_entries += kept.len();
            skeletons.push(CompiledSkeleton {
                skeleton,
                entries: kept,
            });
        }
    }

    skeletons.sort_by(|a, b| a.skeleton.as_bytes().cmp(b.skeleton.as_bytes()));
    stats.skeleton_count = skeletons.len();
    stats.entry_count = total_entries;
    stats.lexicon_fused_hits = fused_in_output;
    Ok((skeletons, stats))
}

fn load_allowed_pos_ids(id_def_path: &Path) -> io::Result<HashSet<usize>> {
    let reader = BufReader::new(File::open(id_def_path)?);
    let mut allowed = HashSet::new();
    for line in reader.lines() {
        let raw = line?;
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some(sep) = trimmed.find([' ', '\t']) else {
            continue;
        };
        let Ok(id) = trimmed[..sep].parse::<usize>() else {
            continue;
        };
        let desc = trimmed[sep + 1..].trim();
        if is_allowed_pos_desc(desc) {
            allowed.insert(id);
        }
    }
    Ok(allowed)
}

fn is_allowed_pos_desc(desc: &str) -> bool {
    let fields: Vec<&str> = desc.split(',').collect();
    let Some(&pos0) = fields.first() else {
        return false;
    };
    let sub1 = fields.get(1).copied().unwrap_or("");
    let sub2 = fields.get(2).copied().unwrap_or("");
    let conj_form = fields.get(5).copied().unwrap_or("");

    match pos0 {
        "名詞" => !EXCLUDED_NOUN_SUBS.contains(&sub1) && !EXCLUDED_NOUN_SUBS.contains(&sub2),
        "副詞" | "連体詞" | "接続詞" | "感動詞" => true,
        "動詞" | "形容詞" => sub1 != "非自立" && conj_form == "基本形",
        _ => false,
    }
}

fn ingest_mozc_dict_file(
    path: &Path,
    allowed_pos: &HashSet<usize>,
    dedup: &mut HashMap<(String, String), EntryAccum>,
    stats: &mut CorpusStats,
) -> io::Result<()> {
    let reader = BufReader::with_capacity(65_536, File::open(path)?);
    for line in reader.lines() {
        let line = line?;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split('\t');
        let (Some(yomi), Some(lid_s), Some(rid_s), Some(cost_s), Some(surface)) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) else {
            continue;
        };
        let (Ok(lid), Ok(rid), Ok(cost)) = (
            lid_s.parse::<usize>(),
            rid_s.parse::<usize>(),
            cost_s.parse::<i32>(),
        ) else {
            continue;
        };
        if cost > MAX_MOZC_COST || !allowed_pos.contains(&lid) || !allowed_pos.contains(&rid) {
            continue;
        }
        if !is_valid_surface(surface) {
            continue;
        }

        let base_rank = cost.clamp(0, MAX_CLAMPED_RANK) as u16;
        let len_penalty = (surface.chars().count().saturating_sub(2) as u16)
            .saturating_mul(LENGTH_PENALTY_PER_EXTRA_CHAR);
        let rank = base_rank
            .saturating_add(len_penalty)
            .min(MAX_CLAMPED_RANK as u16);
        let flags = surface_flags(surface);

        let key = (surface.to_string(), yomi.to_string());
        match dedup.get_mut(&key) {
            Some(existing) => {
                if rank < existing.rank {
                    existing.rank = rank;
                }
                existing.flags |= flags;
            }
            None => {
                dedup.insert(key, EntryAccum { rank, flags });
                stats.mozc_entries_kept += 1;
            }
        }
    }
    Ok(())
}

fn fuse_lexicon(
    path: &Path,
    dedup: &mut HashMap<(String, String), EntryAccum>,
    stats: &mut CorpusStats,
) -> io::Result<()> {
    let store = LexiconStore::open(path)?;
    for idx in 0..store.entry_count() {
        let Some((headword, reading)) = store.entry_headword_and_reading(idx) else {
            continue;
        };
        stats.lexicon_entries_seen += 1;
        if !is_valid_surface(headword) {
            continue;
        }
        let flags = surface_flags(headword) | ZHUYIN_FLAG_IN_LEXICON;
        let key = (headword.to_string(), reading.to_string());
        match dedup.get_mut(&key) {
            Some(existing) => {
                if (existing.flags & ZHUYIN_FLAG_IN_LEXICON) == 0 {
                    existing.rank = existing.rank.saturating_sub(LEXICON_RANK_BOOST);
                }
                existing.flags |= flags;
            }
            None => {
                dedup.insert(
                    key,
                    EntryAccum {
                        rank: LEXICON_ONLY_RANK,
                        flags,
                    },
                );
                stats.lexicon_only_added += 1;
            }
        }
    }
    Ok(())
}

fn is_valid_surface(surface: &str) -> bool {
    let mut chars = surface.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let valid_start = if is_cjk_ideograph(first) {
        true
    } else if matches!(first, 'お' | 'ご') {
        chars.next().is_some_and(is_cjk_ideograph)
    } else {
        false
    };
    if !valid_start {
        return false;
    }
    if !surface
        .chars()
        .all(|ch| is_cjk_ideograph(ch) || is_kana(ch) || ch == '々')
    {
        return false;
    }
    let skel_len = kanji_skeleton(surface).chars().count();
    (MIN_SKELETON_LEN..=MAX_SKELETON_LEN).contains(&skel_len)
}

fn surface_flags(surface: &str) -> u8 {
    if surface.chars().any(is_kana) {
        ZHUYIN_FLAG_HAS_OKURIGANA
    } else {
        0
    }
}

fn is_kana(ch: char) -> bool {
    matches!(ch, '\u{3040}'..='\u{309F}' | '\u{30A0}'..='\u{30FF}')
}
