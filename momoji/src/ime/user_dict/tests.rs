use super::UserDictionaryStore;

#[test]
fn learned_lookups_normalize_readings_like_record_selection() {
    let mut store = UserDictionaryStore::in_memory();
    store.record_selection("カタカナ", "語");

    assert!(store.is_learned(" かたかな ", "語"));
    assert!(store.learning_cost_delta("カタカナ", "語") < 0);
}

#[test]
fn empty_learned_store_lookups_return_no_match() {
    let store = UserDictionaryStore::in_memory();
    assert!(!store.is_learned("かたかな", "語"));
    assert!(!store.is_learned("カタカナ", "語"));
    assert_eq!(store.learning_cost_delta("かたかな", "語"), 0);
    assert_eq!(store.learning_cost_delta("カタカナ", "語"), 0);
}

#[test]
fn learning_evicts_oldest_ten_percent_at_capacity() {
    let mut store = UserDictionaryStore::in_memory();
    for i in 0..super::MAX_LEARNING_ENTRIES + 1 {
        store.record_selection(&format!("よみ{i}"), &format!("語{i}"));
    }
    // The 12,001st distinct selection triggers one batch eviction of
    // the oldest 10% (1,200 entries), then inserts itself.
    let evicted = super::MAX_LEARNING_ENTRIES / 10;
    let expected = super::MAX_LEARNING_ENTRIES - evicted + 1;
    assert_eq!(store.learned_count(), expected);
    assert_eq!(store.learned_count, expected);
    // The tracked count must match the actual bucket total.
    assert_eq!(
        store.learned.values().map(Vec::len).sum::<usize>(),
        expected
    );
    // Distinct readings: evicted buckets are gone entirely.
    assert_eq!(store.learned.len(), expected);
    assert!(
        !store.is_learned("よみ0", "語0"),
        "oldest entry must be evicted"
    );
    assert!(!store.is_learned(
        &format!("よみ{}", evicted - 1),
        &format!("語{}", evicted - 1)
    ));
    assert!(store.is_learned(&format!("よみ{evicted}"), &format!("語{evicted}")));
    assert!(store.is_learned(
        &format!("よみ{}", super::MAX_LEARNING_ENTRIES),
        &format!("語{}", super::MAX_LEARNING_ENTRIES)
    ));
}

