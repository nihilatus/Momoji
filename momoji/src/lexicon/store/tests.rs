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
}

struct FixtureMember<'a> {
    surface: &'a str,
    reading: &'a str,
    usage: &'a str,
}

struct FixtureGroup<'a> {
    label: &'a str,
    usage_notes: &'a str,
    members: &'a [FixtureMember<'a>],
}

fn push_str(blob: &mut Vec<u8>, s: &str) -> (u32, u32) {
    let off = u32::try_from(blob.len()).expect("fixture blob fits u32");
    let len = u32::try_from(s.len()).expect("fixture string fits u32");
    blob.extend_from_slice(s.as_bytes());
    (off, len)
}

fn build_mmlx_v2_fixture(
    entries: &[FixtureEntry<'_>],
    groups: &[FixtureGroup<'_>],
    links: &[(&str, u32)],
) -> Vec<u8> {
    let mut sorted_entries: Vec<&FixtureEntry<'_>> = entries.iter().collect();
    sorted_entries.sort_by(|a, b| {
        a.headword
            .as_bytes()
            .cmp(b.headword.as_bytes())
            .then_with(|| a.reading.as_bytes().cmp(b.reading.as_bytes()))
    });

    let mut reading_order: Vec<u32> = (0..sorted_entries.len() as u32).collect();
    reading_order.sort_by(|&ia, &ib| {
        let a = sorted_entries[ia as usize];
        let b = sorted_entries[ib as usize];
        a.reading
            .as_bytes()
            .cmp(b.reading.as_bytes())
            .then_with(|| a.headword.as_bytes().cmp(b.headword.as_bytes()))
    });

    let mut sorted_links: Vec<(&str, u32)> = links.to_vec();
    sorted_links.sort_by(|a, b| {
        a.0.as_bytes()
            .cmp(b.0.as_bytes())
            .then_with(|| a.1.cmp(&b.1))
    });

    let mut blob = Vec::new();
    let mut entry_table = Vec::new();
    for entry in &sorted_entries {
        let (h_off, h_len) = push_str(&mut blob, entry.headword);
        let (r_off, r_len) = push_str(&mut blob, entry.reading);
        let (b_off, b_len) = push_str(&mut blob, entry.brief_note);
        let (d_off, d_len) = push_str(&mut blob, entry.definition);
        for v in [h_off, h_len, r_off, r_len, b_off, b_len, d_off, d_len] {
            entry_table.extend_from_slice(&v.to_le_bytes());
        }
    }

    let mut reading_table = Vec::new();
    for idx in reading_order {
        reading_table.extend_from_slice(&idx.to_le_bytes());
    }

    let mut link_table = Vec::new();
    for (hw, group_id) in &sorted_links {
        let (h_off, h_len) = push_str(&mut blob, hw);
        for v in [h_off, h_len, *group_id] {
            link_table.extend_from_slice(&v.to_le_bytes());
        }
    }

    let mut group_table = Vec::new();
    let mut member_table = Vec::new();
    let mut member_cursor = 0u32;
    for group in groups {
        let (l_off, l_len) = push_str(&mut blob, group.label);
        let (u_off, u_len) = push_str(&mut blob, group.usage_notes);
        let member_count = u32::try_from(group.members.len()).expect("fixture member count");
        for v in [l_off, l_len, u_off, u_len, member_cursor, member_count] {
            group_table.extend_from_slice(&v.to_le_bytes());
        }
        for member in group.members {
            let (s_off, s_len) = push_str(&mut blob, member.surface);
            let (r_off, r_len) = push_str(&mut blob, member.reading);
            let (us_off, us_len) = push_str(&mut blob, member.usage);
            for v in [s_off, s_len, r_off, r_len, us_off, us_len] {
                member_table.extend_from_slice(&v.to_le_bytes());
            }
        }
        member_cursor += member_count;
    }

    let mut out = Vec::with_capacity(
        HEADER_BYTES
            + entry_table.len()
            + reading_table.len()
            + link_table.len()
            + group_table.len()
            + member_table.len()
            + blob.len(),
    );
    out.extend_from_slice(LEXICON_MAGIC);
    out.extend_from_slice(&LEXICON_VERSION.to_le_bytes());
    out.extend_from_slice(&(sorted_entries.len() as u32).to_le_bytes());
    out.extend_from_slice(&(groups.len() as u32).to_le_bytes());
    out.extend_from_slice(&member_cursor.to_le_bytes());
    out.extend_from_slice(&(sorted_links.len() as u32).to_le_bytes());
    out.extend_from_slice(&(blob.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // flags
    out.extend_from_slice(&0u32.to_le_bytes()); // reserved0
    out.extend_from_slice(&0u32.to_le_bytes()); // reserved1
    out.extend_from_slice(&entry_table);
    out.extend_from_slice(&reading_table);
    out.extend_from_slice(&link_table);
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
            brief_note: "",
            definition: "第一義（短注なし）。",
        },
        FixtureEntry {
            headword: "測る",
            reading: "はかる",
            brief_note: "store:長さ・面積",
            definition: "物差しや機器で長さ・高さ・面積を調べる。",
        },
        FixtureEntry {
            headword: "計る",
            reading: "はかる",
            brief_note: "store:時間・数量",
            definition: "時間・数・費用を算定する。",
        },
        FixtureEntry {
            headword: "静寂",
            reading: "せいじゃく",
            brief_note: "ものおとが絶えた静けさ",
            definition: "物音一つなく静まり返った状態。",
        },
        FixtureEntry {
            headword: "測る",
            reading: "そくる",
            brief_note: "別読みテスト",
            definition: "同一見出し語の複数読み確認用。",
        },
    ];
    let g0_members = [
        FixtureMember {
            surface: "測る",
            reading: "はかる",
            usage: "▽長さを測る",
        },
        FixtureMember {
            surface: "計る",
            reading: "はかる",
            usage: "▽時間を計る",
        },
        FixtureMember {
            surface: "量る",
            reading: "はかる",
            usage: "▽重さを量る",
        },
    ];
    let g1_members = [
        FixtureMember {
            surface: "静寂",
            reading: "",
            usage: "▽夜の静寂",
        },
        FixtureMember {
            surface: "寂寞",
            reading: "",
            usage: "▽寂寞たる荒野",
        },
        FixtureMember {
            surface: "無音",
            reading: "",
            usage: "",
        },
    ];
    let g2_members = [
        FixtureMember {
            surface: "測る",
            reading: "はかる",
            usage: "▽距離を測る",
        },
        FixtureMember {
            surface: "測定",
            reading: "そくてい",
            usage: "▽測定する",
        },
    ];
    let groups = [
        FixtureGroup {
            label: "はかる（測定系）",
            usage_notes: "1. 「測る」は長さ・高さなどに使う。",
            members: &g0_members,
        },
        FixtureGroup {
            label: "静けさ",
            usage_notes: "1. 「静寂」は音のない静けさ。",
            members: &g1_members,
        },
        FixtureGroup {
            label: "計測・数値化",
            usage_notes: "1. 「測定」は改まった表現。",
            members: &g2_members,
        },
    ];
    let links = [
        ("測る", 0),
        ("計る", 0),
        ("静寂", 1),
        ("測る", 2),
        ("測る", 2), // duplicate link should deduplicate on lookup
        ("辞書外語", 1),
    ];
    build_mmlx_v2_fixture(&entries, &groups, &links)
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
fn in_memory_mmlx_v2_supports_duplicate_entries_reading_notes_and_multi_group_synonyms() {
    let store = LexiconStore::from_bytes(sample_fixture_bytes()).expect("valid MMLX v2");
    assert_eq!(store.entry_count(), 5);
    assert_eq!(store.synonym_group_count(), 3);
    assert_eq!(store.headword_syn_count(), 6);
    assert!(store.entry_headword_and_reading(0).is_some());
    assert!(store.entry_headword_and_reading(99).is_none());

    // Skips empty brief_note on duplicate (headword, reading) and returns first non-empty.
    assert_eq!(
        store.lookup_brief_note("はかる", "測る").as_deref(),
        Some("store:長さ・面積")
    );
    assert_eq!(
        store.lookup_brief_note("はかる", "計る").as_deref(),
        Some("store:時間・数量")
    );
    assert_eq!(store.lookup_brief_note("はかる", "ない語"), None);

    // Preserves duplicate (headword, reading) entries plus distinct readings.
    let entries = store.lookup_entries("測る");
    assert_eq!(entries.len(), 3);
    assert_eq!(entries.iter().filter(|e| e.reading == "はかる").count(), 2);
    assert_eq!(entries.iter().filter(|e| e.reading == "そくる").count(), 1);

    let by_reading = store.lookup_by_reading("はかる");
    assert_eq!(by_reading.len(), 3);
    assert!(by_reading.iter().any(|e| e.headword == "測る"));
    assert!(by_reading.iter().any(|e| e.headword == "計る"));

    // Multi-group lookup and duplicate link deduplication.
    let hakaru_syns = store.lookup_synonyms("測る");
    assert_eq!(hakaru_syns.len(), 2);
    assert_eq!(hakaru_syns[0].group_id, 0);
    assert_eq!(hakaru_syns[0].label, "はかる（測定系）");
    assert_eq!(
        hakaru_syns[0].usage_notes,
        "1. 「測る」は長さ・高さなどに使う。"
    );
    assert_eq!(hakaru_syns[0].members.len(), 3);
    assert_eq!(hakaru_syns[0].members[0].reading, "はかる");
    assert_eq!(hakaru_syns[0].members[0].usage, "▽長さを測る");
    assert_eq!(hakaru_syns[1].group_id, 2);

    // Word only in thesaurus (no dictionary entry).
    assert!(store.lookup_entries("辞書外語").is_empty());
    let ext_syns = store.lookup_synonyms("辞書外語");
    assert_eq!(ext_syns.len(), 1);
    assert_eq!(ext_syns[0].group_id, 1);
    assert_eq!(ext_syns[0].members[1].surface, "寂寞");
}

#[test]
fn mmap_open_and_optional_loading_roundtrip_and_composite_fallback() {
    let base = unique_temp_dir("mmap");
    fs::create_dir_all(&base).unwrap();

    assert!(LexiconStore::open_optional(&base).unwrap().is_none());

    let asset_path = AssetId::LexiconDict.path_under_base(&base);
    fs::create_dir_all(asset_path.parent().unwrap()).unwrap();
    fs::write(&asset_path, sample_fixture_bytes()).unwrap();

    let store = LexiconStore::open_optional(&base)
        .unwrap()
        .expect("optional lexicon should open when present");
    let composite = CompositeLexicon::new(Some(store));

    assert_eq!(
        composite.lookup_brief_note("はかる", "測る").as_deref(),
        Some("store:長さ・面積")
    );
    assert_eq!(
        composite.lookup_brief_note("ほしょう", "保障").as_deref(),
        Some("権利・生活・安全を守る")
    );
    assert_eq!(composite.lookup_synonyms("測る").len(), 2);
    assert!(!composite.lookup_entries("保障").is_empty());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn rejects_corrupt_headers_wrong_versions_overflows_and_truncation() {
    assert!(checked_layout_add(usize::MAX, 1).is_err());
    assert!(checked_layout_add(isize::MAX as usize, 1).is_err());
    assert!(checked_layout_mul(usize::MAX, 2).is_err());
    assert!(u32_to_safe_usize(0).is_ok());

    let valid = sample_fixture_bytes();

    let mut bad_magic = valid.clone();
    bad_magic[0..4].copy_from_slice(b"XXXX");
    assert!(LexiconStore::from_bytes(bad_magic).is_err());

    for wrong_ver in [1u32, 3u32] {
        let mut bad_version = valid.clone();
        bad_version[4..8].copy_from_slice(&wrong_ver.to_le_bytes());
        assert!(LexiconStore::from_bytes(bad_version).is_err());
    }

    for field_off in [28usize, 32, 36] {
        let mut bad_flags = valid.clone();
        bad_flags[field_off..field_off + 4].copy_from_slice(&1u32.to_le_bytes());
        assert!(LexiconStore::from_bytes(bad_flags).is_err());
    }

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
    }];
    let members = [FixtureMember {
        surface: "測る",
        reading: "はかる",
        usage: "例",
    }];
    let groups = [FixtureGroup {
        label: "測定",
        usage_notes: "注",
        members: &members,
    }];
    let links = [("測る", 0)];
    let valid = build_mmlx_v2_fixture(&entries, &groups, &links);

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

    // Out-of-bounds synonym group ID in headword_syn link.
    let link_off = reading_off + READING_INDEX_STRIDE;
    let mut bad_group_id = valid.clone();
    bad_group_id[link_off + 8..link_off + 12].copy_from_slice(&5u32.to_le_bytes());
    let store = LexiconStore::from_bytes(bad_group_id).expect("header still valid");
    assert!(store.lookup_synonyms("測る").is_empty());

    // Out-of-bounds member range in group 0.
    let group_off = link_off + HEADWORD_SYN_STRIDE;
    let mut bad_member_range = valid.clone();
    bad_member_range[group_off + 16..group_off + 20].copy_from_slice(&10u32.to_le_bytes());
    let store = LexiconStore::from_bytes(bad_member_range).expect("header still valid");
    assert!(store.lookup_synonyms("測る").is_empty());

    // Corrupt UTF-8 bytes in brief_note and definition.
    let blob_off = group_off + SYNONYM_GROUP_STRIDE + SYNONYM_MEMBER_STRIDE;
    let brief_off = read_u32_in(&valid, HEADER_BYTES + 16).unwrap() as usize;
    let mut bad_brief_utf8 = valid.clone();
    bad_brief_utf8[blob_off + brief_off] = 0xFF;
    let store = LexiconStore::from_bytes(bad_brief_utf8).expect("header still valid");
    assert!(store.decode_entry(0).is_none());
    assert!(store.lookup_entries("測る").is_empty());
    assert!(store.lookup_by_reading("はかる").is_empty());
    assert_eq!(store.lookup_brief_note("はかる", "測る"), None);

    let def_off = read_u32_in(&valid, HEADER_BYTES + 24).unwrap() as usize;
    let mut bad_def_utf8 = valid;
    bad_def_utf8[blob_off + def_off] = 0xFF;
    let store = LexiconStore::from_bytes(bad_def_utf8).expect("header still valid");
    assert!(store.decode_entry(0).is_none());
    assert!(store.lookup_entries("測る").is_empty());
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
    }];
    let members = [FixtureMember {
        surface: "測る",
        reading: "はかる",
        usage: "例",
    }];
    let groups = [FixtureGroup {
        label: "測定",
        usage_notes: "注",
        members: &members,
    }];
    let mut bytes = build_mmlx_v2_fixture(&entries, &groups, &[("測る", 0)]);
    let h_off = read_u32_in(&bytes, HEADER_BYTES).unwrap();
    let h_len = read_u32_in(&bytes, HEADER_BYTES + 4).unwrap();
    let b_off = read_u32_in(&bytes, HEADER_BYTES + 16).unwrap();
    let b_len = read_u32_in(&bytes, HEADER_BYTES + 20).unwrap();
    let blob_off = HEADER_BYTES
        + ENTRY_STRIDE
        + READING_INDEX_STRIDE
        + HEADWORD_SYN_STRIDE
        + SYNONYM_GROUP_STRIDE
        + SYNONYM_MEMBER_STRIDE;
    bytes[blob_off + b_off as usize] = 0xFF;

    let store = LexiconStore::from_bytes(bytes).expect("header still valid");
    assert_eq!(store.blob_str(h_off, h_len), Some("測る"));
    assert!(store.blob_slice(b_off, b_len).is_some());
    assert_eq!(store.blob_str(b_off, b_len), None);
    assert_eq!(store.blob_str(u32::MAX, 1), None);
}
