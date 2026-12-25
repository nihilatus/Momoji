use super::*;

fn test_glyph_key(ch: char) -> GlyphCacheKey {
    GlyphCacheKey {
        family: WriterFontFamily::Mincho,
        size_px: 32,
        weight: 0,
        glyph: ResolvedGlyph {
            ch,
            variation_selector: None,
        },
        rotate90: false,
    }
}

fn test_cached_glyph(bitmap_len: usize) -> CachedGlyph {
    CachedGlyph {
        width: 0,
        height: 0,
        left: 0,
        top: 0,
        advance: 0.0,
        bitmap: vec![0; bitmap_len],
    }
}

fn push_u16(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_be_bytes());
}

fn push_u24(buf: &mut Vec<u8>, v: u32) {
    let bytes = v.to_be_bytes();
    buf.extend_from_slice(&bytes[1..4]);
}

fn push_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_be_bytes());
}

fn synthetic_cmap_format14() -> Vec<u8> {
    let mut subtable = Vec::new();
    push_u16(&mut subtable, 14); // format
    push_u32(&mut subtable, 0); // length placeholder
    push_u32(&mut subtable, 1); // numVarSelectorRecords

    // VarSelectorRecord for U+E0100: default_off placeholder, non_default_off placeholder
    push_u24(&mut subtable, 0xE0100);
    let default_off_pos = subtable.len();
    push_u32(&mut subtable, 0);
    let non_default_off_pos = subtable.len();
    push_u32(&mut subtable, 0);

    let default_off = subtable.len() as u32;
    push_u32(&mut subtable, 1); // numUnicodeValueRanges
    push_u24(&mut subtable, 0x845B); // '葛'
    subtable.push(2); // covers 0x845B..=0x845D

    let non_default_off = subtable.len() as u32;
    push_u32(&mut subtable, 1); // numUVSMappings
    push_u24(&mut subtable, 0x908A); // '邊'
    push_u16(&mut subtable, 4321); // variant glyph id

    let subtable_len = subtable.len() as u32;
    subtable[2..6].copy_from_slice(&subtable_len.to_be_bytes());
    subtable[default_off_pos..default_off_pos + 4].copy_from_slice(&default_off.to_be_bytes());
    subtable[non_default_off_pos..non_default_off_pos + 4]
        .copy_from_slice(&non_default_off.to_be_bytes());

    let mut cmap = Vec::new();
    push_u16(&mut cmap, 0); // version
    push_u16(&mut cmap, 1); // numTables
    push_u16(&mut cmap, 0); // platformID (Unicode)
    push_u16(&mut cmap, 5); // encodingID (UVS)
    push_u32(&mut cmap, 12); // subtableOffset
    cmap.extend_from_slice(&subtable);
    cmap
}

#[test]
fn normalizes_japanese_nfd_dakuten_and_handakuten_kana() {
    let dakuten_cases = [
        ('う', 'ゔ'),
        ('か', 'が'),
        ('き', 'ぎ'),
        ('く', 'ぐ'),
        ('け', 'げ'),
        ('こ', 'ご'),
        ('さ', 'ざ'),
        ('し', 'じ'),
        ('す', 'ず'),
        ('せ', 'ぜ'),
        ('そ', 'ぞ'),
        ('た', 'だ'),
        ('ち', 'ぢ'),
        ('つ', 'づ'),
        ('て', 'で'),
        ('と', 'ど'),
        ('は', 'ば'),
        ('ひ', 'び'),
        ('ふ', 'ぶ'),
        ('へ', 'べ'),
        ('ほ', 'ぼ'),
        ('ゝ', 'ゞ'),
        ('ウ', 'ヴ'),
        ('カ', 'ガ'),
        ('キ', 'ギ'),
        ('ク', 'グ'),
        ('ケ', 'ゲ'),
        ('コ', 'ゴ'),
        ('サ', 'ザ'),
        ('シ', 'ジ'),
        ('ス', 'ズ'),
        ('セ', 'ゼ'),
        ('ソ', 'ゾ'),
        ('タ', 'ダ'),
        ('チ', 'ヂ'),
        ('ツ', 'ヅ'),
        ('テ', 'デ'),
        ('ト', 'ド'),
        ('ハ', 'バ'),
        ('ヒ', 'ビ'),
        ('フ', 'ブ'),
        ('ヘ', 'ベ'),
        ('ホ', 'ボ'),
        ('ワ', 'ヷ'),
        ('ヰ', 'ヸ'),
        ('ヱ', 'ヹ'),
        ('ヲ', 'ヺ'),
        ('ヽ', 'ヾ'),
    ];
    for (base, expected) in dakuten_cases {
        assert_eq!(compose_japanese_nfd_kana(base, '\u{3099}'), Some(expected));
        let nfd = format!("{}\u{3099}", base);
        assert_eq!(
            resolve_glyph_cluster(&nfd),
            Some(ResolvedGlyph {
                ch: expected,
                variation_selector: None,
            })
        );
    }

    let handakuten_cases = [
        ('は', 'ぱ'),
        ('ひ', 'ぴ'),
        ('ふ', 'ぷ'),
        ('へ', 'ぺ'),
        ('ほ', 'ぽ'),
        ('ハ', 'パ'),
        ('ヒ', 'ピ'),
        ('フ', 'プ'),
        ('ヘ', 'ペ'),
        ('ホ', 'ポ'),
    ];
    for (base, expected) in handakuten_cases {
        assert_eq!(compose_japanese_nfd_kana(base, '\u{309A}'), Some(expected));
        let nfd = format!("{}\u{309A}", base);
        assert_eq!(
            resolve_glyph_cluster(&nfd),
            Some(ResolvedGlyph {
                ch: expected,
                variation_selector: None,
            })
        );
    }

    // Non-composable base falls back cleanly to the base char.
    assert_eq!(
        resolve_glyph_cluster("あ\u{3099}"),
        Some(ResolvedGlyph {
            ch: 'あ',
            variation_selector: None,
        })
    );
    assert_eq!(resolve_glyph_cluster(""), None);
}

