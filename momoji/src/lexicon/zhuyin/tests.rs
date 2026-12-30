use super::*;
use crate::assets::{ZHUYIN_MAGIC, ZHUYIN_VERSION};
use crate::kernel::KeyCode;

type TestEntry<'a> = (&'a str, &'a str, u16, u8);
type TestSkeleton<'a> = (&'a str, &'a [TestEntry<'a>]);

fn build_mmzy_fixture(
    buckets: &[(u32, &[(char, u16)])],
    skeletons: &[TestSkeleton<'_>],
) -> Vec<u8> {
    let mut sorted_buckets: Vec<(u32, &[(char, u16)])> = buckets.to_vec();
    sorted_buckets.sort_by_key(|(k, _)| *k);
    let mut sorted_skels: Vec<TestSkeleton<'_>> = skeletons.to_vec();
    sorted_skels.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));

    let mut sec1 = Vec::new();
    let mut sec2 = Vec::new();
    let mut kanji_cursor = 0u32;
    for (key, items) in &sorted_buckets {
        sec1.extend_from_slice(&key.to_le_bytes());
        sec1.extend_from_slice(&kanji_cursor.to_le_bytes());
        sec1.extend_from_slice(&(items.len() as u32).to_le_bytes());
        for &(ch, weight) in *items {
            sec2.extend_from_slice(&(ch as u32).to_le_bytes());
            sec2.extend_from_slice(&weight.to_le_bytes());
            sec2.extend_from_slice(&0u16.to_le_bytes());
            kanji_cursor += 1;
        }
    }

    let mut blob = Vec::new();
    let mut intern = |s: &str| -> (u32, u32) {
        let off = blob.len() as u32;
        blob.extend_from_slice(s.as_bytes());
        (off, s.len() as u32)
    };
    let mut sec3 = Vec::new();
    let mut sec4 = Vec::new();
    let mut entry_cursor = 0u32;
    for (skel, entries) in &sorted_skels {
        let (so, sl) = intern(skel);
        sec3.extend_from_slice(&so.to_le_bytes());
        sec3.extend_from_slice(&sl.to_le_bytes());
        sec3.extend_from_slice(&entry_cursor.to_le_bytes());
        sec3.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        for &(surf, read, rank, flags) in *entries {
            let (sfo, sfl) = intern(surf);
            let (rdo, rdl) = intern(read);
            sec4.extend_from_slice(&sfo.to_le_bytes());
            sec4.extend_from_slice(&sfl.to_le_bytes());
            sec4.extend_from_slice(&rdo.to_le_bytes());
            sec4.extend_from_slice(&rdl.to_le_bytes());
            sec4.extend_from_slice(&rank.to_le_bytes());
            sec4.push(flags);
            sec4.push(0);
            entry_cursor += 1;
        }
    }

    let mut out = Vec::new();
    out.extend_from_slice(ZHUYIN_MAGIC);
    out.extend_from_slice(&ZHUYIN_VERSION.to_le_bytes());
    out.extend_from_slice(&(sorted_buckets.len() as u32).to_le_bytes());
    out.extend_from_slice(&kanji_cursor.to_le_bytes());
    out.extend_from_slice(&(sorted_skels.len() as u32).to_le_bytes());
    out.extend_from_slice(&entry_cursor.to_le_bytes());
    out.extend_from_slice(&(blob.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&sec1);
    out.extend_from_slice(&sec2);
    out.extend_from_slice(&sec3);
    out.extend_from_slice(&sec4);
    out.extend_from_slice(&blob);
    out
}

