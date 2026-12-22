use super::*;

fn dictionary_bytes() -> (Vec<u8>, Vec<u8>) {
    let mut dict = vec![0; HEADER_BYTES];
    dict[0..4].copy_from_slice(b"KDMD");
    dict[4..8].copy_from_slice(&1u32.to_le_bytes());
    dict[8..12].copy_from_slice(&1u32.to_le_bytes());
    dict[12..16].copy_from_slice(&1u32.to_le_bytes());
    dict[16..20].copy_from_slice(&1u32.to_le_bytes());
    dict[20..24].copy_from_slice(&1u32.to_le_bytes());

    dict.extend_from_slice(&[0; 4]);
    dict.extend_from_slice(&0u32.to_le_bytes());
    dict.extend_from_slice(&1u32.to_le_bytes());
    dict.extend_from_slice(&0u32.to_le_bytes());
    dict.extend_from_slice(&1u32.to_le_bytes());
    dict.extend_from_slice(&(-1i32).to_le_bytes());
    dict.extend_from_slice(&[0; TOKEN_STRIDE - 4]);
    dict.push(b'a');

    let mut conn = b"KDCN".to_vec();
    conn.extend_from_slice(&1u32.to_le_bytes());
    conn.extend_from_slice(&[0; 2]);
    (dict, conn)
}

#[test]
fn rejects_layout_arithmetic_overflow() {
    assert!(checked_layout_add(usize::MAX, 1).is_err());
    assert!(checked_layout_mul(usize::MAX, 2).is_err());
}

#[test]
fn rejects_reading_count_that_overflows_layout() {
    let mut dict = vec![0; HEADER_BYTES];
    dict[0..4].copy_from_slice(b"KDMD");
    dict[4..8].copy_from_slice(&1u32.to_le_bytes());
    dict[8..12].copy_from_slice(&u32::MAX.to_le_bytes());

    let mut conn = b"KDCN".to_vec();
    conn.extend_from_slice(&0u32.to_le_bytes());
    assert!(MozcMmapDictionary::from_bytes(dict, conn).is_err());
}

#[test]
fn valid_offsets_still_return_the_token() {
    let (dict, conn) = dictionary_bytes();
    let dictionary = MozcMmapDictionary::from_bytes(dict, conn).unwrap();

    let tokens = dictionary.lookup_exact("a", 1);
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].surface, "a");
}

#[test]
fn malformed_yomi_offsets_do_not_panic_or_match() {
    let (mut dict, conn) = dictionary_bytes();
    dict[36..40].copy_from_slice(&2u32.to_le_bytes());
    dict[40..44].copy_from_slice(&1u32.to_le_bytes());

    let dictionary = MozcMmapDictionary::from_bytes(dict, conn).unwrap();
    assert!(dictionary.lookup_exact("a", 1).is_empty());
}

#[test]
fn malformed_token_offsets_do_not_panic_or_read_outside_table() {
    let (mut dict, conn) = dictionary_bytes();
    dict[48..52].copy_from_slice(&2u32.to_le_bytes());

    let dictionary = MozcMmapDictionary::from_bytes(dict, conn).unwrap();
    assert!(dictionary.lookup_exact("a", 1).is_empty());
}

#[test]
fn validate_mmap_len_rejects_zero_and_oversized_lengths() {
    assert_eq!(
        validate_mmap_len(0).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(validate_mmap_len(1).unwrap(), 1);
    assert_eq!(
        validate_mmap_len(isize::MAX as u64).unwrap(),
        isize::MAX as usize
    );
    assert_eq!(
        validate_mmap_len((isize::MAX as u64) + 1)
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        validate_mmap_len(u64::MAX).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}

#[test]
fn mmap_open_round_trip_and_error_cases() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "momoji_mozc_mmap_test_{}_{}",
        std::process::id(),
        nanos
    ));
    std::fs::create_dir_all(&root).unwrap();

    let (dict, conn) = dictionary_bytes();
    let dict_path = root.join("momoji_mozc.bin");
    let conn_path = root.join("momoji_conn.bin");
    std::fs::write(&dict_path, &dict).unwrap();
    std::fs::write(&conn_path, &conn).unwrap();

    let dictionary = MozcMmapDictionary::open(&dict_path, &conn_path).unwrap();
    let tokens = dictionary.lookup_exact("a", 1);
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].surface, "a");

    let empty_path = root.join("empty.bin");
    std::fs::write(&empty_path, b"").unwrap();
    assert_eq!(
        ByteBacking::mmap_file(&empty_path).err().map(|e| e.kind()),
        Some(io::ErrorKind::InvalidData)
    );

    let missing_path = root.join("missing.bin");
    assert_eq!(
        ByteBacking::mmap_file(&missing_path)
            .err()
            .map(|e| e.kind()),
        Some(io::ErrorKind::NotFound)
    );

    let _ = std::fs::remove_dir_all(&root);
}