#[test]
fn resolves_svs_and_ivs_clusters() {
    assert_eq!(
        resolve_glyph_cluster("葛\u{E0100}"),
        Some(ResolvedGlyph {
            ch: '葛',
            variation_selector: Some('\u{E0100}'),
        })
    );
    assert_eq!(
        resolve_glyph_cluster("葛\u{FE00}"),
        Some(ResolvedGlyph {
            ch: '葛',
            variation_selector: Some('\u{FE00}'),
        })
    );
    assert_eq!(
        resolve_glyph_cluster("か\u{3099}\u{FE00}"),
        Some(ResolvedGlyph {
            ch: 'が',
            variation_selector: Some('\u{FE00}'),
        })
    );
}

#[test]
fn cmap_format14_lookup_handles_default_non_default_and_truncated_data() {
    let cmap = synthetic_cmap_format14();
    assert_eq!(
        lookup_cmap_format14(&cmap, 0x908A, 0xE0100),
        Some(CmapVariant::NonDefault(4321))
    );
    assert_eq!(
        lookup_cmap_format14(&cmap, 0x845B, 0xE0100),
        Some(CmapVariant::UseDefault)
    );
    assert_eq!(
        lookup_cmap_format14(&cmap, 0x845D, 0xE0100),
        Some(CmapVariant::UseDefault)
    );
    assert_eq!(lookup_cmap_format14(&cmap, 0x845E, 0xE0100), None);
    assert_eq!(lookup_cmap_format14(&cmap, 0x908A, 0xE0101), None);

    for truncate in 0..cmap.len() {
        assert_eq!(
            lookup_cmap_format14(&cmap[..truncate], 0x908A, 0xE0100),
            None
        );
    }
}

#[test]
fn measure_text_populates_advance_cache_without_rasterizing_bitmaps() {
    let mut fonts = SwashFontEngine::empty();
    let text = "Aあ \u{3000}";
    let expected = text.graphemes(true).fold(0.0f32, |total, cluster| {
        total + fallback_placeholder_glyph(resolve_glyph_cluster(cluster).unwrap().ch, 32.0).advance
    });

    let measured = fonts.measure_text(text, WriterFontFamily::Mincho, 32.0, 0);
    assert_eq!(measured.to_bits(), expected.to_bits());
    assert_eq!(fonts.advance_cache.len(), 4);
    assert_eq!(fonts.glyph_cache.len(), 0);
    assert_eq!(fonts.glyph_cache_bitmap_bytes, 0);

    let measured_again = fonts.measure_text(text, WriterFontFamily::Mincho, 32.0, 3);
    assert_eq!(measured_again.to_bits(), expected.to_bits());
    assert_eq!(fonts.advance_cache.len(), 4);
    assert_eq!(fonts.glyph_cache.len(), 0);
    assert_eq!(fonts.glyph_cache_bitmap_bytes, 0);

    let mut canvas = GrayCanvas::new(128, 64);
    let drawn = fonts.draw_text(
        &mut canvas,
        text,
        0.0,
        40.0,
        TextStyle::new(WriterFontFamily::Mincho, 32.0, 0, 0),
        None,
    );
    assert_eq!(drawn.to_bits(), measured.to_bits());
    assert!(!fonts.glyph_cache.is_empty());
}

