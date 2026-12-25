use super::*;
use crate::lexicon::model::CompositeLexicon;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

struct FixtureEntry<'a> {
    headword: &'a str,
    reading: &'a str,
    brief_note: &'a str,
    definition: &'a str,
    synonym_group_id: Option<u32>,
}

struct FixtureGroup<'a> {
    label: &'a str,
    members: &'a [&'a str],
}

fn push_str(blob: &mut Vec<u8>, s: &str) -> (u32, u32) {
    let off = u32::try_from(blob.len()).expect("fixture blob fits u32");
    let len = u32::try_from(s.len()).expect("fixture string fits u32");
    blob.extend_from_slice(s.as_bytes());
    (off, len)
}

fn build_mmlx_fixture(entries: &[FixtureEntry<'_>], groups: &[FixtureGroup<'_>]) -> Vec<u8> {
    let mut sorted: Vec<&FixtureEntry<'_>> = entries.iter().collect();
    sorted.sort_by(|a, b| {
        a.headword
            .as_bytes()
            .cmp(b.headword.as_bytes())
            .then_with(|| a.reading.as_bytes().cmp(b.reading.as_bytes()))
    });

    let mut reading_order: Vec<u32> = (0..sorted.len() as u32).collect();
    reading_order.sort_by(|&ia, &ib| {
        let a = sorted[ia as usize];
        let b = sorted[ib as usize];
        a.reading
            .as_bytes()
            .cmp(b.reading.as_bytes())
            .then_with(|| a.headword.as_bytes().cmp(b.headword.as_bytes()))
    });

    let mut blob = Vec::new();
    let mut entry_table = Vec::new();
    for entry in &sorted {
        let (h_off, h_len) = push_str(&mut blob, entry.headword);
        let (r_off, r_len) = push_str(&mut blob, entry.reading);
        let (b_off, b_len) = push_str(&mut blob, entry.brief_note);
        let (d_off, d_len) = push_str(&mut blob, entry.definition);
        let group = entry.synonym_group_id.unwrap_or(NO_SYNONYM_GROUP);
        for v in [
            h_off, h_len, r_off, r_len, b_off, b_len, d_off, d_len, group,
        ] {
            entry_table.extend_from_slice(&v.to_le_bytes());
        }
    }

    let mut reading_table = Vec::new();
    for idx in reading_order {
        reading_table.extend_from_slice(&idx.to_le_bytes());
    }

    let mut group_table = Vec::new();
    let mut member_table = Vec::new();
    let mut member_cursor = 0u32;
    for group in groups {
        let (l_off, l_len) = push_str(&mut blob, group.label);
        let member_count = u32::try_from(group.members.len()).expect("fixture member count");
        for v in [l_off, l_len, member_cursor, member_count] {
            group_table.extend_from_slice(&v.to_le_bytes());
        }
        for member in group.members {
            let (m_off, m_len) = push_str(&mut blob, member);
            member_table.extend_from_slice(&m_off.to_le_bytes());
            member_table.extend_from_slice(&m_len.to_le_bytes());
        }
        member_cursor += member_count;
    }

    let mut out = Vec::with_capacity(
        HEADER_BYTES
            + entry_table.len()
            + reading_table.len()
            + group_table.len()
            + member_table.len()
            + blob.len(),
    );
    out.extend_from_slice(LEXICON_MAGIC);
    out.extend_from_slice(&LEXICON_VERSION.to_le_bytes());
    out.extend_from_slice(&(sorted.len() as u32).to_le_bytes());
    out.extend_from_slice(&(groups.len() as u32).to_le_bytes());
    out.extend_from_slice(&member_cursor.to_le_bytes());
    out.extend_from_slice(&(blob.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // flags
    out.extend_from_slice(&0u32.to_le_bytes()); // reserved
    out.extend_from_slice(&entry_table);
    out.extend_from_slice(&reading_table);
    out.extend_from_slice(&group_table);
    out.extend_from_slice(&member_table);
    out.extend_from_slice(&blob);
    out
}

fn sample_fixture_bytes() -> Vec<u8> {
    let entries = [
        FixtureEntry {
            headword: "測る",
            reading: "はかる",
            brief_note: "store:長さ・面積",
            definition: "物差しや機器で長さ・高さ・面積を調べる。",
            synonym_group_id: Some(0),
        },
        FixtureEntry {
            headword: "計る",
            reading: "はかる",
            brief_note: "store:時間・数量",
            definition: "時間・数・費用を算定する。",
            synonym_group_id: Some(0),
        },
        FixtureEntry {
            headword: "静寂",
            reading: "せいじゃく",
            brief_note: "ものおとが絶えた静けさ",
            definition: "物音一つなく静まり返った状態。",
            synonym_group_id: Some(1),
        },
        FixtureEntry {
            headword: "測る",
            reading: "そくる",
            brief_note: "別読みテスト",
            definition: "同一見出し語の複数読み確認用。",
            synonym_group_id: None,
        },
    ];
    let groups = [
        FixtureGroup {
            label: "はかる（測定系）",
            members: &["測る", "計る", "量る"],
        },
        FixtureGroup {
            label: "静けさ",
            members: &["静寂", "寂寞", "無音"],
        },
    ];
    build_mmlx_fixture(&entries, &groups)
}

fn unique_temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "momoji_lexicon_{tag}_{}_{}",
        std::process::id(),
        nanos
    ))
}