#[test]
fn learning_capacity_eviction_survives_flush_and_reload() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "momoji_user_dict_capacity_reload_test_{}_{}",
        std::process::id(),
        nanos
    ));

    let mut store = UserDictionaryStore::open(&root);
    for i in 0..=super::MAX_LEARNING_ENTRIES {
        store.record_selection(&format!("よみ{i}"), &format!("語{i}"));
    }
    // Bump a retained entry twice so its persisted count is checkable
    // after reload (count 1 + 2 = 3, most recent last_seq).
    store.record_selection(
        &format!("よみ{}", super::MAX_LEARNING_ENTRIES),
        &format!("語{}", super::MAX_LEARNING_ENTRIES),
    );
    store.record_selection(
        &format!("よみ{}", super::MAX_LEARNING_ENTRIES),
        &format!("語{}", super::MAX_LEARNING_ENTRIES),
    );
    store.flush_learning_now().unwrap();

    let expected = super::MAX_LEARNING_ENTRIES - super::MAX_LEARNING_ENTRIES / 10 + 1;
    let on_disk = std::fs::read_to_string(root.join("learned_freq.tsv")).unwrap();
    assert_eq!(on_disk.lines().count(), expected);

    let reloaded = UserDictionaryStore::open(&root);
    assert_eq!(reloaded.learned_count(), expected);
    assert_eq!(
        reloaded.learned.values().map(Vec::len).sum::<usize>(),
        expected
    );
    assert!(!reloaded.is_learned("よみ0", "語0"));
    assert!(!reloaded.is_learned(
        &format!("よみ{}", super::MAX_LEARNING_ENTRIES / 10 - 1),
        &format!("語{}", super::MAX_LEARNING_ENTRIES / 10 - 1)
    ));
    assert!(reloaded.is_learned(
        &format!("よみ{}", super::MAX_LEARNING_ENTRIES / 10),
        &format!("語{}", super::MAX_LEARNING_ENTRIES / 10)
    ));
    assert!(reloaded.is_learned(
        &format!("よみ{}", super::MAX_LEARNING_ENTRIES),
        &format!("語{}", super::MAX_LEARNING_ENTRIES)
    ));
    // count=3, recency diff 0 after reload: -(2600 + 3*350 + 300).
    assert_eq!(
        reloaded.learning_cost_delta(
            &format!("よみ{}", super::MAX_LEARNING_ENTRIES),
            &format!("語{}", super::MAX_LEARNING_ENTRIES)
        ),
        -3950
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn learned_duplicate_surface_overwrites_count_without_growing_store() {
    let mut store = UserDictionaryStore::in_memory();
    store.record_selection("カタカナ", "語");
    let first_delta = store.learning_cost_delta("かたかな", "語");
    store.record_selection("かたかな", "語");
    assert_eq!(store.learned_count, 1);
    // Second hit: one more bonus step (350) at the same recency.
    assert_eq!(
        store.learning_cost_delta("カタカナ", "語"),
        first_delta - super::PER_HIT_BOOST
    );
    // A different surface under the same reading shares the bucket.
    store.record_selection("かたかな", "言葉");
    assert_eq!(store.learned_count, 2);
    assert_eq!(store.learned.len(), 1);
    assert!(store.is_learned("カタカナ", "語"));
    assert!(store.is_learned("かたかな", "言葉"));
}

#[test]
fn learned_flush_reload_roundtrip_and_duplicate_disk_keys_last_wins() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "momoji_user_dict_roundtrip_test_{}_{}",
        std::process::id(),
        nanos
    ));

    let mut store = UserDictionaryStore::open(&root);
    store.record_selection("カタカナ", "片仮名");
    store.record_selection("かたかな", "片仮名");
    store.record_selection("かたかな", "言葉");
    store.flush_learning_now().unwrap();

    // On-disk format is unchanged: `yomi\tsurface\tcount\tlast_seq`.
    let on_disk = std::fs::read_to_string(root.join("learned_freq.tsv")).unwrap();
    assert!(
        on_disk.contains("かたかな\t片仮名\t2\t2"),
        "disk={on_disk:?}"
    );
    assert!(on_disk.contains("かたかな\t言葉\t1\t3"), "disk={on_disk:?}");

    let mut reloaded = UserDictionaryStore::open(&root);
    assert_eq!(reloaded.learned_count, 2);
    assert!(reloaded.is_learned("カタカナ", "片仮名"));
    assert!(reloaded.is_learned("かたかな", "言葉"));
    assert!(reloaded.learning_cost_delta("かたかな", "片仮名") < 0);

    // A repeated `(yomi, surface)` line in the file overwrites the
    // earlier stat (last wins) without inflating the entry count.
    std::fs::write(
        root.join("learned_freq.tsv"),
        "かたかな\t語\t1\t5\nかたかな\t語\t3\t9\n",
    )
    .unwrap();
    reloaded.reload_from_disk();
    assert_eq!(reloaded.learned_count, 1);
    // count=3, recency diff 0: -(2600 + 3*350 + 300) = -3950.
    assert_eq!(reloaded.learning_cost_delta("カタカナ", "語"), -3950);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn user_word_pos_uses_tsv_label_for_supported_categories() {
    use crate::ime::mozc_dict::PosRole;

    let mut store = UserDictionaryStore::in_memory();
    store.import_user_tsv(
        "\
あおい\t葵\t人名\n\
まどうしょ\t魔導書\t名詞\n\
てんい\t転移\tサ変名詞\n\
えくす\tエクス\t固有名詞\n\
おうと\t王都\t地名\n\
まどうしぎるど\t魔導士ギルド\t組織\n\
おごそか\t厳か\t形容動詞\n\
そっと\tそっと\t副詞\n\
ああ\tああ\t感動詞\n\
でんか\t殿下\t接尾人名\n\
",
        true,
    );

    let cases = [
        ("あおい", 1921, PosRole::Content),
        ("まどうしょ", 1851, PosRole::Content),
        ("てんい", 1841, PosRole::Content),
        ("えくす", 1920, PosRole::Content),
        ("おうと", 1924, PosRole::Content),
        ("まどうしぎるど", 1929, PosRole::Content),
        ("おごそか", 1931, PosRole::Content),
        ("そっと", 12, PosRole::Content),
        ("ああ", 2591, PosRole::Content),
        ("でんか", 1999, PosRole::Functional),
    ];
    for (yomi, expected_pos, expected_role) in cases {
        let toks = store.lookup_user_exact(yomi);
        assert_eq!(toks.len(), 1, "missing user word for {yomi}");
        assert_eq!(
            (toks[0].lid, toks[0].rid, toks[0].role),
            (expected_pos, expected_pos, expected_role),
            "unexpected POS/role for {yomi}"
        );
    }
}