#[test]
fn syllable_pack_parse_format_and_validation_round_trip() {
    for &(input, expected_tone, expected_fmt) in &[
        ("ㄘㄨㄟˋ", 4u8, "ㄘㄨㄟˋ"),
        ("ㄖㄨㄛˋ", 4u8, "ㄖㄨㄛˋ"),
        ("ㄨㄟˊ", 2u8, "ㄨㄟˊ"),
        ("ㄧ", 1u8, "ㄧ"),
        ("ㄉㄜ˙", 5u8, "ㄉㄜ˙"),
        ("˙ㄉㄜ", 5u8, "ㄉㄜ˙"),
        ("ㄓ", 1u8, "ㄓ"),
        ("ㄦˇ", 3u8, "ㄦˇ"),
    ] {
        let (base, tone) = parse_zhuyin_str(input).unwrap_or_else(|| panic!("parse {input}"));
        assert_eq!(tone, expected_tone, "{input}");
        assert_eq!(format_zhuyin(base, tone), expected_fmt, "{input}");
        let (i, m, f) = unpack_base_syllable(base);
        assert_eq!(pack_base_syllable(i, m, f), base);
        assert!(is_valid_base_syllable(base));
    }
    assert_eq!(parse_zhuyin_str("ㄅㄩ"), None);
    assert_eq!(parse_zhuyin_str("ㄅ"), None);
    assert_eq!(parse_zhuyin_str(""), None);
    assert_eq!(kanji_skeleton("堂々たる"), "堂堂");
    assert_eq!(kanji_skeleton("受け入れる"), "受入");
    assert_eq!(kanji_skeleton("脆弱"), "脆弱");
}

#[test]
fn daqian_composer_covers_all_keys_slot_overwrite_and_tone_drop_backspace() {
    let all_keys = [
        KeyCode::Num1,
        KeyCode::Num2,
        KeyCode::Num3,
        KeyCode::Num4,
        KeyCode::Num5,
        KeyCode::Num6,
        KeyCode::Num7,
        KeyCode::Num8,
        KeyCode::Num9,
        KeyCode::Num0,
        KeyCode::Minus,
        KeyCode::Q,
        KeyCode::W,
        KeyCode::E,
        KeyCode::R,
        KeyCode::T,
        KeyCode::Y,
        KeyCode::U,
        KeyCode::I,
        KeyCode::O,
        KeyCode::P,
        KeyCode::A,
        KeyCode::S,
        KeyCode::D,
        KeyCode::F,
        KeyCode::G,
        KeyCode::H,
        KeyCode::J,
        KeyCode::K,
        KeyCode::L,
        KeyCode::Semicolon,
        KeyCode::Z,
        KeyCode::X,
        KeyCode::C,
        KeyCode::V,
        KeyCode::B,
        KeyCode::N,
        KeyCode::M,
        KeyCode::Comma,
        KeyCode::Period,
        KeyCode::Slash,
        KeyCode::Space,
    ];
    assert_eq!(all_keys.len(), 42);
    for key in all_keys {
        assert!(map_daqian_key(key).is_some(), "missing Daqian key {key:?}");
    }

    let mut composer = DaqianComposer::new();
    // ㄘ (H) + ㄨ (J) + ㄟ (O) + 4th tone (Num4)
    assert!(composer.feed_key(KeyCode::H));
    assert!(composer.feed_key(KeyCode::J));
    assert!(composer.feed_key(KeyCode::O));
    assert_eq!(composer.display_text(), "ㄘㄨㄟ");
    assert_eq!(composer.query_syllables().len(), 1);
    assert_eq!(composer.query_syllables()[0].tone, 0);
    assert!(composer.feed_key(KeyCode::Num4));
    assert_eq!(composer.display_text(), "ㄘㄨㄟˋ");
    // Backspace strips tone back into active slot for one-key tone fix.
    assert!(composer.backspace());
    assert_eq!(composer.display_text(), "ㄘㄨㄟ");
    assert!(composer.feed_key(KeyCode::Num6));
    assert_eq!(composer.display_text(), "ㄘㄨㄟˊ");
    // Slot overwrite: replace initial/medial/final cleanly.
    assert!(composer.feed_key(KeyCode::Num1)); // ㄅ
    assert!(composer.feed_key(KeyCode::M)); // ㄩ (invalid with ㄅ)
    assert!(composer.feed_key(KeyCode::Space));
    assert!(composer.has_invalid_active());
    assert!(composer.clear());
    assert!(composer.is_empty());
    assert!(!composer.has_invalid_active());
}