#[test]
fn in_memory_mmlx_supports_entries_reading_notes_and_synonyms() {
    let store = LexiconStore::from_bytes(sample_fixture_bytes()).expect("valid MMLX");
    assert_eq!(store.entry_count(), 4);
    assert_eq!(store.synonym_group_count(), 2);

    assert_eq!(
        store.lookup_brief_note("はかる", "測る").as_deref(),
        Some("store:長さ・面積")
    );
    assert_eq!(
        store.lookup_brief_note("はかる", "計る").as_deref(),
        Some("store:時間・数量")
    );
    assert_eq!(store.lookup_brief_note("はかる", "ない語"), None);

    let entries = store.lookup_entries("測る");
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().any(|e| e.reading == "はかる"));
    assert!(entries.iter().any(|e| e.reading == "そくる"));

    let by_reading = store.lookup_by_reading("はかる");
    assert_eq!(by_reading.len(), 2);
    assert!(by_reading.iter().any(|e| e.headword == "測る"));
    assert!(by_reading.iter().any(|e| e.headword == "計る"));

    let synonyms = store.lookup_synonyms("静寂");
    assert_eq!(synonyms.len(), 1);
    assert_eq!(synonyms[0].group_id, 1);
    assert_eq!(synonyms[0].label, "静けさ");
    assert_eq!(synonyms[0].members, vec!["静寂", "寂寞", "無音"]);
}