#[test]
fn advance_cache_evicts_only_the_lru_entry_at_capacity() {
    let mut fonts = SwashFontEngine::empty();
    for index in 0..MAX_ADVANCE_CACHE_ENTRIES {
        let glyph = ResolvedGlyph {
            ch: char::from_u32(index as u32).unwrap(),
            variation_selector: None,
        };
        fonts.cached_advance(WriterFontFamily::Mincho, 32, glyph);
    }
    let retained = ResolvedGlyph {
        ch: '\0',
        variation_selector: None,
    };
    let evicted = ResolvedGlyph {
        ch: '\u{1}',
        variation_selector: None,
    };
    fonts.cached_advance(WriterFontFamily::Mincho, 32, retained);
    let newest = ResolvedGlyph {
        ch: char::from_u32(MAX_ADVANCE_CACHE_ENTRIES as u32).unwrap(),
        variation_selector: None,
    };
    fonts.cached_advance(WriterFontFamily::Mincho, 32, newest);

    let retained_key = AdvanceCacheKey {
        family: WriterFontFamily::Mincho,
        size_px: 32,
        glyph: retained,
    };
    let evicted_key = AdvanceCacheKey {
        glyph: evicted,
        ..retained_key
    };
    let newest_key = AdvanceCacheKey {
        glyph: newest,
        ..retained_key
    };
    assert_eq!(fonts.advance_cache.len(), MAX_ADVANCE_CACHE_ENTRIES);
    assert!(fonts.advance_cache.contains_key(&retained_key));
    assert!(!fonts.advance_cache.contains_key(&evicted_key));
    assert!(fonts.advance_cache.contains_key(&newest_key));
    assert_eq!(fonts.glyph_cache.len(), 0);
}

#[test]
fn bitmap_cache_lru_evicts_oldest_entries_instead_of_clearing_all() {
    let mut fonts = SwashFontEngine::empty();
    let a = test_glyph_key('a');
    let b = test_glyph_key('b');
    let c = test_glyph_key('c');
    let half_budget = MAX_BITMAP_CACHE_BYTES / 2;

    fonts.cache_bitmap_glyph(a, test_cached_glyph(half_budget));
    fonts.cache_bitmap_glyph(b, test_cached_glyph(half_budget));
    assert_eq!(fonts.glyph_cache_bitmap_bytes, MAX_BITMAP_CACHE_BYTES);

    assert!(fonts.glyph_cache.get(&a).is_some());
    fonts.cache_bitmap_glyph(c, test_cached_glyph(half_budget));

    assert_eq!(fonts.glyph_cache.len(), 2);
    assert!(fonts.glyph_cache.contains_key(&a));
    assert!(!fonts.glyph_cache.contains_key(&b));
    assert!(fonts.glyph_cache.contains_key(&c));
    assert_eq!(fonts.glyph_cache_bitmap_bytes, MAX_BITMAP_CACHE_BYTES);

    let oversized = test_glyph_key('大');
    let oversized_len = MAX_BITMAP_CACHE_BYTES + 1;
    fonts.cache_bitmap_glyph(oversized, test_cached_glyph(oversized_len));
    assert_eq!(fonts.glyph_cache.len(), 1);
    assert!(fonts.glyph_cache.contains_key(&oversized));
    assert_eq!(fonts.glyph_cache_bitmap_bytes, oversized_len);

    let small = test_glyph_key('小');
    fonts.cache_bitmap_glyph(small, test_cached_glyph(1));
    assert_eq!(fonts.glyph_cache.len(), 1);
    assert!(!fonts.glyph_cache.contains_key(&oversized));
    assert!(fonts.glyph_cache.contains_key(&small));
    assert_eq!(fonts.glyph_cache_bitmap_bytes, 1);
}

#[test]
fn bitmap_cache_enforces_entry_limit_without_clearing() {
    let mut fonts = SwashFontEngine::empty();
    for index in 0..=MAX_BITMAP_CACHE_ENTRIES {
        let ch = char::from_u32(index as u32).unwrap();
        fonts.cache_bitmap_glyph(test_glyph_key(ch), test_cached_glyph(0));
    }

    assert_eq!(fonts.glyph_cache.len(), MAX_BITMAP_CACHE_ENTRIES);
    assert_eq!(fonts.glyph_cache_bitmap_bytes, 0);
    assert!(!fonts.glyph_cache.contains_key(&test_glyph_key('\0')));
    assert!(fonts.glyph_cache.contains_key(&test_glyph_key('\u{1}')));
    assert!(fonts.glyph_cache.contains_key(&test_glyph_key(
        char::from_u32(MAX_BITMAP_CACHE_ENTRIES as u32).unwrap()
    )));
}

#[test]
fn empty_engine_does_not_preallocate_lru_caches() {
    let fonts = SwashFontEngine::empty();
    assert_eq!(fonts.advance_cache.total_capacity(), 0);
    assert_eq!(fonts.glyph_cache.total_capacity(), 0);
    assert!(fonts.advance_cache.is_empty());
    assert!(fonts.glyph_cache.is_empty());
}

