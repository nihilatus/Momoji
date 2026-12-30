//! Unihan 16.0.0 downloader, readings/variants parser, and syllable bucket builder.

use super::pinyin::pinyin_to_zhuyin;
use super::tables::{SHINJITAI_TO_KYUJITAI, TAIWAN_MANDARIN_OVERRIDES};
use crate::download_verified;
use crate::lexicon_compiler::zip_reader::ZipArchive;
use momoji::lexicon::zhuyin::{pack_syllable_key, parse_zhuyin_str};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

pub const UNIHAN_URL: &str = "https://www.unicode.org/Public/16.0.0/ucd/Unihan.zip";
pub const UNIHAN_SHA256: &str = "b8f000df69de7828d21326a2ffea462b04bc7560022989f7cc704f10521ef3e0";

const WEIGHT_PRIMARY: u16 = 0;
const WEIGHT_XHC_TGHZ: u16 = 10;
const WEIGHT_HANYU_FALLBACK: u16 = 20;
const WEIGHT_SECONDARY_PROP_PENALTY: u16 = 2;
const WEIGHT_SEMANTIC_PENALTY: u16 = 15;
const MAX_HANYU_FALLBACK_READINGS: usize = 2;

type CharReadingWeights = HashMap<char, HashMap<u32, u16>>;
pub type SyllableBucket = (u32, Vec<(char, u16)>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct UnihanStats {
    pub bucket_count: usize,
    pub bucket_kanji_entries: usize,
    pub covered_kanji: usize,
    pub missing_kanji: usize,
}

#[derive(Default)]
struct ParsedReadings {
    mandarin: HashMap<char, Vec<u32>>,
    xhc_tghz: HashMap<char, Vec<u32>>,
    hanyu: HashMap<char, Vec<u32>>,
}

#[derive(Default)]
struct ParsedVariants {
    trad_simp: HashMap<char, Vec<char>>,
    semantic: HashMap<char, Vec<char>>,
}

pub fn ensure_unihan_zip(cache_dir: &Path, explicit_path: Option<&Path>) -> io::Result<PathBuf> {
    if let Some(path) = explicit_path {
        return Ok(path.to_path_buf());
    }
    let dest = cache_dir.join("unihan/Unihan-16.0.0.zip");
    download_verified(UNIHAN_URL, &dest, UNIHAN_SHA256, "Unihan-16.0.0.zip")?;
    Ok(dest)
}

pub fn build_syllable_buckets(
    unihan_zip: &Path,
    needed_kanji: &HashSet<char>,
) -> io::Result<(Vec<SyllableBucket>, UnihanStats)> {
    let archive = ZipArchive::open(unihan_zip)?;
    let readings_bytes = archive.read_entry("Unihan_Readings.txt")?;
    let variants_bytes = archive.read_entry("Unihan_Variants.txt")?;

    let readings_text = std::str::from_utf8(&readings_bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Unihan_Readings.txt not UTF-8"))?;
    let variants_text = std::str::from_utf8(&variants_bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Unihan_Variants.txt not UTF-8"))?;

    let parsed_readings = parse_unihan_readings(readings_text);
    let parsed_variants = parse_unihan_variants(variants_text);

    let mut base_readings: CharReadingWeights = HashMap::new();
    for &(ch, zhuyins) in TAIWAN_MANDARIN_OVERRIDES {
        for &zh in zhuyins {
            if let Some((base, tone)) = parse_zhuyin_str(zh) {
                insert_min_weight(
                    &mut base_readings,
                    ch,
                    pack_syllable_key(base, tone),
                    WEIGHT_PRIMARY,
                );
            }
        }
    }
    for (ch, keys) in parsed_readings.mandarin {
        for key in keys {
            insert_min_weight(&mut base_readings, ch, key, WEIGHT_PRIMARY);
        }
    }
    for (ch, keys) in &parsed_readings.xhc_tghz {
        for &key in keys {
            insert_min_weight(&mut base_readings, *ch, key, WEIGHT_XHC_TGHZ);
        }
    }
    for (ch, keys) in parsed_readings.hanyu {
        if parsed_readings.xhc_tghz.contains_key(&ch) {
            continue;
        }
        for key in keys.into_iter().take(MAX_HANYU_FALLBACK_READINGS) {
            insert_min_weight(&mut base_readings, ch, key, WEIGHT_HANYU_FALLBACK);
        }
    }

    let mut final_readings = base_readings.clone();
    // Propagate Kyūjitai readings onto Japanese Shinjitai characters.
    for &(shinjitai, kyujitais) in SHINJITAI_TO_KYUJITAI {
        for &kyu in kyujitais {
            propagate_from(&base_readings, &mut final_readings, shinjitai, kyu, false);
        }
    }
    // Propagate Unihan traditional/simplified variant readings.
    for (&ch, neighbors) in &parsed_variants.trad_simp {
        for &src in neighbors {
            propagate_from(&base_readings, &mut final_readings, ch, src, false);
        }
    }
    // Use semantic variants only for characters that still have no reading.
    let snapshot = final_readings.clone();
    for (&ch, neighbors) in &parsed_variants.semantic {
        if snapshot.contains_key(&ch) {
            continue;
        }
        for &src in neighbors {
            propagate_from(&snapshot, &mut final_readings, ch, src, true);
        }
    }

    let mut buckets: BTreeMap<u32, Vec<(char, u16)>> = BTreeMap::new();
    let mut covered_kanji = 0usize;
    let mut bucket_kanji_entries = 0usize;
    for &ch in needed_kanji {
        let Some(entries) = final_readings.get(&ch) else {
            continue;
        };
        if entries.is_empty() {
            continue;
        }
        covered_kanji += 1;
        for (&key, &weight) in entries {
            buckets.entry(key).or_default().push((ch, weight));
            bucket_kanji_entries += 1;
        }
    }

    let mut out = Vec::with_capacity(buckets.len());
    for (key, mut list) in buckets {
        list.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        out.push((key, list));
    }

    let stats = UnihanStats {
        bucket_count: out.len(),
        bucket_kanji_entries,
        covered_kanji,
        missing_kanji: needed_kanji.len().saturating_sub(covered_kanji),
    };
    Ok((out, stats))
}

fn parse_unihan_readings(text: &str) -> ParsedReadings {
    let mut out = ParsedReadings::default();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split('\t');
        let (Some(cp_tok), Some(prop), Some(value)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Some(ch) = parse_codepoint_token(cp_tok) else {
            continue;
        };
        match prop {
            "kMandarin" => {
                let dst = out.mandarin.entry(ch).or_default();
                for token in value.split_ascii_whitespace() {
                    push_pinyin_key(dst, token);
                }
            }
            "kXHC1983" | "kTGHZ2013" => {
                let dst = out.xhc_tghz.entry(ch).or_default();
                parse_located_pinyin_list(value, dst);
            }
            "kHanyuPinyin" => {
                let dst = out.hanyu.entry(ch).or_default();
                parse_located_pinyin_list(value, dst);
            }
            _ => {}
        }
    }
    out
}

fn parse_unihan_variants(text: &str) -> ParsedVariants {
    let mut out = ParsedVariants::default();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split('\t');
        let (Some(cp_tok), Some(prop), Some(value)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Some(ch) = parse_codepoint_token(cp_tok) else {
            continue;
        };
        let target = match prop {
            "kTraditionalVariant" | "kSimplifiedVariant" => out.trad_simp.entry(ch).or_default(),
            "kSemanticVariant" => out.semantic.entry(ch).or_default(),
            _ => continue,
        };
        for token in value.split_ascii_whitespace() {
            let core = token.split('<').next().unwrap_or(token);
            if let Some(other) = parse_codepoint_token(core) {
                if other != ch && !target.contains(&other) {
                    target.push(other);
                }
            }
        }
    }
    out
}

fn parse_located_pinyin_list(value: &str, dst: &mut Vec<u32>) {
    for token in value.split_ascii_whitespace() {
        let readings = if let Some((_, r)) = token.split_once(':') {
            r
        } else {
            token
        };
        for item in readings.split(',') {
            push_pinyin_key(dst, item);
        }
    }
}

fn push_pinyin_key(dst: &mut Vec<u32>, token: &str) {
    if let Some((base, tone)) = pinyin_to_zhuyin(token) {
        let key = pack_syllable_key(base, tone);
        if !dst.contains(&key) {
            dst.push(key);
        }
    }
}

fn parse_codepoint_token(tok: &str) -> Option<char> {
    let hex = tok.strip_prefix("U+")?;
    let val = u32::from_str_radix(hex, 16).ok()?;
    char::from_u32(val)
}

fn insert_min_weight(map: &mut CharReadingWeights, ch: char, key: u32, weight: u16) {
    let entry = map.entry(ch).or_default();
    entry
        .entry(key)
        .and_modify(|existing| {
            if weight < *existing {
                *existing = weight;
            }
        })
        .or_insert(weight);
}

fn propagate_from(
    source_map: &CharReadingWeights,
    dest_map: &mut CharReadingWeights,
    target_ch: char,
    src_ch: char,
    semantic_fallback: bool,
) {
    let Some(src_readings) = source_map.get(&src_ch) else {
        return;
    };
    for (&key, &src_weight) in src_readings {
        let next_weight = if semantic_fallback {
            src_weight.saturating_add(WEIGHT_SEMANTIC_PENALTY)
        } else if src_weight == WEIGHT_PRIMARY {
            WEIGHT_PRIMARY
        } else {
            src_weight.saturating_add(WEIGHT_SECONDARY_PROP_PENALTY)
        };
        insert_min_weight(dest_map, target_ch, key, next_weight);
    }
}
