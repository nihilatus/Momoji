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
        transform: GlyphTransform::Upright,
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
                use_vert: false,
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

fn synthetic_gsub_vert_table() -> Vec<u8> {
    // Minimal GSUB with one `vert` feature referencing two lookups:
    // lookup 0: LookupType 1 Format 1 (delta +10) for Coverage Format 1 [20, 25]
    // lookup 1: LookupType 7 Extension wrapping LookupType 1 Format 2 for Coverage Format 2 [30..=31] -> [130, 131]
    let mut gsub = Vec::new();
    push_u16(&mut gsub, 1); // majorVersion
    push_u16(&mut gsub, 0); // minorVersion
    push_u16(&mut gsub, 10); // scriptListOffset (empty)
    push_u16(&mut gsub, 12); // featureListOffset
    let lookup_list_off_pos = gsub.len();
    push_u16(&mut gsub, 0); // lookupListOffset placeholder
    push_u16(&mut gsub, 0); // empty ScriptList count

    // FeatureList at offset 12
    push_u16(&mut gsub, 1); // featureCount
    gsub.extend_from_slice(b"vert");
    push_u16(&mut gsub, 8); // featureOffset relative to FeatureList (12 + 8 = 20)
                            // FeatureTable at offset 20
    push_u16(&mut gsub, 0); // featureParamsOffset
    push_u16(&mut gsub, 2); // lookupIndexCount
    push_u16(&mut gsub, 0);
    push_u16(&mut gsub, 1);

    let lookup_list_off = gsub.len() as u16;
    gsub[lookup_list_off_pos..lookup_list_off_pos + 2]
        .copy_from_slice(&lookup_list_off.to_be_bytes());
    // LookupList
    push_u16(&mut gsub, 2); // lookupCount
    let l0_ptr_pos = gsub.len();
    push_u16(&mut gsub, 0);
    let l1_ptr_pos = gsub.len();
    push_u16(&mut gsub, 0);

    // Lookup 0: SingleSubst Format 1
    let l0_off = gsub.len();
    push_u16(&mut gsub, 1); // lookupType = SingleSubst
    push_u16(&mut gsub, 0); // lookupFlag
    push_u16(&mut gsub, 1); // subTableCount
    push_u16(&mut gsub, 8); // subtableOffset (relative to lookup 0)
                            // Subtable at l0_off + 8
    push_u16(&mut gsub, 1); // substFormat = 1
    push_u16(&mut gsub, 6); // coverageOffset (relative to subtable)
    push_u16(&mut gsub, 10); // deltaGlyphID = +10
                             // Coverage Format 1
    push_u16(&mut gsub, 1);
    push_u16(&mut gsub, 2);
    push_u16(&mut gsub, 20);
    push_u16(&mut gsub, 25);

    // Lookup 1: ExtensionSubst wrapping SingleSubst Format 2
    let l1_off = gsub.len();
    push_u16(&mut gsub, 7); // lookupType = ExtensionSubst
    push_u16(&mut gsub, 0); // lookupFlag
    push_u16(&mut gsub, 1); // subTableCount
    push_u16(&mut gsub, 8); // extSubtableOffset (relative to lookup 1)
                            // Extension subtable at l1_off + 8
    push_u16(&mut gsub, 1); // substFormat = 1
    push_u16(&mut gsub, 1); // extensionLookupType = SingleSubst
    push_u32(&mut gsub, 8); // extensionOffset (relative to ext subtable)
                            // SingleSubst Format 2
    push_u16(&mut gsub, 2); // substFormat = 2
    push_u16(&mut gsub, 10); // coverageOffset (relative to SingleSubst)
    push_u16(&mut gsub, 2); // glyphCount
    push_u16(&mut gsub, 130);
    push_u16(&mut gsub, 131);
    // Coverage Format 2
    push_u16(&mut gsub, 2);
    push_u16(&mut gsub, 1); // rangeCount
    push_u16(&mut gsub, 30); // startGlyphID
    push_u16(&mut gsub, 31); // endGlyphID
    push_u16(&mut gsub, 0); // startCoverageIndex

    let l0_rel = (l0_off - lookup_list_off as usize) as u16;
    let l1_rel = (l1_off - lookup_list_off as usize) as u16;
    gsub[l0_ptr_pos..l0_ptr_pos + 2].copy_from_slice(&l0_rel.to_be_bytes());
    gsub[l1_ptr_pos..l1_ptr_pos + 2].copy_from_slice(&l1_rel.to_be_bytes());
    gsub
}

