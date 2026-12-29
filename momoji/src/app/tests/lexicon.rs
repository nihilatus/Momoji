use super::*;
use crate::ime::mozc_dict::{DictToken, KkcDictionary, PosRole};
use crate::ime::MozcMmapDictionary;
use crate::lexicon::static_homophone_entries;

#[test]
fn build_ime_controller_injects_lexicon_notes_with_user_comment_priority() {
    struct HakaruDict;
    impl crate::ime::KkcDictionary for HakaruDict {
        fn pos_count(&self) -> usize {
            10
        }
        fn lookup_exact(&self, yomi: &str, _max_results: usize) -> Vec<DictToken> {
            self.entries(yomi)
        }
        fn lookup_common_prefixes(
            &self,
            text: &str,
            start_byte: usize,
            _max_chars: usize,
            _per_reading_limit: usize,
        ) -> Vec<DictToken> {
            let tail = &text[start_byte..];
            if tail.starts_with("はかる") {
                self.entries("はかる")
            } else {
                Vec::new()
            }
        }
        fn transition_cost(&self, _prev_rid: usize, _next_lid: usize) -> i32 {
            100
        }
        fn pos_role(&self, _lid: usize) -> PosRole {
            PosRole::Content
        }
    }
    impl HakaruDict {
        fn entries(&self, yomi: &str) -> Vec<DictToken> {
            if yomi != "はかる" {
                return Vec::new();
            }
            vec![
                DictToken {
                    yomi: "はかる".into(),
                    surface: "測る".into(),
                    lid: 1,
                    rid: 1,
                    cost: 1000,
                    role: PosRole::Content,
                    comment: None,
                },
                DictToken {
                    yomi: "はかる".into(),
                    surface: "諮る".into(),
                    lid: 1,
                    rid: 1,
                    cost: 1200,
                    role: PosRole::Content,
                    comment: None,
                },
            ]
        }
    }

    let mut user_store = UserDictionaryStore::in_memory();
    user_store.import_user_tsv("あおい\t葵\t人名\t主人公・姉\n", true);
    let mut ime = build_ime_controller(Box::new(HakaruDict), user_store);
    let mut prefs = crate::kernel::ImePrefs::default();
    let dir = crate::kernel::WritingDirection::Horizontal;
    let mut type_and_open_candidates = |keys: &[crate::kernel::KeyCode]| {
        ime.discard_composition();
        for &key in keys {
            ime.handle_key(
                crate::kernel::HardwareKeyStroke::simple(key),
                &mut prefs,
                dir,
                "",
                None,
            );
        }
        ime.handle_key(
            crate::kernel::HardwareKeyStroke::simple(crate::kernel::KeyCode::Space),
            &mut prefs,
            dir,
            "",
            None,
        );
        ime.handle_key(
            crate::kernel::HardwareKeyStroke::simple(crate::kernel::KeyCode::Space),
            &mut prefs,
            dir,
            "",
            None,
        );
        ime.render_state().active_candidates
    };

    let hakaru_cands = type_and_open_candidates(&[
        crate::kernel::KeyCode::H,
        crate::kernel::KeyCode::A,
        crate::kernel::KeyCode::K,
        crate::kernel::KeyCode::A,
        crate::kernel::KeyCode::R,
        crate::kernel::KeyCode::U,
    ]);
    let measure = hakaru_cands
        .iter()
        .find(|c| c.surface == "測る")
        .expect("測る candidate");
    let consult = hakaru_cands
        .iter()
        .find(|c| c.surface == "諮る")
        .expect("諮る candidate");
    assert_eq!(measure.note.as_deref(), Some("長さ・高さ・深さ・面積"));
    assert_eq!(consult.note.as_deref(), Some("会議・専門家に意見を求める"));

    let aoi_cands = type_and_open_candidates(&[
        crate::kernel::KeyCode::A,
        crate::kernel::KeyCode::O,
        crate::kernel::KeyCode::I,
    ]);
    let aoi_cand = aoi_cands
        .iter()
        .find(|c| c.surface == "葵")
        .expect("葵 candidate");
    assert_eq!(aoi_cand.note.as_deref(), Some("主人公・姉"));
}

#[test]
fn real_mozc_cross_checks_every_static_homophone_entry() {
    let require_real_assets = crate::sys_util::real_assets_required_for_tests();
    let assets_root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/momoji-assets");
    let dict_path = assets_root.join("ime/momoji_mozc.bin");
    let conn_path = assets_root.join("ime/momoji_conn.bin");
    if !(dict_path.is_file() && conn_path.is_file()) {
        if require_real_assets {
            panic!(
                "required real assets are missing: {} and/or {}",
                dict_path.display(),
                conn_path.display()
            );
        }
        return;
    }
    let dict = MozcMmapDictionary::open(&dict_path, &conn_path).expect("mmap open");
    // Explicitly documented literary/archaic forms absent from the bundled Mozc.
    let allowlist = [("きる", "著る"), ("なげる", "抛る")];
    let mut entries: Vec<(&str, &str)> = static_homophone_entries()
        .map(|(yomi, surface, _)| (yomi, surface))
        .collect();
    entries.sort_unstable();
    entries.dedup();

    let mut checked = 0usize;
    let mut missing = Vec::new();
    for &(yomi, surface) in &entries {
        if allowlist.contains(&(yomi, surface)) {
            continue;
        }
        checked += 1;
        let tokens = dict.lookup_exact(yomi, 512);
        if !tokens.iter().any(|t| t.surface == surface) {
            missing.push(format!("{yomi} -> {surface}"));
        }
    }
    assert!(
        missing.is_empty(),
        "{} static homophone entries are absent from real Mozc:\n{}",
        missing.len(),
        missing.join("\n")
    );
    eprintln!(
        "[ime-static] checked={checked} allowlisted={}",
        entries.len() - checked
    );
}