#[test]
fn mmap_open_and_optional_loading_roundtrip_and_composite_fallback() {
    let base = unique_temp_dir("mmap");
    fs::create_dir_all(&base).unwrap();

    // Missing optional lexicon returns Ok(None) cleanly.
    assert!(LexiconStore::open_optional(&base).unwrap().is_none());

    let asset_path = AssetId::LexiconDict.path_under_base(&base);
    fs::create_dir_all(asset_path.parent().unwrap()).unwrap();
    fs::write(&asset_path, sample_fixture_bytes()).unwrap();

    let store = LexiconStore::open_optional(&base)
        .unwrap()
        .expect("optional lexicon should open when present");
    let composite = CompositeLexicon::new(Some(store));

    // Store overrides static brief note on hit.
    assert_eq!(
        composite.lookup_brief_note("はかる", "測る").as_deref(),
        Some("store:長さ・面積")
    );
    // Static homophone table remains fallback on miss.
    assert_eq!(
        composite.lookup_brief_note("ほしょう", "保障").as_deref(),
        Some("権利・生活・安全を守る")
    );
    assert_eq!(composite.lookup_synonyms("測る").len(), 1);
    assert!(!composite.lookup_entries("保障").is_empty());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn rejects_corrupt_headers_overflows_and_truncation() {
    assert!(checked_layout_add(usize::MAX, 1).is_err());
    assert!(checked_layout_add(isize::MAX as usize, 1).is_err());
    assert!(checked_layout_mul(usize::MAX, 2).is_err());
    assert!(u32_to_safe_usize(0).is_ok());

    let valid = sample_fixture_bytes();

    let mut bad_magic = valid.clone();
    bad_magic[0..4].copy_from_slice(b"XXXX");
    assert!(LexiconStore::from_bytes(bad_magic).is_err());

    let mut bad_version = valid.clone();
    bad_version[4..8].copy_from_slice(&2u32.to_le_bytes());
    assert!(LexiconStore::from_bytes(bad_version).is_err());

    let mut bad_flags = valid.clone();
    bad_flags[24..28].copy_from_slice(&1u32.to_le_bytes());
    assert!(LexiconStore::from_bytes(bad_flags).is_err());

    let mut overflow_entries = vec![0u8; HEADER_BYTES];
    overflow_entries[0..4].copy_from_slice(LEXICON_MAGIC);
    overflow_entries[4..8].copy_from_slice(&LEXICON_VERSION.to_le_bytes());
    overflow_entries[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(LexiconStore::from_bytes(overflow_entries).is_err());

    assert!(LexiconStore::from_bytes(valid[..HEADER_BYTES - 1].to_vec()).is_err());
    assert!(LexiconStore::from_bytes(valid[..valid.len() - 1].to_vec()).is_err());
}

#[test]
fn malformed_offsets_and_invalid_utf8_never_panic() {
    let entries = [FixtureEntry {
        headword: "測る",
        reading: "はかる",
        brief_note: "長さ",
        definition: "定義",
        synonym_group_id: Some(0),
    }];
    let groups = [FixtureGroup {
        label: "測定",
        members: &["測る"],
    }];
    let valid = build_mmlx_fixture(&entries, &groups);

    // Out-of-bounds string offset in entry 0.
    let mut bad_str_off = valid.clone();
    bad_str_off[HEADER_BYTES..HEADER_BYTES + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    let store = LexiconStore::from_bytes(bad_str_off).expect("header still valid");
    assert!(store.lookup_entries("測る").is_empty());
    assert!(store.lookup_by_reading("はかる").is_empty());
    assert_eq!(store.lookup_brief_note("はかる", "測る"), None);

    // Out-of-bounds reading index.
    let reading_off = HEADER_BYTES + ENTRY_STRIDE;
    let mut bad_reading_idx = valid.clone();
    bad_reading_idx[reading_off..reading_off + 4].copy_from_slice(&99u32.to_le_bytes());
    let store = LexiconStore::from_bytes(bad_reading_idx).expect("header still valid");
    assert!(store.lookup_by_reading("はかる").is_empty());

    // Out-of-bounds synonym group ID and member range.
    let mut bad_group_id = valid.clone();
    bad_group_id[HEADER_BYTES + 32..HEADER_BYTES + 36].copy_from_slice(&5u32.to_le_bytes());
    let store = LexiconStore::from_bytes(bad_group_id).expect("header still valid");
    assert!(store.lookup_entries("測る").is_empty());
    assert!(store.lookup_synonyms("測る").is_empty());

    let group_off = HEADER_BYTES + ENTRY_STRIDE + READING_INDEX_STRIDE;
    let mut bad_member_range = valid.clone();
    bad_member_range[group_off + 8..group_off + 12].copy_from_slice(&10u32.to_le_bytes());
    let store = LexiconStore::from_bytes(bad_member_range).expect("header still valid");
    assert!(store.lookup_synonyms("測る").is_empty());

    // Corrupt UTF-8 bytes in non-key fields while keeping headword/reading valid
    // so lookup actually hits entry 0 and enters `decode_entry` / `blob_str`.
    let blob_off = HEADER_BYTES
        + ENTRY_STRIDE
        + READING_INDEX_STRIDE
        + SYNONYM_GROUP_STRIDE
        + SYNONYM_MEMBER_STRIDE;
    let brief_off = read_u32_in(&valid, HEADER_BYTES + 16).unwrap() as usize;
    let mut bad_brief_utf8 = valid.clone();
    bad_brief_utf8[blob_off + brief_off] = 0xFF;
    let store = LexiconStore::from_bytes(bad_brief_utf8).expect("header still valid");
    assert_eq!(
        store.entry_key_bytes(0),
        Some(("測る".as_bytes(), "はかる".as_bytes()))
    );
    assert!(store.decode_entry(0).is_none());
    assert!(store.lookup_entries("測る").is_empty());
    assert!(store.lookup_by_reading("はかる").is_empty());
    assert_eq!(store.lookup_brief_note("はかる", "測る"), None);

    let def_off = read_u32_in(&valid, HEADER_BYTES + 24).unwrap() as usize;
    let mut bad_def_utf8 = valid;
    bad_def_utf8[blob_off + def_off] = 0xFF;
    let store = LexiconStore::from_bytes(bad_def_utf8).expect("header still valid");
    assert_eq!(
        store.entry_key_bytes(0),
        Some(("測る".as_bytes(), "はかる".as_bytes()))
    );
    assert!(store.decode_entry(0).is_none());
    assert!(store.lookup_entries("測る").is_empty());
    assert!(store.lookup_synonyms("測る").is_empty());
}

#[test]
fn u32_to_safe_usize_enforces_32bit_isize_limit() {
    const MAX_ISIZE_32: usize = 0x7FFF_FFFF;
    assert_eq!(
        u32_to_safe_usize_with_limit(0x7FFF_FFFF, MAX_ISIZE_32).unwrap(),
        0x7FFF_FFFF
    );
    assert_eq!(
        u32_to_safe_usize_with_limit(0x8000_0000, MAX_ISIZE_32)
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        u32_to_safe_usize_with_limit(u32::MAX, MAX_ISIZE_32)
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );

    #[cfg(target_pointer_width = "32")]
    {
        assert_eq!(u32_to_safe_usize(0x7FFF_FFFF).unwrap(), 0x7FFF_FFFF);
        assert_eq!(
            u32_to_safe_usize(0x8000_0000).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            u32_to_safe_usize(u32::MAX).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}

#[test]
fn blob_str_rejects_invalid_utf8_and_out_of_bounds_ranges() {
    let entries = [FixtureEntry {
        headword: "測る",
        reading: "はかる",
        brief_note: "長さ",
        definition: "定義",
        synonym_group_id: Some(0),
    }];
    let groups = [FixtureGroup {
        label: "測定",
        members: &["測る"],
    }];
    let mut bytes = build_mmlx_fixture(&entries, &groups);
    let h_off = read_u32_in(&bytes, HEADER_BYTES).unwrap();
    let h_len = read_u32_in(&bytes, HEADER_BYTES + 4).unwrap();
    let b_off = read_u32_in(&bytes, HEADER_BYTES + 16).unwrap();
    let b_len = read_u32_in(&bytes, HEADER_BYTES + 20).unwrap();
    let blob_off = HEADER_BYTES
        + ENTRY_STRIDE
        + READING_INDEX_STRIDE
        + SYNONYM_GROUP_STRIDE
        + SYNONYM_MEMBER_STRIDE;
    bytes[blob_off + b_off as usize] = 0xFF;

    let store = LexiconStore::from_bytes(bytes).expect("header still valid");
    assert_eq!(store.blob_str(h_off, h_len), Some("測る"));
    assert!(store.blob_slice(b_off, b_len).is_some());
    assert_eq!(store.blob_str(b_off, b_len), None);
    assert_eq!(store.blob_str(u32::MAX, 1), None);
}