fn load_real_fonts_or_skip() -> Option<SwashFontEngine> {
    let require_real_assets = crate::sys_util::real_assets_required_for_tests();
    let fonts_dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/momoji-assets/fonts");
    if fonts_dir.join("NotoSerifJP-VF.ttf").is_file() {
        let fonts = if require_real_assets {
            SwashFontEngine::load_from_dir_strict(&fonts_dir)
                .expect("all production fonts are required by default for real-asset tests")
        } else {
            SwashFontEngine::load_from_dir(&fonts_dir)
        };
        Some(fonts)
    } else if require_real_assets {
        panic!("required real fonts missing in {}", fonts_dir.display());
    } else {
        None
    }
}

fn ink_bbox_norm(canvas: &GrayCanvas, center_x: f32, center_y: f32, size_px: f32) -> (f32, f32) {
    let mut min_x = usize::MAX;
    let mut max_x = 0usize;
    let mut min_y = usize::MAX;
    let mut max_y = 0usize;
    for y in 0..canvas.height {
        for x in 0..canvas.width {
            if canvas.pixels[y * canvas.width + x] < 0xF0 {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    assert!(min_x <= max_x && min_y <= max_y, "glyph rendered no ink");
    let cell_left = center_x - size_px * 0.5;
    let cell_top = center_y - size_px * 0.5;
    let cx = ((min_x + max_x + 1) as f32 * 0.5 - cell_left) / size_px;
    let cy = ((min_y + max_y + 1) as f32 * 0.5 - cell_top) / size_px;
    (cx, cy)
}

#[test]
fn gsub_vert_parses_real_fonts_and_handles_truncated_bytes() {
    let synthetic = synthetic_gsub_vert_table();
    let parsed = VertSubstTable::parse_bytes(&synthetic);
    assert_eq!(parsed.lookup(20), Some(30));
    assert_eq!(parsed.lookup(25), Some(35));
    assert_eq!(parsed.lookup(30), Some(130));
    assert_eq!(parsed.lookup(31), Some(131));
    assert_eq!(parsed.lookup(99), None);
    for cut in 0..synthetic.len() {
        let _ = VertSubstTable::parse_bytes(&synthetic[..cut]);
    }

    let Some(fonts) = load_real_fonts_or_skip() else {
        return;
    };
    for family in WriterFontFamily::ALL {
        let loaded = fonts
            .font_data
            .get(&family)
            .expect("all 3 real fonts must be loaded");
        assert!(
            loaded.vert.len() > 300,
            "{family:?} vert table unexpectedly small: {}",
            loaded.vert.len()
        );
        for cluster in ["、", "。", "っ", "ゕ", "ー", "「", "［", "："] {
            assert!(
                fonts.has_vertical_glyph(family, cluster),
                "{family:?} should provide GSUB vert for {cluster}"
            );
        }
        assert!(
            !fonts.has_vertical_glyph(family, "；"),
            "{family:?} must keep ； upright (no GSUB vert)"
        );
    }
}

#[test]
fn vertical_real_font_stops_and_small_kana_land_in_japanese_upper_right() {
    let Some(mut fonts) = load_real_fonts_or_skip() else {
        return;
    };
    let size_px = 64.0;
    let center = 64.0;
    for family in WriterFontFamily::ALL {
        for (ch, min_cx, max_cy) in [
            ("、", 0.70, 0.28),
            ("。", 0.70, 0.28),
            ("っ", 0.58, 0.62),
            ("ゕ", 0.58, 0.62),
        ] {
            let mut canvas = GrayCanvas::new(128, 128);
            fonts.draw_vertical_glyph_centered(
                &mut canvas,
                VerticalGlyphSpec {
                    cluster: ch,
                    center_x: center,
                    center_y: center,
                    style: TextStyle::new(family, size_px, 0, 0x00),
                    rotate90: false,
                    use_vert: true,
                },
            );
            let (cx, cy) = ink_bbox_norm(&canvas, center, center, size_px);
            assert!(
                cx >= min_cx && cy <= max_cy,
                "{family:?} {ch} landed at ({cx:.3}, {cy:.3}), expected cx>={min_cx}, cy<={max_cy}"
            );
        }
    }
}

#[test]
fn kleeone_falls_back_per_glyph_to_mincho_without_tofu() {
    let Some(mut fonts) = load_real_fonts_or_skip() else {
        return;
    };
    for cluster in ["⁇", "⁈", "⋯"] {
        let mut c_klee = GrayCanvas::new(128, 128);
        let mut c_mincho = GrayCanvas::new(128, 128);
        fonts.draw_vertical_glyph_centered(
            &mut c_klee,
            VerticalGlyphSpec {
                cluster,
                center_x: 64.0,
                center_y: 64.0,
                style: TextStyle::new(WriterFontFamily::Kyokasho, 64.0, 0, 0x00),
                rotate90: false,
                use_vert: false,
            },
        );
        fonts.draw_vertical_glyph_centered(
            &mut c_mincho,
            VerticalGlyphSpec {
                cluster,
                center_x: 64.0,
                center_y: 64.0,
                style: TextStyle::new(WriterFontFamily::Mincho, 64.0, 0, 0x00),
                rotate90: false,
                use_vert: false,
            },
        );
        let ink: u64 = c_klee.pixels.iter().map(|&p| (255 - p) as u64).sum();
        assert!(ink > 0, "fallback glyph {cluster} must render real ink");
        assert_eq!(
            c_klee.pixels, c_mincho.pixels,
            "Kyokasho missing glyph {cluster} must fall back identically to Mincho"
        );
    }
}

fn build_pan_cjk_gsub(
    include_hani: bool,
    include_dflt: bool,
    use_required_feature: bool,
) -> Vec<u8> {
    // Lookups:
    //   0: SingleSubst Format 1 delta +90  (10 -> 100, default LangSys)
    //   1: SingleSubst Format 1 delta +100 (10 -> 110, JAN )
    //   2: SingleSubst Format 1 delta +110 (10 -> 120, ZHT )
    let mut gsub = Vec::new();
    push_u16(&mut gsub, 1); // majorVersion
    push_u16(&mut gsub, 0); // minorVersion
    let script_list_off_pos = gsub.len();
    push_u16(&mut gsub, 0); // scriptListOffset
    let feature_list_off_pos = gsub.len();
    push_u16(&mut gsub, 0); // featureListOffset
    let lookup_list_off_pos = gsub.len();
    push_u16(&mut gsub, 0); // lookupListOffset

    // ScriptList
    let script_list_off = gsub.len();
    let script_count = u16::from(include_hani) + u16::from(include_dflt);
    push_u16(&mut gsub, script_count);
    let mut script_ptr_positions = Vec::new();
    if include_dflt {
        gsub.extend_from_slice(b"DFLT");
        script_ptr_positions.push((b"DFLT", gsub.len()));
        push_u16(&mut gsub, 0);
    }
    if include_hani {
        gsub.extend_from_slice(b"hani");
        script_ptr_positions.push((b"hani", gsub.len()));
        push_u16(&mut gsub, 0);
    }

    let write_lang_sys = |buf: &mut Vec<u8>, feat_idx: u16, as_required: bool| -> usize {
        let off = buf.len();
        push_u16(buf, 0); // lookupOrder
        if as_required {
            push_u16(buf, feat_idx); // requiredFeatureIndex
            push_u16(buf, 0); // featureIndexCount
        } else {
            push_u16(buf, 0xFFFF); // requiredFeatureIndex = none
            push_u16(buf, 1); // featureIndexCount
            push_u16(buf, feat_idx);
        }
        off
    };

    for (tag, ptr_pos) in script_ptr_positions {
        let script_off = gsub.len();
        let rel = (script_off - script_list_off) as u16;
        gsub[ptr_pos..ptr_pos + 2].copy_from_slice(&rel.to_be_bytes());
        if tag == b"DFLT" {
            let def_pos = gsub.len();
            push_u16(&mut gsub, 0); // defaultLangSysOffset
            push_u16(&mut gsub, 0); // langSysCount
            let def_off = write_lang_sys(&mut gsub, 0, false);
            let def_rel = (def_off - script_off) as u16;
            gsub[def_pos..def_pos + 2].copy_from_slice(&def_rel.to_be_bytes());
        } else {
            let def_pos = gsub.len();
            push_u16(&mut gsub, 0); // defaultLangSysOffset
            push_u16(&mut gsub, 2); // langSysCount (JAN , ZHT )
            gsub.extend_from_slice(b"JAN ");
            let jan_ptr = gsub.len();
            push_u16(&mut gsub, 0);
            gsub.extend_from_slice(b"ZHT ");
            let zht_ptr = gsub.len();
            push_u16(&mut gsub, 0);

            let def_off = write_lang_sys(&mut gsub, 0, false);
            let jan_off = write_lang_sys(&mut gsub, 1, use_required_feature);
            let zht_off = write_lang_sys(&mut gsub, 2, false);

            let write_rel = |buf: &mut Vec<u8>, pos: usize, target: usize| {
                let rel = (target - script_off) as u16;
                buf[pos..pos + 2].copy_from_slice(&rel.to_be_bytes());
            };
            write_rel(&mut gsub, def_pos, def_off);
            write_rel(&mut gsub, jan_ptr, jan_off);
            write_rel(&mut gsub, zht_ptr, zht_off);
        }
    }

    // FeatureList: 3 `vert` features mapping to lookups 0, 1, 2.
    let feature_list_off = gsub.len();
    push_u16(&mut gsub, 3);
    let mut feat_ptrs = [0usize; 3];
    for ptr in &mut feat_ptrs {
        gsub.extend_from_slice(b"vert");
        *ptr = gsub.len();
        push_u16(&mut gsub, 0);
    }
    for (idx, ptr) in feat_ptrs.into_iter().enumerate() {
        let feat_off = gsub.len();
        let rel = (feat_off - feature_list_off) as u16;
        gsub[ptr..ptr + 2].copy_from_slice(&rel.to_be_bytes());
        push_u16(&mut gsub, 0); // featureParams
        push_u16(&mut gsub, 1); // lookupIndexCount
        push_u16(&mut gsub, idx as u16);
    }

    // LookupList: 3 SingleSubst Format 1 lookups targeting gid 10.
    let lookup_list_off = gsub.len();
    push_u16(&mut gsub, 3);
    let mut lookup_ptrs = [0usize; 3];
    for ptr in &mut lookup_ptrs {
        *ptr = gsub.len();
        push_u16(&mut gsub, 0);
    }
    for (delta, ptr) in [90u16, 100u16, 110u16].into_iter().zip(lookup_ptrs) {
        let l_off = gsub.len();
        let rel = (l_off - lookup_list_off) as u16;
        gsub[ptr..ptr + 2].copy_from_slice(&rel.to_be_bytes());
        push_u16(&mut gsub, 1); // SingleSubst
        push_u16(&mut gsub, 0); // lookupFlag
        push_u16(&mut gsub, 1); // subTableCount
        push_u16(&mut gsub, 8); // subtableOffset relative to lookup
        push_u16(&mut gsub, 1); // substFormat = 1
        push_u16(&mut gsub, 6); // coverageOffset relative to subtable
        push_u16(&mut gsub, delta);
        push_u16(&mut gsub, 1); // coverage format 1
        push_u16(&mut gsub, 1); // glyphCount
        push_u16(&mut gsub, 10); // base gid 10
    }

    let write_hdr = |buf: &mut Vec<u8>, pos: usize, val: usize| {
        buf[pos..pos + 2].copy_from_slice(&(val as u16).to_be_bytes());
    };
    write_hdr(&mut gsub, script_list_off_pos, script_list_off);
    write_hdr(&mut gsub, feature_list_off_pos, feature_list_off);
    write_hdr(&mut gsub, lookup_list_off_pos, lookup_list_off);
    gsub
}

#[test]
fn gsub_vert_selects_lang_sys_with_default_dflt_and_feature_list_fallbacks() {
    let pan_cjk = build_pan_cjk_gsub(true, true, false);
    assert_eq!(
        VertSubstTable::parse_bytes_with_lang(&pan_cjk, Some(*b"JAN ")).lookup(10),
        Some(110)
    );
    assert_eq!(
        VertSubstTable::parse_bytes_with_lang(&pan_cjk, Some(*b"ZHT ")).lookup(10),
        Some(120)
    );
    // Unlisted language falls back to `hani` defaultLangSys (lookup 0 -> 100).
    assert_eq!(
        VertSubstTable::parse_bytes_with_lang(&pan_cjk, Some(*b"KOR ")).lookup(10),
        Some(100)
    );
    // `requiredFeatureIndex` is honored when featureIndexCount == 0.
    let pan_req = build_pan_cjk_gsub(true, false, true);
    assert_eq!(
        VertSubstTable::parse_bytes_with_lang(&pan_req, Some(*b"JAN ")).lookup(10),
        Some(110)
    );
    // Missing `hani` script falls back to `DFLT`.
    let dflt_only = build_pan_cjk_gsub(false, true, false);
    assert_eq!(
        VertSubstTable::parse_bytes_with_lang(&dflt_only, Some(*b"ZHT ")).lookup(10),
        Some(100)
    );
    // Missing ScriptList entries fall back to the full FeatureList scan (first lookup 0 -> 100).
    let no_scripts = build_pan_cjk_gsub(false, false, false);
    assert_eq!(
        VertSubstTable::parse_bytes_with_lang(&no_scripts, Some(*b"ZHT ")).lookup(10),
        Some(100)
    );
    assert_eq!(
        VertSubstTable::parse_bytes_with_lang(&pan_cjk, None).lookup(10),
        VertSubstTable::parse_bytes(&pan_cjk).lookup(10)
    );
    // Truncated input never panics.
    for cut in 0..pan_cjk.len() {
        let _ = VertSubstTable::parse_bytes_with_lang(&pan_cjk[..cut], Some(*b"ZHT "));
    }
}

#[test]
fn set_vertical_gsub_lang_tag_updates_tag_and_clears_glyph_cache() {
    let require_real_assets = crate::sys_util::real_assets_required_for_tests();
    let fonts_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../target/momoji-assets")
        .join("fonts");
    if !fonts_dir.join("NotoSerifJP-VF.ttf").is_file() {
        assert!(
            !require_real_assets,
            "missing required font assets under {}",
            fonts_dir.display()
        );
        return;
    }

    let mut fonts = SwashFontEngine::load_from_dir_strict_with_lang(&fonts_dir, None)
        .expect("all production fonts must load");
    assert_eq!(fonts.vertical_gsub_lang_tag(), None);

    let mut canvas = GrayCanvas::new(96, 96);
    fonts.draw_text(
        &mut canvas,
        "漢",
        8.0,
        72.0,
        TextStyle::new(WriterFontFamily::Mincho, 32.0, 0, 0x00),
        None,
    );
    assert!(!fonts.cached_glyphs().is_empty());

    // Setting the same tag is a no-op and preserves the glyph cache.
    fonts.set_vertical_gsub_lang_tag(None);
    assert!(!fonts.cached_glyphs().is_empty());

    // Switching the tag updates the stored tag and clears the glyph cache.
    fonts.set_vertical_gsub_lang_tag(Some(*b"ZHT "));
    assert_eq!(fonts.vertical_gsub_lang_tag(), Some(*b"ZHT "));
    assert!(fonts.cached_glyphs().is_empty());
}
