use super::*;
use crate::app::tests::editor_overlay::NoopDisplay;
use crate::hardware::KoboHardware;
use crate::kernel::{HardwareKeyStroke, KeyCode};
use crate::lexicon::zhuyin::{
    pack_syllable_key, parse_zhuyin_str, ZhuyinStore, ZHUYIN_FLAG_HAS_OKURIGANA,
    ZHUYIN_FLAG_IN_LEXICON,
};
use crate::lexicon::{CompositeLexicon, LexiconStore};
use crate::ui::{LexiconTab, ZhuyinTouchAction};
use std::sync::Arc;

fn build_test_mmlx_for_zhuyin() -> Vec<u8> {
    let entries = [
        ("揺れる", "ゆれる", "左右に動く", "左右や前後に動く。"),
        (
            "脆弱",
            "ぜいじゃく",
            "もろくて弱いさま",
            "もろくて弱いこと。",
        ),
    ];
    let g0 = [
        ("脆弱", "ぜいじゃく", "▽脆弱な基盤"),
        ("薄弱", "はくじゃく", "▽意志が薄弱だ"),
    ];
    let links = [("脆弱", 0u32), ("薄弱", 0u32)];

    let mut blob = Vec::new();
    let mut intern = |s: &str| -> (u32, u32) {
        let off = blob.len() as u32;
        blob.extend_from_slice(s.as_bytes());
        (off, s.len() as u32)
    };

    let mut sorted = entries.to_vec();
    sorted.sort_by(|a, b| {
        a.0.as_bytes()
            .cmp(b.0.as_bytes())
            .then_with(|| a.1.as_bytes().cmp(b.1.as_bytes()))
    });
    let mut reading_order: Vec<usize> = (0..sorted.len()).collect();
    reading_order.sort_by(|&a, &b| sorted[a].1.as_bytes().cmp(sorted[b].1.as_bytes()));

    let mut entry_table = Vec::new();
    for &(hw, rd, bn, df) in &sorted {
        for s in [hw, rd, bn, df] {
            let (o, l) = intern(s);
            entry_table.extend_from_slice(&o.to_le_bytes());
            entry_table.extend_from_slice(&l.to_le_bytes());
        }
    }
    let mut reading_table = Vec::new();
    for idx in reading_order {
        reading_table.extend_from_slice(&(idx as u32).to_le_bytes());
    }
    let mut sorted_links = links.to_vec();
    sorted_links.sort_by(|a, b| {
        a.0.as_bytes()
            .cmp(b.0.as_bytes())
            .then_with(|| a.1.cmp(&b.1))
    });
    let mut link_table = Vec::new();
    for (hw, gid) in sorted_links {
        let (o, l) = intern(hw);
        link_table.extend_from_slice(&o.to_le_bytes());
        link_table.extend_from_slice(&l.to_le_bytes());
        link_table.extend_from_slice(&gid.to_le_bytes());
    }
    let mut group_table = Vec::new();
    let mut member_table = Vec::new();
    let (lo, ll) = intern("弱いさま");
    let (no, nl) = intern("1. 「脆弱」は構造のもろさ。");
    group_table.extend_from_slice(&lo.to_le_bytes());
    group_table.extend_from_slice(&ll.to_le_bytes());
    group_table.extend_from_slice(&no.to_le_bytes());
    group_table.extend_from_slice(&nl.to_le_bytes());
    group_table.extend_from_slice(&0u32.to_le_bytes());
    group_table.extend_from_slice(&(g0.len() as u32).to_le_bytes());
    for &(sf, rd, us) in &g0 {
        for s in [sf, rd, us] {
            let (o, l) = intern(s);
            member_table.extend_from_slice(&o.to_le_bytes());
            member_table.extend_from_slice(&l.to_le_bytes());
        }
    }

    let mut out = Vec::new();
    out.extend_from_slice(b"MMLX");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(sorted.len() as u32).to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&(g0.len() as u32).to_le_bytes());
    out.extend_from_slice(&(links.len() as u32).to_le_bytes());
    out.extend_from_slice(&(blob.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&entry_table);
    out.extend_from_slice(&reading_table);
    out.extend_from_slice(&link_table);
    out.extend_from_slice(&group_table);
    out.extend_from_slice(&member_table);
    out.extend_from_slice(&blob);
    out
}