#[test]
fn fallback_advance_is_bitwise_identical_to_placeholder_glyph() {
    for size_px in [10.0, 32.0, 220.0] {
        for ch in ['A', 'あ', ' ', '\u{3000}'] {
            assert_eq!(
                fallback_placeholder_advance(ch, size_px).to_bits(),
                fallback_placeholder_glyph(ch, size_px).advance.to_bits()
            );
        }
    }
}

#[test]
fn vertical_glyph_cache_stores_composed_nfd_kana_and_ivs() {
    let mut fonts = SwashFontEngine::empty();
    let mut canvas = GrayCanvas::new(128, 128);

    for cluster in ["か\u{3099}", "は\u{309A}", "ウ\u{3099}", "葛\u{E0100}"] {
        fonts.draw_vertical_glyph_centered(
            &mut canvas,
            VerticalGlyphSpec {
                cluster,
                center_x: 64.0,
                center_y: 64.0,
                style: TextStyle::new(WriterFontFamily::Mincho, 32.0, 0, 0x00),
                rotate90: false,
            },
        );
    }

    let cached = fonts.cached_glyphs();
    for expected in [
        ResolvedGlyph {
            ch: 'が',
            variation_selector: None,
        },
        ResolvedGlyph {
            ch: 'ぱ',
            variation_selector: None,
        },
        ResolvedGlyph {
            ch: 'ヴ',
            variation_selector: None,
        },
        ResolvedGlyph {
            ch: '葛',
            variation_selector: Some('\u{E0100}'),
        },
    ] {
        assert!(cached.contains(&expected), "missing {:?}", expected);
    }
    for unexpected_base in ['か', 'は', 'ウ'] {
        assert!(!cached.contains(&ResolvedGlyph {
            ch: unexpected_base,
            variation_selector: None,
        }));
    }
}

#[test]
fn strict_font_loader_rejects_missing_and_malformed_assets() {
    let root = std::env::temp_dir().join(format!(
        "momoji-strict-fonts-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let font_path = root.join(crate::assets::font_file_name(WriterFontFamily::Mincho));

    let missing = match SwashFontEngine::load_from_dir_strict(&root) {
        Err(error) => error,
        Ok(_) => panic!("missing required fonts must fail strict loading"),
    };
    assert_eq!(missing.kind(), io::ErrorKind::NotFound);
    assert!(missing.to_string().contains("required font"));

    std::fs::write(&font_path, b"not an OpenType font").unwrap();
    let malformed = match SwashFontEngine::load_from_dir_strict(&root) {
        Err(error) => error,
        Ok(_) => panic!("malformed required fonts must fail strict loading"),
    };
    assert_eq!(malformed.kind(), io::ErrorKind::InvalidData);
    assert!(malformed.to_string().contains("required font"));

    let best_effort = SwashFontEngine::load_from_dir(&root);
    assert!(best_effort.font_data.is_empty());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn real_swash_font_variable_weight_integration() {
    let require_real_assets = crate::sys_util::real_assets_required_for_tests();
    let assets_root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/momoji-assets");
    let fonts_dir = assets_root.join("fonts");
    let serif_path = fonts_dir.join("NotoSerifJP-VF.ttf");
    if serif_path.is_file() {
        let mut fonts = if require_real_assets {
            SwashFontEngine::load_from_dir_strict(&fonts_dir)
                .expect("all production fonts are required by default for real-asset tests")
        } else {
            SwashFontEngine::load_from_dir(&fonts_dir)
        };
        let mut c_thin = GrayCanvas::new(128, 128);
        let mut c_bold = GrayCanvas::new(128, 128);
        fonts.draw_text(
            &mut c_thin,
            "漢",
            16.0,
            96.0,
            TextStyle::new(WriterFontFamily::Mincho, 64.0, -2, 0x00),
            None,
        );
        fonts.draw_text(
            &mut c_bold,
            "漢",
            16.0,
            96.0,
            TextStyle::new(WriterFontFamily::Mincho, 64.0, 4, 0x00),
            None,
        );
        let ink_thin: u64 = c_thin.pixels.iter().map(|&p| (255 - p) as u64).sum();
        let ink_bold: u64 = c_bold.pixels.iter().map(|&p| (255 - p) as u64).sum();
        assert!(ink_thin > 0, "thin kanji glyph must render non-empty ink");
        assert!(
            ink_bold > ink_thin,
            "variable font weight +4 ({}) must be darker than -2 ({})",
            ink_bold,
            ink_thin
        );
    } else if require_real_assets {
        panic!(
                "required real asset is missing: {}; run `cargo run --release -p xtask -- prepare-assets`, or set MOMOJI_REQUIRE_REAL_ASSETS=0 only for intentionally partial tests",
                serif_path.display()
            );
    }
}
