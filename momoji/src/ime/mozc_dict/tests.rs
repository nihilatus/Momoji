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
