//! Golden per-checkpoint panel pixel hashes for the simulator.
//!
//! The committed manifest (`tests/replay/golden-manifest.txt`) binds
//! each checkpoint's native panel pixels to the exact asset bytes
//! (fonts + Mozc dictionary) that produced them. Comparison is exact:
//! sim rendering is deterministic (seeded boot drafts, frozen sim
//! clock), verified locally and on CI. Regeneration is deliberate:
//! `cargo xtask sim --update-golden` (real assets only), followed by
//! human review of the PNGs under `target/sim-output/`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use momoji::config::WriterFontFamily;
use sha2::{Digest, Sha256};

/// FNV-1a 64-bit hash over `data` (change detection, not security).
pub fn fnv1a64(data: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in data {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// SHA-256 fingerprint over asset-relative paths and file bytes:
/// every bundled font plus the two Mozc dictionary binaries — the
/// same file set `find_missing_assets` requires.
pub fn asset_fingerprint(assets_dir: &Path) -> Result<String, String> {
    let mut files: Vec<(String, PathBuf)> = WriterFontFamily::ALL
        .iter()
        .map(|fam| {
            (
                format!("fonts/{}", fam.asset_file()),
                assets_dir.join("fonts").join(fam.asset_file()),
            )
        })
        .collect();
    for name in ["momoji_mozc.bin", "momoji_conn.bin"] {
        files.push((format!("ime/{name}"), assets_dir.join("ime").join(name)));
    }
    let mut hasher = Sha256::new();
    for (rel, path) in &files {
        hasher.update(rel.as_bytes());
        let bytes = fs::read(path).map_err(|e| format!("reading asset {}: {e}", path.display()))?;
        hasher.update(&bytes);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Committed manifest location, resolved from this crate's manifest
/// dir so the sim works from any cwd.
pub fn manifest_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/replay/golden-manifest.txt")
}

pub fn parse_manifest(text: &str) -> Result<(String, BTreeMap<String, String>), String> {
    let mut fingerprint: Option<String> = None;
    let mut entries: BTreeMap<String, String> = BTreeMap::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(fp) = line.strip_prefix("asset_fingerprint=") {
            if fingerprint.is_some() {
                return Err(format!("duplicate asset_fingerprint at line {}", i + 1));
            }
            fingerprint = Some(fp.trim().to_string());
            continue;
        }
        let mut parts = line.split_whitespace();
        let (key, hash) = match (parts.next(), parts.next(), parts.next()) {
            (Some(k), Some(h), None) => (k, h),
            _ => return Err(format!("malformed golden line {}: {line:?}", i + 1)),
        };
        if entries.insert(key.to_string(), hash.to_string()).is_some() {
            return Err(format!("duplicate golden key {key:?} at line {}", i + 1));
        }
    }
    let fingerprint =
        fingerprint.ok_or_else(|| "golden manifest missing asset_fingerprint line".to_string())?;
    Ok((fingerprint, entries))
}

pub fn format_manifest(fingerprint: &str, entries: &BTreeMap<String, String>) -> String {
    let mut out = String::from(
        "# Momoji simulator golden manifest: per-checkpoint panel pixel hashes.\n\
         # Regenerate deliberately with `cargo xtask sim --update-golden` (real assets only),\n\
         # then review the PNG diffs under target/sim-output/ before committing.\n",
    );
    out.push_str(&format!("asset_fingerprint={fingerprint}\n"));
    for (key, hash) in entries {
        out.push_str(&format!("{key} {hash}\n"));
    }
    out
}

/// Shared golden state for one sim invocation. In compare mode it
/// holds the committed expectations; in update mode it collects the
/// freshly rendered hashes for `write_manifest`.
#[derive(Debug)]
pub struct GoldenContext {
    pub path: PathBuf,
    pub update: bool,
    expected: BTreeMap<String, String>,
    collected: Mutex<BTreeMap<String, String>>,
}

impl GoldenContext {
    /// Load the committed manifest and require its asset fingerprint
    /// to equal the fingerprint of the assets actually loaded.
    pub fn load_compare(path: &Path, fingerprint: &str) -> Result<Self, String> {
        let text = fs::read_to_string(path).map_err(|e| {
            format!(
                "golden manifest {} unreadable ({e}); create it deliberately with \
                 `cargo xtask sim --update-golden`",
                path.display()
            )
        })?;
        let (expected_fingerprint, expected) = parse_manifest(&text)?;
        if expected_fingerprint != fingerprint {
            return Err(format!(
                "asset fingerprint mismatch: manifest expects {expected_fingerprint}, \
                 loaded assets hash to {fingerprint}; fonts/dictionary likely changed — \
                 review sim PNGs, then regenerate deliberately with \
                 `cargo xtask sim --update-golden`"
            ));
        }
        Ok(Self {
            path: path.to_path_buf(),
            update: false,
            expected,
            collected: Mutex::new(BTreeMap::new()),
        })
    }

    /// Load for `--update-golden`: a missing manifest starts empty;
    /// an existing one is parsed (and then replaced wholesale).
    pub fn load_update(path: &Path) -> Result<Self, String> {
        let expected = match fs::read_to_string(path) {
            Ok(text) => parse_manifest(&text)?.1,
            Err(_) => BTreeMap::new(),
        };
        Ok(Self {
            path: path.to_path_buf(),
            update: true,
            expected,
            collected: Mutex::new(BTreeMap::new()),
        })
    }

    pub fn compare(&self, key: &str, actual: &str) -> Result<(), String> {
        match self.expected.get(key) {
            None => Err(format!(
                "golden manifest has no checkpoint {key:?}; regenerate deliberately with \
                 `cargo xtask sim --update-golden`"
            )),
            Some(expected) if expected != actual => Err(format!(
                "golden pixel mismatch at {key}: expected {expected}, actual {actual}; \
                 if intended, review sim PNGs, then regenerate with \
                 `cargo xtask sim --update-golden` and commit the manifest"
            )),
            Some(_) => Ok(()),
        }
    }

    pub fn record(&self, key: &str, actual: String) {
        self.collected
            .lock()
            .expect("golden collected mutex poisoned")
            .insert(key.to_string(), actual);
    }

    pub fn write_manifest(&self, fingerprint: &str) -> Result<usize, String> {
        let collected = self
            .collected
            .lock()
            .expect("golden collected mutex poisoned");
        let text = format_manifest(fingerprint, &collected);
        fs::write(&self.path, text)
            .map_err(|e| format!("writing golden manifest {}: {e}", self.path.display()))?;
        Ok(collected.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entries() -> BTreeMap<String, String> {
        BTreeMap::from([
            (
                "01_vertical_novel_typesetting/01_initial_blank".to_string(),
                "fad2f2d231044c64".to_string(),
            ),
            (
                "02_ime_two_stage_and_homophones/01_preedit_kana".to_string(),
                "0123456789abcdef".to_string(),
            ),
        ])
    }

    #[test]
    fn manifest_format_parse_roundtrip() {
        let entries = sample_entries();
        let text = format_manifest("deadbeef", &entries);
        let (fingerprint, parsed) = parse_manifest(&text).expect("parse formatted manifest");
        assert_eq!(fingerprint, "deadbeef");
        assert_eq!(parsed, entries);
    }

    #[test]
    fn manifest_parse_rejects_malformed_and_duplicate_lines() {
        assert!(parse_manifest("asset_fingerprint=x\nbadline\n").is_err());
        assert!(parse_manifest("01_a/01_x 0123456789abcdef\n").is_err());
        assert!(parse_manifest(
            "asset_fingerprint=x\n01_a/01_x 0123456789abcdef\n01_a/01_x fedcba9876543210\n"
        )
        .is_err());
        assert!(parse_manifest("asset_fingerprint=x\nasset_fingerprint=y\n").is_err());
    }

    #[test]
    fn fnv1a64_matches_standard_test_vectors() {
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
    }
}