#[test]
fn learned_oov_prefix_lookup_filters_hiragana_endings_and_supports_long_words() {
    use crate::ime::mozc_dict::PosRole;

    let mut store = UserDictionaryStore::in_memory();
    let long_yomi = "あーくえーてるゔぁーすとめぎどふれあ"; // 18 chars (> old 16-char cap)
    let long_surf = "アークエーテルヴァーストメギドフレア";
    store.record_selection(long_yomi, long_surf);
    store.record_selection("あおい", "葵");
    store.record_selection("あおいが", "葵が");
    store.record_selection("きょうは", "今日は");
    store.record_selection("めぎどふれあを", "メギドフレアを");

    let text = format!("{long_yomi}をはなつ");
    let prefixes = store.lookup_learned_prefixes(&text, 0, 32);
    assert_eq!(prefixes.len(), 1, "expected only long Katakana OOV");
    assert_eq!(prefixes[0].yomi, long_yomi);
    assert_eq!(prefixes[0].surface, long_surf);
    assert_eq!(prefixes[0].lid, 1851);
    assert_eq!(prefixes[0].rid, 1851);
    assert_eq!(prefixes[0].role, PosRole::Content);

    let aoi_prefixes = store.lookup_learned_prefixes("あおいがわらった", 0, 32);
    assert_eq!(
        aoi_prefixes.len(),
        1,
        "full-clause 葵が must not be injected"
    );
    assert_eq!(aoi_prefixes[0].surface, "葵");

    assert!(store
        .lookup_learned_prefixes("きょうはいいてんき", 0, 32)
        .is_empty());
    assert!(store
        .lookup_learned_prefixes("めぎどふれあをとなえた", 0, 32)
        .is_empty());

    // Exact lookup keeps all full-clause overrides (including hiragana-ending ones).
    let exact = store.lookup_learned_exact("きょうは");
    assert_eq!(exact.len(), 1);
    assert_eq!(exact[0].surface, "今日は");
}