fn build_multi_reading_dict(entries: &[(&str, &[(&str, i16)])]) -> (Vec<u8>, Vec<u8>) {
    let mut sorted: Vec<(&str, &[(&str, i16)])> = entries.to_vec();
    sorted.sort_by_key(|(yomi, _)| yomi.as_bytes());

    let reading_count = sorted.len();
    let total_tokens: usize = sorted.iter().map(|(_, toks)| toks.len()).sum();
    let mut yomi_offsets = Vec::with_capacity(reading_count + 1);
    let mut tok_offsets = Vec::with_capacity(reading_count + 1);
    let mut yomi_blob = Vec::new();
    let mut surface_blob = Vec::new();
    let mut tokens = Vec::with_capacity(total_tokens * TOKEN_STRIDE);

    let mut tok_idx = 0u32;
    for (yomi, toks) in &sorted {
        yomi_offsets.push(yomi_blob.len() as u32);
        yomi_blob.extend_from_slice(yomi.as_bytes());
        tok_offsets.push(tok_idx);
        for &(surface, cost) in *toks {
            let s_ref: i32 = if surface == *yomi {
                -1
            } else {
                let off = surface_blob.len() as i32;
                let sb = surface.as_bytes();
                surface_blob.extend_from_slice(&(sb.len() as u16).to_le_bytes());
                surface_blob.extend_from_slice(sb);
                off
            };
            tokens.extend_from_slice(&s_ref.to_le_bytes());
            tokens.extend_from_slice(&0u16.to_le_bytes());
            tokens.extend_from_slice(&0u16.to_le_bytes());
            tokens.extend_from_slice(&cost.to_le_bytes());
            tokens.extend_from_slice(&0u16.to_le_bytes());
            tok_idx += 1;
        }
    }
    yomi_offsets.push(yomi_blob.len() as u32);
    tok_offsets.push(tok_idx);

    let mut dict = vec![0u8; HEADER_BYTES];
    dict[0..4].copy_from_slice(b"KDMD");
    dict[4..8].copy_from_slice(&1u32.to_le_bytes());
    dict[8..12].copy_from_slice(&(reading_count as u32).to_le_bytes());
    dict[12..16].copy_from_slice(&(total_tokens as u32).to_le_bytes());
    dict[16..20].copy_from_slice(&1u32.to_le_bytes());
    dict[20..24].copy_from_slice(&(yomi_blob.len() as u32).to_le_bytes());
    dict[24..28].copy_from_slice(&(surface_blob.len() as u32).to_le_bytes());

    dict.extend_from_slice(&[0u8; 4]); // aligned pos_roles for pos_count = 1
    for off in &yomi_offsets {
        dict.extend_from_slice(&off.to_le_bytes());
    }
    for off in &tok_offsets {
        dict.extend_from_slice(&off.to_le_bytes());
    }
    dict.extend_from_slice(&tokens);
    dict.extend_from_slice(&yomi_blob);
    dict.extend_from_slice(&surface_blob);

    let mut conn = b"KDCN".to_vec();
    conn.extend_from_slice(&1u32.to_le_bytes());
    conn.extend_from_slice(&0i16.to_le_bytes());
    (dict, conn)
}

