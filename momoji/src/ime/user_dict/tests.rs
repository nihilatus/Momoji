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
    let mut store = UserDictionaryStore::in_memory();
    store.import_user_tsv("あおい\t葵\t人名\nまどうしょ\t魔導書\t名詞\n", true);

    let person = store.lookup_user_exact("あおい");
    let noun = store.lookup_user_exact("まどうしょ");
    assert_eq!((person[0].lid, person[0].rid), (1921, 1921));
    assert_eq!((noun[0].lid, noun[0].rid), (1851, 1851));
}

#[test]
fn snapshot_complete_learning_save_keeps_dirty_when_selection_races() {
    use super::LearningSaveSnapshot;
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
    assert!(matches!(
        store.snapshot_learning_for_save(),
        LearningSaveSnapshot::Clean
    ));

    store.record_selection("かたかな", "片仮名");
    let (path, revision, bytes) = match store.snapshot_learning_for_save() {
        LearningSaveSnapshot::Ready {
            path,
            revision,
            bytes,
        } => (path, revision, bytes),
        other => panic!("expected Ready snapshot, got {other:?}"),
    };
    assert_eq!(path, root.join("learned_freq.tsv"));
    assert!(
        String::from_utf8_lossy(&bytes).contains("かたかな\t片仮名\t1\t"),
        "snapshot bytes={:?}",
        String::from_utf8_lossy(&bytes)
    );

    // A selection recorded after the snapshot must survive completion
    // of the older revision.
    store.record_selection("かたかな", "言葉");
    store.complete_learning_save(revision);
    assert!(store.is_learning_dirty());
    assert!(store.learning_dirty_since().is_some());

    // Completing the newest revision clears the flag.
    let revision2 = match store.snapshot_learning_for_save() {
        LearningSaveSnapshot::Ready { revision, .. } => revision,
        other => panic!("expected Ready snapshot, got {other:?}"),
    };
    assert_ne!(revision2, revision);
    store.complete_learning_save(revision2);
    assert!(!store.is_learning_dirty());
    assert!(store.learning_dirty_since().is_none());

    // Completing with no intervening selection also clears cleanly.
    store.record_selection("かたかな", "片仮名");
    let revision3 = match store.snapshot_learning_for_save() {
        LearningSaveSnapshot::Ready { revision, .. } => revision,
        other => panic!("expected Ready snapshot, got {other:?}"),
    };
    store.complete_learning_save(revision3);
    assert!(!store.is_learning_dirty());

    // In-memory stores report NoBackingFile and clear explicitly.
    let mut memory_store = UserDictionaryStore::in_memory();
    memory_store.record_selection("かたかな", "片仮名");
    assert!(matches!(
        memory_store.snapshot_learning_for_save(),
        LearningSaveSnapshot::NoBackingFile
    ));
    memory_store.clear_learning_dirty_without_file();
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