#[test]
fn snapshot_complete_learning_save_keeps_dirty_when_selection_races() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "momoji_user_dict_snapshot_test_{}_{}",
        std::process::id(),
        nanos
    ));

    let mut store = UserDictionaryStore::open(&root);
    assert!(store.prepare_learning_save().is_none());

    store.record_selection("かたかな", "片仮名");
    let task = store
        .prepare_learning_save()
        .expect("expected learning save task");
    let revision = task.revision();
    task.execute().unwrap();
    let freq_path = root.join("learned_freq.tsv");
    let text = std::fs::read_to_string(&freq_path).unwrap();
    assert!(
        text.contains("かたかな\t片仮名\t1\t"),
        "snapshot bytes={text:?}"
    );
    assert!(!root.join("learned_bigram.tsv").exists());

    // A selection recorded after the snapshot must survive completion
    // of the older revision.
    store.record_selection("かたかな", "言葉");
    store.complete_learning_save(revision);
    assert!(store.is_learning_dirty());
    assert_ne!(store.learning_revision(), revision);

    // Completing the newest revision clears the flag.
    let revision2 = store
        .prepare_learning_save()
        .expect("expected learning save task")
        .revision();
    assert_ne!(revision2, revision);
    store.complete_learning_save(revision2);
    assert!(!store.is_learning_dirty());
    assert_eq!(store.learning_revision(), revision2);

    // Completing with no intervening selection also clears cleanly.
    store.record_selection("かたかな", "片仮名");
    let revision3 = store
        .prepare_learning_save()
        .expect("expected learning save task")
        .revision();
    store.complete_learning_save(revision3);
    assert!(!store.is_learning_dirty());

    // In-memory stores clear dirty immediately and yield no task.
    let mut memory_store = UserDictionaryStore::in_memory();
    memory_store.record_selection("かたかな", "片仮名");
    assert!(memory_store.prepare_learning_save().is_none());
    assert!(!memory_store.is_learning_dirty());

    drop(store);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn open_record_flush_and_reload_persists_without_tmp() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "momoji_user_dict_test_{}_{}",
        std::process::id(),
        nanos
    ));

    let mut store = UserDictionaryStore::open(&root);
    store.record_selection("カタカナ", "片仮名");
    assert!(store.is_learning_dirty());
    store.flush_learning_now().unwrap();
    assert!(!store.is_learning_dirty());

    let learned_path = root.join("learned_freq.tsv");
    let tmp_path = crate::sys_util::append_path_suffix(&learned_path, ".tmp");
    assert!(learned_path.is_file());
    assert!(!tmp_path.exists());

    let reloaded = UserDictionaryStore::open(&root);
    assert!(reloaded.is_learned("かたかな", "片仮名"));
    assert!(reloaded.learning_cost_delta("かたかな", "片仮名") < 0);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn bigram_record_flush_reload_and_snapshot() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "momoji_user_dict_bigram_test_{}_{}",
        std::process::id(),
        nanos
    ));

    let mut store = UserDictionaryStore::open(&root);
    store.record_bigram_selection("音楽を", "きく", "聴く");
    store.record_bigram_selection("音楽を", "きく", "聴く");
    store.record_bigram_selection("話を", "きく", "聞く");
    // Reject invalid contexts containing tabs or exceeding char cap.
    store.record_bigram_selection("bad\tctx", "きく", "聴く");
    store.record_bigram_selection("", "きく", "聴く");
    assert_eq!(store.bigram_count(), 2);
    assert!(store.is_bigram_learned("音楽を", "きく", "聴く"));
    assert!(store.bigram_cost_delta("音楽を", "きく", "聴く") < 0);
    assert_eq!(store.bigram_cost_delta("別の", "きく", "聴く"), 0);

    let task = store
        .prepare_learning_save()
        .expect("expected bigram save task");
    task.execute().unwrap();
    assert!(!root.join("learned_freq.tsv").exists());
    let bg_text = std::fs::read_to_string(root.join("learned_bigram.tsv")).unwrap();
    assert!(
        bg_text.contains("音楽を\tきく\t聴く\t2\t"),
        "bg={bg_text:?}"
    );
    assert!(bg_text.contains("話を\tきく\t聞く\t1\t"), "bg={bg_text:?}");

    store.flush_learning_now().unwrap();
    assert!(!store.is_learning_dirty());
    assert!(!root.join("learned_freq.tsv").exists());
    assert!(root.join("learned_bigram.tsv").is_file());

    let reloaded = UserDictionaryStore::open(&root);
    assert_eq!(reloaded.bigram_count(), 2);
    assert!(reloaded.is_bigram_learned("音楽を", "きく", "聴く"));
    assert!(reloaded.is_bigram_learned("話を", "きく", "聞く"));
    assert!(reloaded.bigram_cost_delta("音楽を", "きく", "聴く") < 0);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn learned_prefixes_skip_trailing_hiragana_and_japanese_punctuation() {
    let mut store = UserDictionaryStore::in_memory();
    store.record_selection("てんき", "天気。");
    store.record_selection("あおい", "葵」");
    store.record_selection("あおい", "葵』");
    store.record_selection("あおい", "あおい");
    store.record_selection("あおい", "葵");

    let tenki_surfaces: Vec<String> = store
        .lookup_learned_prefixes("てんき", 0, 16)
        .into_iter()
        .map(|t| t.surface)
        .collect();
    assert!(
        tenki_surfaces.is_empty(),
        "expected 天気。 to be rejected, got {tenki_surfaces:?}"
    );

    let aoi_surfaces: Vec<String> = store
        .lookup_learned_prefixes("あおい", 0, 16)
        .into_iter()
        .map(|t| t.surface)
        .collect();
    assert_eq!(aoi_surfaces, vec!["葵"]);
}

