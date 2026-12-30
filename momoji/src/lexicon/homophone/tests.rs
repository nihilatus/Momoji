use super::{lookup_homophone_note, lookup_homophone_note_with_comment, static_homophone_entries};
use crate::lexicon::model::{LexiconQuery, StaticHomophoneLexicon};

#[test]
fn exact_lookup_distinguishes_surfaces_under_same_yomi() {
    assert_eq!(
        lookup_homophone_note("はかる", "測る").as_deref(),
        Some("長さ・高さ・深さ・面積")
    );
    assert_eq!(
        lookup_homophone_note("はかる", "諮る").as_deref(),
        Some("会議・専門家に意見を求める")
    );
    assert_eq!(
        lookup_homophone_note("ほしょう", "保障").as_deref(),
        Some("権利・生活・安全を守る")
    );
    assert_eq!(lookup_homophone_note("はかる", "売る"), None);
    assert_eq!(lookup_homophone_note("ないよみ", "測る"), None);
}

#[test]
fn stem_lookup_matches_inflected_surface_and_custom_comment_wins() {
    assert_eq!(
        lookup_homophone_note("はかった", "測った").as_deref(),
        Some("長さ・高さ・深さ・面積")
    );
    assert_eq!(
        lookup_homophone_note_with_comment("はかる", "測る", Some("  自前メモ  ")).as_deref(),
        Some("自前メモ")
    );
    assert_eq!(lookup_homophone_note("", "測る"), None);
    assert_eq!(lookup_homophone_note("はかる", ""), None);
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
            lookup_homophone_note("かわった", godan_surface).as_deref(),
            Some(godan_note),
            "wrong godan note for {kanji}"
        );
        assert_eq!(
            lookup_homophone_note("かえた", ichidan_surface).as_deref(),
            Some(ichidan_note),
            "wrong ichidan note for {kanji}"
        );
    }
    assert_eq!(
        lookup_homophone_note("はなした", "離した").as_deref(),
        Some("距離を置く・分離させる")
    );
    assert_eq!(
        lookup_homophone_note("はなれた", "離れた").as_deref(),
        Some("位置や関係が遠ざかる")
    );
    assert_eq!(
        lookup_homophone_note("はなした", "放した").as_deref(),
        Some("掴んでいた物を自由にする")
    );
    assert_eq!(
        lookup_homophone_note("はなれた", "放れた").as_deref(),
        Some("縛りや手元から自由になる")
    );
    assert_eq!(
        lookup_homophone_note("とらえた", "捕らえた").as_deref(),
        Some("獲物や犯人を生け捕る")
    );
    assert_eq!(
        lookup_homophone_note("とらない", "捕らない").as_deref(),
        Some("生き物・虫や魚をつかまえる")
    );
    assert_eq!(
        lookup_homophone_note("とった", "捕った").as_deref(),
        Some("生き物・虫や魚をつかまえる")
    );
    assert_eq!(
        lookup_homophone_note("かご", "過誤").as_deref(),
        Some("あやまち・落ち度")
    );
}

#[test]
fn literary_entries_and_static_query_trait_work() {
    assert!(lookup_homophone_note("おもう", "想う").is_some());
    assert!(lookup_homophone_note("きる", "斬る").is_some());
    assert!(lookup_homophone_note("そうぞう", "創造").is_some());
    assert!(lookup_homophone_note("どうき", "動悸").is_some());

    let query = StaticHomophoneLexicon;
    assert_eq!(
        query.lookup_brief_note("はかる", "測る").as_deref(),
        Some("長さ・高さ・深さ・面積")
    );
    assert!(query
        .lookup_by_reading("はかる")
        .iter()
        .any(|e| e.headword == "測る"));
    assert!(query
        .lookup_entries("創造")
        .iter()
        .any(|e| e.reading == "そうぞう"));
    assert!(query.lookup_synonyms("創造").is_empty());
    assert!(static_homophone_entries().count() >= 600);
}

#[test]
fn noop_and_custom_fallback_lexicon_work() {
    use crate::lexicon::model::{CompositeLexicon, LexiconEntry, NoopLexicon, SynonymGroup};

    let empty = CompositeLexicon::with_fallback(None, Box::new(NoopLexicon));
    assert_eq!(empty.lookup_brief_note("はかる", "測る"), None);
    assert!(empty.lookup_entries("創造").is_empty());
    assert!(empty.lookup_by_reading("はかる").is_empty());
    assert!(empty.lookup_synonyms("創造").is_empty());

    struct StubLexicon;
    impl LexiconQuery for StubLexicon {
        fn lookup_brief_note(&self, _reading: &str, surface: &str) -> Option<String> {
            (surface == "甲").then(|| "note-甲".to_string())
        }
        fn lookup_entries(&self, headword: &str) -> Vec<LexiconEntry> {
            if headword == "甲" {
                vec![LexiconEntry {
                    headword: "甲".to_string(),
                    reading: "jia".to_string(),
                    brief_note: "note-甲".to_string(),
                    definition: "def-甲".to_string(),
                }]
            } else {
                Vec::new()
            }
        }
        fn lookup_by_reading(&self, reading: &str) -> Vec<LexiconEntry> {
            if reading == "jia" {
                self.lookup_entries("甲")
            } else {
                Vec::new()
            }
        }
        fn lookup_synonyms(&self, headword: &str) -> Vec<SynonymGroup> {
            if headword == "甲" {
                vec![SynonymGroup {
                    group_id: 7,
                    label: "grp".to_string(),
                    members: vec![
                        crate::lexicon::SynonymMember {
                            surface: "甲".to_string(),
                            reading: String::new(),
                            usage: String::new(),
                        },
                        crate::lexicon::SynonymMember {
                            surface: "乙".to_string(),
                            reading: String::new(),
                            usage: String::new(),
                        },
                    ],
                    usage_notes: String::new(),
                }]
            } else {
                Vec::new()
            }
        }
    }

    let custom = CompositeLexicon::with_fallback(None, Box::new(StubLexicon));
    assert_eq!(
        custom.lookup_brief_note("jia", "甲").as_deref(),
        Some("note-甲")
    );
    assert_eq!(custom.lookup_entries("甲").len(), 1);
    assert_eq!(custom.lookup_by_reading("jia").len(), 1);
    assert_eq!(custom.lookup_synonyms("甲").len(), 1);
    assert_eq!(custom.lookup_brief_note("はかる", "測る"), None);
}