#[test]
fn store_search_supports_exact_tone_okurigana_prefix_and_tone_relaxed_fallback() {
    let cui4 = parse_zhuyin_str("ㄘㄨㄟˋ").unwrap();
    let ruo4 = parse_zhuyin_str("ㄖㄨㄛˋ").unwrap();
    let yao2 = parse_zhuyin_str("ㄧㄠˊ").unwrap();
    let jian4 = parse_zhuyin_str("ㄐㄧㄢˋ").unwrap();
    let ju4 = parse_zhuyin_str("ㄐㄩˋ").unwrap();

    let bytes = build_mmzy_fixture(
        &[
            (pack_syllable_key(cui4.0, cui4.1), &[('脆', 0)]),
            (pack_syllable_key(ruo4.0, ruo4.1), &[('弱', 0)]),
            (pack_syllable_key(yao2.0, yao2.1), &[('揺', 0)]),
            (pack_syllable_key(jian4.0, jian4.1), &[('見', 0)]),
            (pack_syllable_key(ju4.0, ju4.1), &[('据', 0)]),
        ],
        &[
            (
                "脆弱",
                &[("脆弱", "ぜいじゃく", 100, ZHUYIN_FLAG_IN_LEXICON)],
            ),
            ("脆弱性", &[("脆弱性", "ぜいじゃくせい", 500, 0)]),
            (
                "揺",
                &[("揺れる", "ゆれる", 200, ZHUYIN_FLAG_HAS_OKURIGANA)],
            ),
            (
                "見据",
                &[(
                    "見据える",
                    "みすえる",
                    150,
                    ZHUYIN_FLAG_HAS_OKURIGANA | ZHUYIN_FLAG_IN_LEXICON,
                )],
            ),
        ],
    );
    let store = ZhuyinStore::from_bytes(bytes).expect("valid MMZY");
    assert_eq!(store.syllable_bucket_count(), 5);
    assert_eq!(store.skeleton_count(), 4);
    assert_eq!(store.entry_count(), 4);

    // Exact tone + prefix extension.
    let q = [
        ZhuyinSyllable::new(cui4.0, 4),
        ZhuyinSyllable::new(ruo4.0, 4),
    ];
    let hits = store.search(&q, 10);
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].surface, "脆弱");
    assert!(hits[0].tone_exact && !hits[0].prefix_extended && hits[0].in_lexicon);
    assert_eq!(hits[1].surface, "脆弱性");
    assert!(hits[1].prefix_extended);

    // Live uncommitted tone = 0.
    let live = [
        ZhuyinSyllable::new(cui4.0, 4),
        ZhuyinSyllable::new(ruo4.0, 0),
    ];
    assert_eq!(store.search(&live, 5)[0].surface, "脆弱");

    // Okurigana hits.
    let oku = store.search(&[ZhuyinSyllable::new(yao2.0, 2)], 5);
    assert_eq!(oku[0].surface, "揺れる");
    assert!(oku[0].has_okurigana);

    // Wrong tone triggers relaxed fallback with tone_exact == false.
    let wrong_tone = [
        ZhuyinSyllable::new(cui4.0, 2),
        ZhuyinSyllable::new(ruo4.0, 4),
    ];
    let relaxed = store.search(&wrong_tone, 5);
    assert!(!relaxed.is_empty());
    assert_eq!(relaxed[0].surface, "脆弱");
    assert!(!relaxed[0].tone_exact);
}

#[test]
fn store_rejects_bad_magic_version_truncation_and_reserved_fields() {
    let valid = build_mmzy_fixture(&[], &[]);
    assert!(ZhuyinStore::from_bytes(valid.clone()).is_ok());

    let mut bad_magic = valid.clone();
    bad_magic[0] = b'X';
    assert!(ZhuyinStore::from_bytes(bad_magic).is_err());

    let mut bad_ver = valid.clone();
    bad_ver[4..8].copy_from_slice(&2u32.to_le_bytes());
    assert!(ZhuyinStore::from_bytes(bad_ver).is_err());

    let mut bad_flags = valid.clone();
    bad_flags[28..32].copy_from_slice(&1u32.to_le_bytes());
    assert!(ZhuyinStore::from_bytes(bad_flags).is_err());

    let truncated = valid[..20].to_vec();
    assert!(ZhuyinStore::from_bytes(truncated).is_err());

    let mut overflow = valid;
    overflow[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(ZhuyinStore::from_bytes(overflow).is_err());
}