#[test]
fn prefix_lookup_respects_max_yomi_char_bounds_across_reload_and_import() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "momoji_user_dict_max_bound_test_{}_{}",
        std::process::id(),
        nanos
    ));
    std::fs::create_dir_all(&root).unwrap();

    let mut store = UserDictionaryStore::open(&root);
    assert_eq!(store.max_user_yomi_chars, 0);
    assert_eq!(store.max_learned_yomi_chars, 0);

    // Import replace with a 5-char reading, then append a 2-char reading.
    store.import_user_tsv("まどうしょ\t魔導書\t名詞\n", true);
    assert_eq!(store.max_user_yomi_chars, 5);
    store.import_user_tsv("あお\t蒼\t名詞\n", false);
    assert_eq!(store.max_user_yomi_chars, 5);
    assert_eq!(store.lookup_user_prefixes("まどうしょを", 0, 32).len(), 1);

    // Replace with a shorter 3-char reading shrinks max_user_yomi_chars.
    store.import_user_tsv("あおい\t葵\t人名\n", true);
    assert_eq!(store.max_user_yomi_chars, 3);
    assert_eq!(store.lookup_user_prefixes("あおいが", 0, 32).len(), 1);
    assert!(store.lookup_user_prefixes("まどうしょを", 0, 32).is_empty());

    // Learned selections update max_learned_yomi_chars and survive reload.
    store.record_selection("ぞるばどす", "ゾルバドス");
    assert_eq!(store.max_learned_yomi_chars, 5);
    assert_eq!(
        store.lookup_learned_prefixes("ぞるばどすを", 0, 32).len(),
        1
    );
    store.flush_learning_now().unwrap();

    let mut reloaded = UserDictionaryStore::open(&root);
    assert_eq!(reloaded.max_learned_yomi_chars, 5);
    assert_eq!(
        reloaded
            .lookup_learned_prefixes("ぞるばどすを", 0, 32)
            .len(),
        1
    );
    // Persisting a shorter learned file resets max_learned_yomi_chars on reload.
    std::fs::write(root.join("learned_freq.tsv"), "あお\t蒼\t1\t1\n").unwrap();
    reloaded.reload_from_disk();
    assert_eq!(reloaded.max_learned_yomi_chars, 2);
    assert_eq!(reloaded.lookup_learned_prefixes("あおい", 0, 32).len(), 1);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn bigram_evicts_oldest_ten_percent_at_capacity() {
    let mut store = UserDictionaryStore::in_memory();
    for i in 0..super::MAX_BIGRAM_ENTRIES + 1 {
        store.record_bigram_selection(&format!("文脈{i}"), "よみ", &format!("語{i}"));
    }
    let evicted = super::MAX_BIGRAM_ENTRIES / 10;
    let expected = super::MAX_BIGRAM_ENTRIES - evicted + 1;
    assert_eq!(store.bigram_count(), expected);
    assert!(!store.is_bigram_learned("文脈0", "よみ", "語0"));
    assert!(store.is_bigram_learned(&format!("文脈{evicted}"), "よみ", &format!("語{evicted}")));
    assert!(store.is_bigram_learned(
        &format!("文脈{}", super::MAX_BIGRAM_ENTRIES),
        "よみ",
        &format!("語{}", super::MAX_BIGRAM_ENTRIES)
    ));
}

#[test]
fn flush_learning_now_error_reports_failing_file_path() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "momoji_user_dict_flush_err_test_{}_{}",
        std::process::id(),
        nanos
    ));
    let mut store = UserDictionaryStore::open(&root);
    let freq_path = root.join("learned_freq.tsv");
    let bigram_path = root.join("learned_bigram.tsv");

    std::fs::create_dir(&freq_path).unwrap();
    store.record_selection("かたかな", "片仮名");
    let err = store.flush_learning_now().unwrap_err();
    assert!(
        err.to_string().contains("learned_freq.tsv"),
        "expected unigram path in error, got: {err}"
    );
    std::fs::remove_dir(&freq_path).unwrap();
    store.flush_learning_now().unwrap();

    std::fs::create_dir(&bigram_path).unwrap();
    store.record_bigram_selection("音楽を", "きく", "聴く");
    let err = store.flush_learning_now().unwrap_err();
    assert!(
        err.to_string().contains("learned_bigram.tsv"),
        "expected bigram path in error, got: {err}"
    );
    std::fs::remove_dir(&bigram_path).unwrap();
    store.flush_learning_now().unwrap();

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn prepare_learning_save_error_reports_failing_file_path() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "momoji_user_dict_prepare_err_test_{}_{}",
        std::process::id(),
        nanos
    ));
    let mut store = UserDictionaryStore::open(&root);
    let freq_path = root.join("learned_freq.tsv");
    let bigram_path = root.join("learned_bigram.tsv");

    std::fs::create_dir(&freq_path).unwrap();
    store.record_selection("かたかな", "片仮名");
    let err = store
        .prepare_learning_save()
        .expect("expected task")
        .execute()
        .unwrap_err();
    assert!(
        err.contains("learned_freq.tsv"),
        "expected unigram path in error, got: {err}"
    );
    std::fs::remove_dir(&freq_path).unwrap();
    store.flush_learning_now().unwrap();

    std::fs::create_dir(&bigram_path).unwrap();
    store.record_bigram_selection("音楽を", "きく", "聴く");
    let err = store
        .prepare_learning_save()
        .expect("expected task")
        .execute()
        .unwrap_err();
    assert!(
        err.contains("learned_bigram.tsv"),
        "expected bigram path in error, got: {err}"
    );
    std::fs::remove_dir(&bigram_path).unwrap();
    store.flush_learning_now().unwrap();

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn mozc_user_dict_max_pos_id_matches_check_table() {
    let max_id = super::MOZC_USER_DICT_POS_CHECKS
        .iter()
        .map(|&(id, _)| id)
        .max()
        .expect("POS check table must be non-empty");
    assert_eq!(super::MOZC_USER_DICT_MAX_POS_ID, max_id);
}
