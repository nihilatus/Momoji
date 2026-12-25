mod controller_romaji;
mod real_mozc_eval;
mod real_mozc_learning;
mod viterbi_dp;
mod viterbi_learning;

use super::*;
use crate::ime::mozc_dict::{DictToken, PosRole};
use crate::kernel::{
    HardwareKeyStroke, ImePrefs, KeyCode, PhysicalKeyboardLayout, SpaceWidthMode,
    VerticalImeArrowMode, WritingDirection,
};

pub(super) struct MockDict {
    pub(super) entries: Vec<DictToken>,
}

pub(super) fn real_mozc_engine_or_skip() -> Option<ViterbiKkcEngine> {
    let require_real_assets = crate::sys_util::real_assets_required_for_tests();
    let assets_root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/momoji-assets");
    let dict_path = assets_root.join("ime/momoji_mozc.bin");
    let conn_path = assets_root.join("ime/momoji_conn.bin");
    if !(dict_path.is_file() && conn_path.is_file()) {
        if require_real_assets {
            panic!(
                "required real assets are missing: {} and/or {}; run `cargo run --release -p xtask -- prepare-assets`, or set MOMOJI_REQUIRE_REAL_ASSETS=0 only for intentionally partial tests",
                dict_path.display(),
                conn_path.display()
            );
        }
        return None;
    }
    let dict = MozcMmapDictionary::open(&dict_path, &conn_path).expect("mmap open");
    Some(ViterbiKkcEngine::new(
        Box::new(dict),
        UserDictionaryStore::in_memory(),
    ))
}

impl KkcDictionary for MockDict {
    fn pos_count(&self) -> usize {
        10
    }
    fn lookup_exact(&self, yomi: &str, max_results: usize) -> Vec<DictToken> {
        self.entries
            .iter()
            .filter(|t| t.yomi == yomi)
            .take(max_results)
            .cloned()
            .collect()
    }
    fn lookup_common_prefixes(
        &self,
        text: &str,
        start_byte: usize,
        _max_chars: usize,
        _per_reading_limit: usize,
    ) -> Vec<DictToken> {
        let tail = &text[start_byte..];
        self.entries
            .iter()
            .filter(|t| tail.starts_with(&t.yomi))
            .cloned()
            .collect()
    }
    fn transition_cost(&self, _prev_rid: usize, _next_lid: usize) -> i32 {
        100
    }
    fn pos_role(&self, lid: usize) -> PosRole {
        if lid == 2 {
            PosRole::Functional
        } else {
            PosRole::Content
        }
    }
}