fn exact_common_prefixes_reference(
    dict: &MozcMmapDictionary,
    text: &str,
    start_byte: usize,
    max_chars: usize,
    per_reading_limit: usize,
) -> Vec<DictToken> {
    if start_byte >= text.len() || !text.is_char_boundary(start_byte) {
        return Vec::new();
    }
    let tail = &text[start_byte..];
    let mut out = Vec::new();
    let mut count = 0usize;
    for (rel_idx, ch) in tail.char_indices() {
        count += 1;
        if count > max_chars {
            break;
        }
        let sub = &tail[..rel_idx + ch.len_utf8()];
        out.extend(dict.lookup_exact(sub, per_reading_limit));
    }
    out
}

#[test]
fn lookup_common_prefixes_matches_lookup_exact_across_prefix_shapes() {
    let entries: &[(&str, &[(&str, i16)])] = &[
        ("あ", &[("亜", 100), ("吾", 200)]),
        ("あい", &[("愛", 150), ("藍", 250)]),
        ("あいう", &[("相生", 300)]),
        ("あいうえお", &[("五十音", 400)]),
        ("あか", &[("赤", 120)]),
        ("あき", &[("秋", 130)]),
        ("い", &[("胃", 90)]),
        ("か", &[("蚊", 80)]),
        ("ん", &[("ん", 50)]),
    ];
    let (dict_bytes, conn_bytes) = build_multi_reading_dict(entries);
    let dict = MozcMmapDictionary::from_bytes(dict_bytes, conn_bytes).unwrap();

    for query in [
        "あいうえおか",
        "あいうえ",
        "あいう",
        "あか",
        "あき",
        "あえ",
        "ぜ",
        "ん",
        "んあ",
        "いあいうえお",
    ] {
        for (start_byte, _) in query.char_indices() {
            for max_chars in [0, 1, 2, 3, 5, 10] {
                for limit in [0, 1, 10] {
                    let actual = dict.lookup_common_prefixes(query, start_byte, max_chars, limit);
                    let expected =
                        exact_common_prefixes_reference(&dict, query, start_byte, max_chars, limit);
                    assert_eq!(
                        actual, expected,
                        "mismatch for query={query:?} start={start_byte} max_chars={max_chars} limit={limit}"
                    );
                }
            }
        }
    }
    // Out-of-bounds and non-char-boundary start_byte return empty safely.
    assert!(dict.lookup_common_prefixes("あい", 1, 4, 8).is_empty());
    assert!(dict.lookup_common_prefixes("あい", 99, 4, 8).is_empty());
}

#[test]
fn lookup_common_prefixes_malformed_offsets_do_not_panic() {
    let entries: &[(&str, &[(&str, i16)])] = &[
        ("あ", &[("亜", 100)]),
        ("あい", &[("愛", 150)]),
        ("あいう", &[("相生", 300)]),
        ("か", &[("蚊", 80)]),
    ];
    let (mut dict_bytes, conn_bytes) = build_multi_reading_dict(entries);
    // Corrupt yomi_offsets[1] > yomi_offsets[2] (table starts at HEADER_BYTES + 4 = 36).
    dict_bytes[40..44].copy_from_slice(&999u32.to_le_bytes());
    let dict = MozcMmapDictionary::from_bytes(dict_bytes, conn_bytes).unwrap();
    let _ = dict.lookup_common_prefixes("あいうえお", 0, 8, 8);
    let _ = dict.lookup_common_prefixes("か", 0, 8, 8);
}

#[test]
fn real_mozc_lookup_common_prefixes_matches_exact_on_long_sentences() {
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
    for sentence in [
        "あめあがりのほそいみちをあるいているととおくでだれかがぼくのなまえをよんだ",
        "かのじょはながいあいだかんがえたすえにうまれたまちをはなれてあたらしいくらしをはじめた",
        "そのほんにはまだだれもしらないくにのちずとふるいまほうのきろくがのこされていた",
    ] {
        for (start_byte, _) in sentence.char_indices() {
            let actual = dict.lookup_common_prefixes(sentence, start_byte, 24, 48);
            let expected = exact_common_prefixes_reference(&dict, sentence, start_byte, 24, 48);
            assert_eq!(
                actual, expected,
                "real-Mozc prefix mismatch for {sentence} at byte {start_byte}"
            );
        }
    }
}