fn build_test_mmzy() -> Vec<u8> {
    let cui4 = parse_zhuyin_str("ㄘㄨㄟˋ").unwrap();
    let ruo4 = parse_zhuyin_str("ㄖㄨㄛˋ").unwrap();
    let yao2 = parse_zhuyin_str("ㄧㄠˊ").unwrap();
    let mut buckets = [
        (pack_syllable_key(cui4.0, cui4.1), vec![('脆', 0u16)]),
        (pack_syllable_key(ruo4.0, ruo4.1), vec![('弱', 0u16)]),
        (pack_syllable_key(yao2.0, yao2.1), vec![('揺', 0u16)]),
    ];
    buckets.sort_by_key(|(k, _)| *k);

    let mut skels = [
        (
            "揺",
            vec![("揺れる", "ゆれる", 200u16, ZHUYIN_FLAG_HAS_OKURIGANA)],
        ),
        (
            "脆弱",
            vec![("脆弱", "ぜいじゃく", 100u16, ZHUYIN_FLAG_IN_LEXICON)],
        ),
    ];
    skels.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));

    let mut sec1 = Vec::new();
    let mut sec2 = Vec::new();
    let mut kcur = 0u32;
    for (key, items) in &buckets {
        sec1.extend_from_slice(&key.to_le_bytes());
        sec1.extend_from_slice(&kcur.to_le_bytes());
        sec1.extend_from_slice(&(items.len() as u32).to_le_bytes());
        for &(ch, w) in items {
            sec2.extend_from_slice(&(ch as u32).to_le_bytes());
            sec2.extend_from_slice(&w.to_le_bytes());
            sec2.extend_from_slice(&0u16.to_le_bytes());
            kcur += 1;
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
    let mut ecur = 0u32;
    for (skel, entries) in &skels {
        let (so, sl) = intern(skel);
        sec3.extend_from_slice(&so.to_le_bytes());
        sec3.extend_from_slice(&sl.to_le_bytes());
        sec3.extend_from_slice(&ecur.to_le_bytes());
        sec3.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        for &(sf, rd, rank, flags) in entries {
            let (sfo, sfl) = intern(sf);
            let (rdo, rdl) = intern(rd);
            sec4.extend_from_slice(&sfo.to_le_bytes());
            sec4.extend_from_slice(&sfl.to_le_bytes());
            sec4.extend_from_slice(&rdo.to_le_bytes());
            sec4.extend_from_slice(&rdl.to_le_bytes());
            sec4.extend_from_slice(&rank.to_le_bytes());
            sec4.push(flags);
            sec4.push(0);
            ecur += 1;
        }
    }

    let mut out = Vec::new();
    out.extend_from_slice(b"MMZY");
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&(buckets.len() as u32).to_le_bytes());
    out.extend_from_slice(&kcur.to_le_bytes());
    out.extend_from_slice(&(skels.len() as u32).to_le_bytes());
    out.extend_from_slice(&ecur.to_le_bytes());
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

fn app_with_zhuyin(tag: &str) -> (WriterApp, TestSandbox) {
    let lex_store = LexiconStore::from_bytes(build_test_mmlx_for_zhuyin()).expect("valid mmlx");
    let zh_store = ZhuyinStore::from_bytes(build_test_mmzy()).expect("valid mmzy");
    let lexicon = Arc::new(CompositeLexicon::new_with_zhuyin(
        Some(lex_store),
        Some(zh_store),
    ));
    let sandbox = TestSandbox::new(&format!("app_{tag}"));
    let root = sandbox.root();
    let user_store = UserDictionaryStore::open(&root.join("dict"));
    let ime = build_ime_controller_with_lexicon(
        Box::new(EmptyKkcDictionary),
        user_store,
        Arc::clone(&lexicon),
    );
    let app = WriterApp::new(WriterAppDeps {
        config: AppConfig::default(),
        config_path: root.join("momoji.conf"),
        ime: Box::new(ime),
        lexicon,
        drafts: DraftRepository::open(root.join("drafts")),
        fonts: SwashFontEngine::empty(),
        bt: BluetoothService::spawn(
            Box::new(TestBluetoothBackend),
            Arc::new(crate::kernel::NoopHidProbe),
        ),
        device_state: DeviceState {
            brightness: 0,
            warmth: 0,
            battery_pct: 100,
            has_brightness: false,
            has_warmth: false,
            is_charging: true,
        },
        native_w: 600,
        native_h: 800,
    });
    (app, sandbox)
}

fn type_cuiruo(app: &mut WriterApp) {
    // ㄘㄨㄟˋ (H J O 4) + ㄖㄨㄛˋ (B J I 4)
    for key in [
        KeyCode::H,
        KeyCode::J,
        KeyCode::O,
        KeyCode::Num4,
        KeyCode::B,
        KeyCode::J,
        KeyCode::I,
        KeyCode::Num4,
    ] {
        app.handle_key_stroke(HardwareKeyStroke::simple(key));
    }
}

#[test]
fn zhuyin_lookup_inserts_with_mmlx_note_and_supports_undo() {
    let (mut app, root) = app_with_zhuyin("zhuyin_insert");
    app.doc_buffer_mut().set_text("基盤は。", None, true);
    app.doc_buffer_mut()
        .set_cursor_and_selection("基盤は".len(), None);

    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::F)),
        RefreshMode::ForceFull
    );
    type_cuiruo(&mut app);
    match app.editor_overlay() {
        Some(EditorOverlay::ZhuyinLookup(state)) => {
            assert_eq!(state.candidates.len(), 1);
            assert_eq!(state.candidates[0].surface, "脆弱");
            assert_eq!(state.candidates[0].reading, "ぜいじゃく");
            assert_eq!(state.candidates[0].brief_note, "もろくて弱いさま");
            assert!(state.candidates[0].in_lexicon);
        }
        other => panic!("expected ZhuyinLookup, got {other:?}"),
    }

    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter)),
        RefreshMode::ForceFull
    );
    assert!(app.editor_overlay().is_none());
    assert_eq!(app.doc_buffer().text(), "基盤は脆弱。");
    assert_eq!(
        app.handle_key_stroke(ctrl_stroke(KeyCode::Z)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().text(), "基盤は。");
    stop_test_app(app, root);
}

