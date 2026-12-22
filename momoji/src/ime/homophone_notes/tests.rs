use super::{db, lookup};
use crate::ime::mozc_dict::{KkcDictionary, MozcMmapDictionary};

#[test]
fn exact_lookup_distinguishes_surfaces_under_same_yomi() {
    assert_eq!(
        lookup("はかる", "測る", None).as_deref(),
        Some("長さ・高さ・深さ・面積")
    );
    assert_eq!(
        lookup("はかる", "諮る", None).as_deref(),
        Some("会議・専門家に意見を求める")
    );
    assert_eq!(lookup("はかる", "売る", None), None);
    assert_eq!(lookup("ないよみ", "測る", None), None);
}

#[test]
fn stem_lookup_matches_inflected_surface_and_custom_comment_wins() {
    assert!(lookup("はかった", "測った", None).is_some());
    assert_eq!(
        lookup("はかる", "測る", Some("  自前メモ  ")).as_deref(),
        Some("自前メモ")
    );
    assert_eq!(lookup("", "測る", None), None);
    assert_eq!(lookup("はかる", "", None), None);
}

#[test]
fn stem_lookup_distinguishes_godan_and_ichidan_okurigana() {
    for (kanji, godan_surface, ichidan_surface, godan_note, ichidan_note) in [
        (
            "変",
            "変わった",
            "変えた",
            "状態・性質・季節が変化",
            "状態・形・予定を変化",
        ),
        (
            "代",
            "代わった",
            "代えた",
            "役割・順番を代理交替",
            "別の手段で役割を代行",
        ),
        (
            "替",
            "替わった",
            "替えた",
            "同種の別物に入れ替わる",
            "古い物を新しい物へ交換",
        ),
        (
            "換",
            "換わった",
            "換えた",
            "別の価値・物に交換される",
            "金銭・座席・空気を交換",
        ),
    ] {
        assert_eq!(
            lookup("かわった", godan_surface, None).as_deref(),
            Some(godan_note),
            "wrong godan note for {kanji}"
        );
        assert_eq!(
            lookup("かえた", ichidan_surface, None).as_deref(),
            Some(ichidan_note),
            "wrong ichidan note for {kanji}"
        );
    }
    assert_eq!(
        lookup("はなした", "離した", None).as_deref(),
        Some("距離を置く・分離させる")
    );
    assert_eq!(
        lookup("はなれた", "離れた", None).as_deref(),
        Some("位置や関係が遠ざかる")
    );
    assert_eq!(
        lookup("はなした", "放した", None).as_deref(),
        Some("掴んでいた物を自由にする")
    );
    assert_eq!(
        lookup("はなれた", "放れた", None).as_deref(),
        Some("縛りや手元から自由になる")
    );
    assert_eq!(
        lookup("とらえた", "捕らえた", None).as_deref(),
        Some("獲物や犯人を生け捕る")
    );
    assert_eq!(
        lookup("とらない", "捕らない", None).as_deref(),
        Some("生き物・虫や魚をつかまえる")
    );
    assert_eq!(
        lookup("とった", "捕った", None).as_deref(),
        Some("生き物・虫や魚をつかまえる")
    );
    assert_eq!(
        lookup("かご", "過誤", None).as_deref(),
        Some("あやまち・落ち度")
    );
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
    let mut entries = Vec::new();
    for (&yomi, bucket) in &db().exact {
        for &(surface, _) in bucket {
            entries.push((yomi, surface));
        }
    }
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
