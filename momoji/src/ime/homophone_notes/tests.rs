use super::lookup;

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