#[test]
fn zhuyin_tab_jumps_to_lexicon_and_inserts_synonym_at_paragraph_two_start() {
    let (mut app, root) = app_with_zhuyin("zhuyin_jump_lex");
    let text = "一段目。\n二段目。";
    app.doc_buffer_mut().set_text(text, None, true);
    app.doc_buffer_mut()
        .set_cursor_and_selection("一段目。\n".len(), None);

    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::with_mods(
            KeyCode::F3,
            true,
            false,
            false
        )),
        RefreshMode::ForceFull
    );
    type_cuiruo(&mut app);
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Tab)),
        RefreshMode::ForceFull
    );
    match app.editor_overlay() {
        Some(EditorOverlay::Lexicon(state)) => {
            assert_eq!(state.query_word, "脆弱");
            assert_eq!(state.active_tab, LexiconTab::Dictionary);
            assert_eq!(state.synonym_groups.len(), 1);
        }
        other => panic!("expected Lexicon overlay after Tab, got {other:?}"),
    }
    // Switch to Thesaurus tab and insert synonym `薄弱` at paragraph 2 start.
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Tab));
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter)),
        RefreshMode::ForceFull
    );
    assert_eq!(app.doc_buffer().text(), "一段目。\n薄弱二段目。");
    stop_test_app(app, root);
}

#[test]
fn zhuyin_focus_mode_allows_insert_blocks_selection_replace_and_handles_touch() {
    let (mut app, root) = app_with_zhuyin("zhuyin_focus_touch");
    let mut hw = KoboHardware::detect();
    let fb = NoopDisplay::new(600, 800);
    app.update_config(|c| c.draft_focus_mode = true);

    // Empty cursor forward-insert allowed in draft_focus_mode.
    app.doc_buffer_mut().set_text("心", None, true);
    app.doc_buffer_mut()
        .set_cursor_and_selection("心".len(), None);
    app.handle_key_stroke(ctrl_stroke(KeyCode::F));
    // ㄧㄠˊ (U L 6) -> 揺れる (okurigana)
    for key in [KeyCode::U, KeyCode::L, KeyCode::Num6] {
        app.handle_key_stroke(HardwareKeyStroke::simple(key));
    }
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    let layout = app.last_zhuyin_layout().expect("layout cached").clone();
    assert_eq!(layout.candidate_rows.len(), 1);
    let row = layout.candidate_rows[0].rect;
    assert_eq!(
        layout.hit_test(row.center_x(), row.center_y()),
        ZhuyinTouchAction::SelectCandidate(0)
    );
    let (nx, ny) = logical_to_native_tap(
        app.config().orientation,
        app.native_size().0,
        app.native_size().1,
        row.center_x(),
        row.center_y(),
    );
    assert_eq!(
        app.handle_touch_tap(nx, ny, &mut hw),
        RefreshMode::ForceFull
    );
    assert_eq!(app.doc_buffer().text(), "心揺れる");

    // Non-empty selection in draft_focus_mode opens read-only and blocks replace.
    app.doc_buffer_mut()
        .set_cursor_and_selection("心揺れる".len(), Some(0));
    app.handle_key_stroke(ctrl_stroke(KeyCode::F));
    type_cuiruo(&mut app);
    match app.editor_overlay() {
        Some(EditorOverlay::ZhuyinLookup(state)) => assert!(state.read_only),
        other => panic!("expected read-only ZhuyinLookup, got {other:?}"),
    }
    assert_eq!(
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter)),
        RefreshMode::QualityGc16
    );
    assert_eq!(app.doc_buffer().text(), "心揺れる");

    // Sleep teardown closes ZhuyinLookup cleanly.
    assert!(app.teardown_transient_modes(TeardownReason::Sleep));
    assert!(app.editor_overlay().is_none());
    stop_test_app(app, root);
}
