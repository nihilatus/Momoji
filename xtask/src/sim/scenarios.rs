use crate::sim::harness::{
    ScenarioResult, SimAssets, SimRenderOptions, SimSession, NATIVE_H, NATIVE_W,
};
use momoji::app::{ExitReason, RefreshMode};
use momoji::bluetooth::{PairingPrompt, PairingPromptKind, PairingUiAction};
use momoji::config::{ScreenOrientation, WriterFontFamily};
use momoji::display::Waveform;
use momoji::ime::{
    ImePhase, KeyCode, PhysicalKeyboardLayout, SpaceWidthMode, VerticalImeArrowMode,
    WritingDirection,
};
use momoji::input::{KeyboardLifecycle, SysfsKeyboardNode};
use momoji::ui::{
    compute_pairing_dialog_layout, compute_recovery_dialog_layout, menu_trigger_rect, BtDeviceRow,
    MenuTab, MenuTouchAction,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct ScenarioDef {
    pub id: &'static str,
    pub description: &'static str,
    pub run: fn(&SimAssets, Option<&Path>, SimRenderOptions) -> ScenarioResult,
}

pub fn all_scenarios() -> &'static [ScenarioDef] {
    &[
        ScenarioDef {
            id: "01_vertical_novel_typesetting",
            description: "縦書き小説輸入・標點捷徑・行頭禁則・刪除殘影 Phantom Gap 與 450ms 重排・Ctrl+S 存檔",
            run: run_01,
        },
        ScenarioDef {
            id: "02_ime_two_stage_and_homophones",
            description: "兩段式連文節轉換・同音異義語短註與雙區塊 Dirty-Rect・31s 學習詞頻持久化・用戶辭典短註",
            run: run_02,
        },
        ScenarioDef {
            id: "03_horizontal_and_typography",
            description: "横書き日英混排與長字不斷字換行・中英切換・US/JIS 配列・ゴシック/教科書体與集中打稿鎖定",
            run: run_03,
        },
        ScenarioDef {
            id: "04_five_tab_menu_and_four_orientations",
            description: "五分頁設定選單格點 Hit-Test 巡覽・前光同步・模擬藍牙裝置・0°/90°/180°/270° 四向觸控往返",
            run: run_04,
        },
        ScenarioDef {
            id: "05_modals_recovery_and_pairing",
            description: "啟動 .tmp 原稿復原對話框・Bluetooth SSP ConfirmPasskey 與 PIN 輸入彈窗生命週期",
            run: run_05,
        },
        ScenarioDef {
            id: "06_sleep_and_exit_screens",
            description: "直橫排休眠畫面經 DisplayBackend 輸出・兩段確認退出 Kobo・重啟／低電量關機狀態頁",
            run: run_06,
        },
    ]
}

fn check(cond: bool, msg: impl Into<String>) -> Result<(), String> {
    if cond {
        Ok(())
    } else {
        Err(msg.into())
    }
}

fn execute_scenario<F>(
    id: &'static str,
    description: &'static str,
    mut sess: SimSession,
    body: F,
) -> ScenarioResult
where
    F: FnOnce(&mut SimSession) -> Result<(), String>,
{
    let error = body(&mut sess).err();
    ScenarioResult {
        id: id.to_string(),
        description,
        frames: std::mem::take(&mut sess.frames),
        error,
    }
}

fn run_01(assets: &SimAssets, out_dir: Option<&Path>, options: SimRenderOptions) -> ScenarioResult {
    let id = "01_vertical_novel_typesetting";
    let desc =
        "縦書き小説輸入・標點捷徑・行頭禁則・刪除殘影 Phantom Gap 與 450ms 重排・Ctrl+S 存檔";
    let sess = SimSession::new(id, assets, out_dir, options);
    execute_scenario(id, desc, sess, |s| {
        s.render_initial();
        let init_calls = s.capture(
            "initial_blank",
            "初始空白原稿頁",
            "Landscape90 / VerticalRl 首次啟動全屏閃黑 GC16 刷新",
        )?;
        check(
            init_calls.len() == 1
                && init_calls[0].is_flashing
                && init_calls[0].waveform == Waveform::Gc16
                && usize::from(init_calls[0].w) == NATIVE_W
                && usize::from(init_calls[0].h) == NATIVE_H,
            format!("unexpected initial draw calls: {:?}", init_calls),
        )?;

        // Paragraph 1: novel punctuation shortcuts (--, ..., [])
        s.type_ascii("[kaze--no...oto]")?;
        s.press_key(KeyCode::Enter);
        s.press_key(KeyCode::Enter);

        // Paragraph 2: z[ / z] double brackets + ruby |<<>>
        s.type_ascii("z[")?;
        s.type_ascii("sakura|kumo<<yume>>no,yoru.")?;
        s.type_ascii("z]")?;
        s.press_key(KeyCode::Enter);
        s.press_key(KeyCode::Enter);

        // Paragraph 3: long kana prose spanning past 17 rows/col to trigger vertical column wrap & kinsoku
        s.type_ascii("madonosotoniwashiroiyukigashizukanifutteita.")?;
        s.press_key(KeyCode::Enter);

        let text = s.app.doc_buffer.text().to_string();
        for expected in [
            "「", "」", "――", "……", "『", "』", "｜", "《", "》", "、", "。",
        ] {
            check(
                text.contains(expected),
                format!(
                    "missing expected novel shortcut {:?} in {:?}",
                    expected, text
                ),
            )?;
        }
        check(
            s.app.config.direction == WritingDirection::VerticalRl,
            "expected VerticalRl direction",
        )?;

        s.capture(
            "novel_vertical_prose",
            "縦書き小說正文與符號捷徑",
            "驗證 --→――、...→……、[]→「」、z[/z]→『』、｜《》 與直排欄末禁則換行",
        )?;

        // Move cursor back into the middle of paragraph 3 to trigger PhantomDeletionGap
        for _ in 0..8 {
            s.press_key(KeyCode::Up);
        }
        s.press_key(KeyCode::Backspace);
        s.press_key(KeyCode::Backspace);
        check(
            s.app.has_phantom_gap(),
            "expected PhantomDeletionGap after mid-paragraph Backspace",
        )?;
        let gap_calls = s.capture(
            "phantom_deletion_gap",
            "刪除殘影延遲重排 (Phantom Deletion Gap)",
            "文中連續 Backspace 後暫時保留後方文字位置，僅以局部 GC16 清除被刪字元",
        )?;
        check(
            !gap_calls.is_empty() && gap_calls.iter().all(|c| !c.is_flashing),
            format!(
                "expected non-flashing partial calls during gap: {:?}",
                gap_calls
            ),
        )?;

        // Advance virtual clock by 450ms (> 400ms threshold) -> deferred reflow executes
        s.advance_time_and_tick(Duration::from_millis(450));
        check(
            !s.app.has_phantom_gap(),
            "expected PhantomDeletionGap to clear after 450ms",
        )?;
        s.capture(
            "after_phantom_reflow",
            "450ms 後延遲重排完成",
            "虛擬時間推進 450ms 後自動清除 Phantom Gap 並完成正確排版重排",
        )?;

        // Undo -> Redo -> Ctrl+S atomic save
        let before_undo = s.app.doc_buffer.text().to_string();
        s.press_ctrl(KeyCode::Z);
        check(
            s.app.doc_buffer.text() != before_undo,
            "Ctrl+Z should undo deletion",
        )?;
        s.press_ctrl(KeyCode::Y);
        check(
            s.app.doc_buffer.text() == before_undo,
            "Ctrl+Y should redo back to deleted state",
        )?;
        s.press_ctrl(KeyCode::S);
        check(!s.app.doc_dirty, "Ctrl+S must clear doc_dirty")?;
        let saved_path = s.sandbox_dir.join("drafts").join(&s.app.current_draft_id);
        let disk_text = fs::read_to_string(&saved_path)
            .map_err(|e| format!("failed reading saved draft {}: {}", saved_path.display(), e))?;
        check(
            disk_text == s.app.doc_buffer.text(),
            "saved file content must match buffer",
        )?;

        Ok(())
    })
}

fn run_02(assets: &SimAssets, out_dir: Option<&Path>, options: SimRenderOptions) -> ScenarioResult {
    let id = "02_ime_two_stage_and_homophones";
    let desc =
        "兩段式連文節轉換・同音異義語短註與雙區塊 Dirty-Rect・31s 學習詞頻持久化・用戶辭典短註";
    let sess = SimSession::new_with_seed(id, assets, out_dir, options, |sandbox| {
        let dict_dir = sandbox.join("dict");
        let _ = fs::create_dir_all(&dict_dir);
        let _ = fs::write(
            dict_dir.join("user_dict.tsv"),
            "あおい\t葵\t人名\t主人公・姉\n",
        );
    });
    execute_scenario(id, desc, sess, |s| {
        s.render_initial();

        // Stage 0: PreEdit
        s.type_ascii("kyouhaiitenkidesune")?;
        check(
            s.app.ime.phase() == ImePhase::PreEdit,
            "expected PreEdit phase",
        )?;
        s.capture(
            "preedit_kana",
            "組字階段 (PreEdit)",
            "輸入假名時不彈出候選視窗，僅行內標記細虛線維持畫面安靜",
        )?;

        // Stage 1: First Space -> InlineConvert without candidate bar
        s.press_key(KeyCode::Space);
        let ime_st = s.app.ime.render_state();
        check(
            ime_st.phase == ImePhase::InlineConvert,
            format!("expected InlineConvert, got {:?}", ime_st.phase),
        )?;
        check(
            s.app.last_candidate_bar().is_none(),
            "candidate bar must remain hidden on first Space",
        )?;
        check(
            ime_st.inline_text.contains("今日") && ime_st.inline_text.contains("天気"),
            format!("unexpected inline conversion: {:?}", ime_st.inline_text),
        )?;
        s.capture(
            "inline_convert",
            "第 1 段：行內連文節轉換",
            "第 1 次 Space 透過 Lattice + Viterbi 行內轉換「今日はいい天気ですね」，底欄保持安靜",
        )?;

        // Commit sentence
        s.press_key(KeyCode::Enter);
        check(
            s.app.ime.phase() == ImePhase::Idle,
            "expected Idle after Enter",
        )?;
        check(
            s.app.doc_buffer.text().contains("今日") && s.app.doc_buffer.text().contains("天気"),
            "committed text should contain 今日 and 天気",
        )?;
        s.press_key(KeyCode::Enter);

        // Homophone note + 2-rect dirty split on CandidateBar transition
        s.type_ascii("hakaru")?;
        check(
            s.app.ime.phase() == ImePhase::PreEdit,
            "expected PreEdit for はかる",
        )?;
        // Drain pending calls up to PreEdit so the next capture isolates PreEdit -> CandidateBar
        let _ = s.display.take_calls();

        // Down from PreEdit converts はかる (3 chars) -> 測る (2 chars) AND opens CandidateBar,
        // guaranteeing two disjoint dirty rects (body cursor/underline + bottom candidate bar & note)
        // in both real-font and asset-free builds.
        s.press_key(KeyCode::Down);
        check(
            s.app.ime.phase() == ImePhase::CandidateBar,
            "expected CandidateBar after Down",
        )?;
        let bar = s
            .app
            .last_candidate_bar()
            .cloned()
            .ok_or("candidate bar layout missing")?;
        check(
            bar.slots.len() >= 2,
            format!("expected >= 2 candidate slots, got {}", bar.slots.len()),
        )?;
        check(
            bar.note_text.is_some(),
            "expected Pomera-style homophone usage note for はかる",
        )?;
        let cand_calls = s.capture(
            "candidate_bar_homophone_note",
            "第 2 段：底欄選字列＋同音語短註 (雙區塊 Dirty-Rect)",
            "正文注目文節與底部 76px 選字列／同音用法短註拆分為 2 個不相交局部刷新矩形",
        )?;
        check(
            cand_calls.len() == 2 && cand_calls.iter().all(|c| !c.is_flashing),
            format!(
                "expected 2 disjoint non-flashing dirty rects for body + candidate bar, got {:?}",
                cand_calls
            ),
        )?;

        // Tap 2nd candidate slot via touch hit-test -> commits & marks learning dirty
        let second_slot = bar.slots[1].clone();
        s.tap_rect_center(second_slot.rect);
        check(
            s.app.ime.phase() == ImePhase::Idle,
            "tapping candidate slot should commit single-clause conversion",
        )?;
        check(
            s.app.doc_buffer.text().contains(&second_slot.surface),
            format!(
                "doc buffer {:?} should contain tapped candidate {:?}",
                s.app.doc_buffer.text(),
                second_slot.surface
            ),
        )?;
        check(
            s.app.ime.kkc_engine.user_store.is_learning_dirty(),
            "picking candidate must mark learning frequency dirty",
        )?;

        // Advance virtual clock 31s -> unified autosave flushes manuscript, config, and learned_freq.tsv
        s.advance_time_and_tick(Duration::from_secs(31));
        check(
            !s.app.ime.kkc_engine.user_store.is_learning_dirty(),
            "expected learning dirty cleared after 31s autosave",
        )?;
        check(
            !s.app.doc_dirty,
            "expected doc_dirty cleared after 31s autosave",
        )?;
        let learned_path = s.sandbox_dir.join("dict/learned_freq.tsv");
        let learned_tsv = fs::read_to_string(&learned_path)
            .map_err(|e| format!("learned_freq.tsv not persisted: {}", e))?;
        check(
            learned_tsv.contains(&second_slot.surface),
            format!(
                "learned_freq.tsv missing {:?}: {}",
                second_slot.surface, learned_tsv
            ),
        )?;

        // Custom user dictionary note check (あおい -> 葵 / 主人公・姉)
        s.press_key(KeyCode::Enter);
        s.type_ascii("aoi")?;
        s.press_key(KeyCode::Down);
        let max_steps = s.app.ime.render_state().active_candidates.len().max(1);
        for _ in 0..max_steps {
            let st = s.app.ime.render_state();
            if st
                .active_candidates
                .get(st.selected_candidate_index)
                .is_some_and(|c| c.surface == "葵")
            {
                break;
            }
            s.press_key(KeyCode::Space);
        }
        let st = s.app.ime.render_state();
        check(
            st.active_candidates
                .get(st.selected_candidate_index)
                .is_some_and(|c| c.surface == "葵"),
            format!(
                "expected user dict candidate '葵' among {:?}",
                st.active_candidates
                    .iter()
                    .map(|c| c.surface.as_str())
                    .collect::<Vec<_>>()
            ),
        )?;
        let aoi_bar = s
            .app
            .last_candidate_bar()
            .cloned()
            .ok_or("candidate bar missing for aoi")?;
        check(
            aoi_bar
                .note_text
                .as_deref()
                .is_some_and(|note| note.contains("主人公・姉")),
            format!("unexpected user dict note: {:?}", aoi_bar.note_text),
        )?;
        s.capture(
            "user_dict_note",
            "自訂用戶辭典人名短註",
            "切換至自訂 user_dict.tsv 詞條「葵」並顯示用法短註「主人公・姉」",
        )?;

        Ok(())
    })
}

fn run_03(assets: &SimAssets, out_dir: Option<&Path>, options: SimRenderOptions) -> ScenarioResult {
    let id = "03_horizontal_and_typography";
    let desc =
        "横書き日英混排與長字不斷字換行・中英切換・US/JIS 配列・ゴシック/教科書体與集中打稿鎖定";
    let sess = SimSession::new(id, assets, out_dir, options);
    execute_scenario(id, desc, sess, |s| {
        s.render_initial();
        let _ = s.display.take_calls();

        // Switch to Horizontal via Ctrl+L -> ForceFull
        s.press_ctrl(KeyCode::L);
        check(
            s.app.config.direction == WritingDirection::Horizontal,
            "Ctrl+L should switch to Horizontal",
        )?;

        // Switch to direct English input via Ctrl+Space
        s.press_ctrl(KeyCode::Space);
        check(
            !s.app.config.ime.japanese_mode,
            "Ctrl+Space should toggle to direct English mode",
        )?;
        s.type_ascii("Momoji Writer Deck Supercalifragilisticexpialidocious wrap check ")?;

        // US vs JIS physical layout check on KeyCode::LeftBracket
        s.press_key(KeyCode::LeftBracket);
        check(
            s.app.doc_buffer.text().ends_with('['),
            "US LeftBracket should emit '['",
        )?;

        // Open menu -> Input tab -> switch to JIS -> close menu -> LeftBracket emits '@'
        let (lw, lh) = s.logical_size();
        s.tap_rect_center(menu_trigger_rect(lw, lh));
        s.tap_menu_exact(MenuTouchAction::SelectTab(MenuTab::Input))?;
        s.tap_menu_exact(MenuTouchAction::SetKeyboardLayout(
            PhysicalKeyboardLayout::Jis,
        ))?;
        s.tap_menu_exact(MenuTouchAction::CloseMenu)?;
        s.press_key(KeyCode::LeftBracket);
        check(
            s.app.doc_buffer.text().ends_with('@'),
            "JIS LeftBracket should emit '@'",
        )?;
        s.press_key(KeyCode::Enter);

        // Switch back to US + Japanese mode and type Japanese line
        s.tap_rect_center(menu_trigger_rect(lw, lh));
        s.tap_menu_exact(MenuTouchAction::SelectTab(MenuTab::Input))?;
        s.tap_menu_exact(MenuTouchAction::SetKeyboardLayout(
            PhysicalKeyboardLayout::Us,
        ))?;
        s.tap_menu_exact(MenuTouchAction::SetJapaneseMode(true))?;
        s.tap_menu_exact(MenuTouchAction::CloseMenu)?;

        s.type_ascii("yokogaki,to,eigo,konzai,no,gyoumatu,orikaeshi.")?;
        s.hw.state.is_charging = true;
        s.app.device_state = momoji::hardware::HardwareBackend::read_state(&mut s.hw);
        s.press_key(KeyCode::Enter);
        s.capture(
            "horizontal_mixed_text",
            "横書き日英混排與長單字不斷字換行 (充電狀態列)",
            "驗證橫排下長英文單字整體換行、US/JIS 實體鍵位差異、中英切換與充電中狀態列",
        )?;

        // Open menu -> Text tab -> Gothic + weight +3
        s.tap_rect_center(menu_trigger_rect(lw, lh));
        s.tap_menu_exact(MenuTouchAction::SelectTab(MenuTab::Text))?;
        s.tap_menu_exact(MenuTouchAction::SetFontFamily(WriterFontFamily::Gothic))?;
        s.tap_menu_exact(MenuTouchAction::SetFontWeight(3))?;
        check(
            s.app.config.font_family == WriterFontFamily::Gothic && s.app.config.font_weight == 3,
            "Text tab should apply Gothic family and weight +3",
        )?;
        s.capture(
            "text_tab_gothic_bold",
            "[ 文字 ] 分頁：ゴシック＋字重 +3 預覽",
            "即時示範句預覽並調整 Variable Font wght 軸至くっきり (+3)",
        )?;

        // Switch to Kyokasho, close menu, toggle Ctrl+D focus mode
        s.tap_menu_exact(MenuTouchAction::SetFontFamily(WriterFontFamily::Kyokasho))?;
        s.tap_menu_exact(MenuTouchAction::CloseMenu)?;
        s.press_ctrl(KeyCode::D);
        check(
            s.app.config.draft_focus_mode,
            "Ctrl+D should enable draft focus mode",
        )?;
        check(
            s.press_key(KeyCode::Left) == RefreshMode::None,
            "Left arrow must be locked in draft focus mode",
        )?;
        s.capture(
            "horizontal_kyokasho_focus_mode",
            "教科書体＋集中打稿模式 (Ctrl+D)",
            "橫排切換教科書体、顯示充電中電池狀態並開啟集中打稿模式（鎖定回頭游標與剪貼）",
        )?;

        Ok(())
    })
}

fn run_04(assets: &SimAssets, out_dir: Option<&Path>, options: SimRenderOptions) -> ScenarioResult {
    let id = "04_five_tab_menu_and_four_orientations";
    let desc =
        "五分頁設定選單格點 Hit-Test 巡覽・前光同步・模擬藍牙裝置・0°/90°/180°/270° 四向觸控往返";
    let sess = SimSession::new_with_seed(id, assets, out_dir, options, |sandbox| {
        let drafts_dir = sandbox.join("drafts");
        let _ = fs::create_dir_all(&drafts_dir);
        let _ = fs::write(drafts_dir.join("draft_01.txt"), "第一章　夜汽車");
        let _ = fs::write(drafts_dir.join("draft_02.txt"), "第二章　朝霧の駅");
        let _ = fs::write(drafts_dir.join("draft_03.txt"), "第三章　雪国の灯");
        let _ = fs::write(drafts_dir.join("draft_04.txt"), "第四章　風の峠道");
        let _ = fs::write(drafts_dir.join("draft_05.txt"), "第五章　星の海岸");
        let _ = fs::write(drafts_dir.join("draft_06.txt"), "第六章　春の便り");
        let _ = fs::write(sandbox.join("momoji.conf"), "last_draft_id=draft_01.txt\n");
    });
    execute_scenario(id, desc, sess, |s| {
        {
            let mut st = s.bt_state.lock().unwrap();
            st.powered = true;
            st.status_text = "接続済: HHKB-Hybrid_1".to_string();
            st.devices = vec![
                BtDeviceRow {
                    mac: "11:22:33:44:55:66".into(),
                    name: "HHKB-Hybrid_1".into(),
                    paired: true,
                    connected: true,
                    is_hid_candidate: true,
                    is_keyboard_hint: true,
                },
                BtDeviceRow {
                    mac: "AA:BB:CC:DD:EE:FF".into(),
                    name: "WriterDeck KB".into(),
                    paired: false,
                    connected: false,
                    is_hid_candidate: true,
                    is_keyboard_hint: true,
                },
            ];
            st.uhid_nodes = vec![SysfsKeyboardNode {
                name: "HHKB-Hybrid_1".into(),
                uniq: None,
                phys: None,
                sysfs_path: PathBuf::from("/sys/devices/virtual/misc/uhid/input/input3/event3"),
            }];
        }
        s.app.handle_keyboard_lifecycle_changed(
            Some("HHKB-Hybrid_1".into()),
            KeyboardLifecycle::ReaderAttached,
        );
        s.render_initial();

        // Open menu via bottom-right [ ☰ ] trigger
        let (lw, lh) = s.logical_size();
        s.tap_rect_center(menu_trigger_rect(lw, lh));
        check(
            s.app.menu_open,
            "tapping menu trigger must open overlay menu",
        )?;

        // 1. Basic tab: frontlight + warmth via grid hit-test
        s.tap_menu_exact(MenuTouchAction::SetBrightness(40))?;
        s.tap_menu_exact(MenuTouchAction::SetWarmth(30))?;
        check(
            s.hw.state.brightness == 40
                && s.hw.state.warmth == 30
                && s.app.config.brightness == Some(40)
                && s.app.config.warmth == Some(30),
            format!(
                "frontlight mismatch: hw=({}, {}), cfg=({:?}, {:?})",
                s.hw.state.brightness,
                s.hw.state.warmth,
                s.app.config.brightness,
                s.app.config.warmth
            ),
        )?;
        s.capture(
            "tab_basic",
            "設定選單 [ 基本 ] 分頁",
            "透過格點反查點擊前光亮度 40% 與色溫 30%，驗證 VirtualHardware 與 AppConfig 同步",
        )?;

        // 2. Text tab
        s.tap_menu_exact(MenuTouchAction::SelectTab(MenuTab::Text))?;
        s.capture(
            "tab_text",
            "設定選單 [ 文字 ] 分頁",
            "字型預覽與尺寸／粗細／書體選單",
        )?;

        // 3. Input tab
        s.tap_menu_exact(MenuTouchAction::SelectTab(MenuTab::Input))?;
        s.tap_menu_exact(MenuTouchAction::SetSpaceWidthMode(
            SpaceWidthMode::MarkdownHalfWidth,
        ))?;
        s.tap_menu_exact(MenuTouchAction::SetVerticalArrowMode(
            VerticalImeArrowMode::VisualDirection,
        ))?;
        check(
            s.app.config.ime.space_width_mode == SpaceWidthMode::MarkdownHalfWidth
                && s.app.config.ime.vertical_arrow_mode == VerticalImeArrowMode::VisualDirection,
            "Input tab toggles must update ImePrefs",
        )?;
        s.capture(
            "tab_input",
            "設定選單 [ 入力 ] 分頁",
            "切換空白鍵半角 MD 與縱書轉換視覺方向鍵模式",
        )?;

        // 4. Draft tab
        s.tap_menu_exact(MenuTouchAction::SelectTab(MenuTab::Draft))?;
        check(
            s.app.drafts.summaries().len() >= 2,
            "Draft tab should list seeded drafts",
        )?;
        s.capture(
            "tab_draft",
            "設定選單 [ 原稿 ] 分頁",
            "列出本機草稿清單並顯示字數與原稿用紙枚數",
        )?;

        // 5. Bluetooth tab
        s.tap_menu_exact(MenuTouchAction::SelectTab(MenuTab::Bluetooth))?;
        check(
            s.drain_bt_until(
                |app| app.bt.latest().devices.len() == 2,
                Duration::from_secs(2),
            ),
            "Bluetooth tab failed waiting for mock device list",
        )?;
        s.capture(
            "tab_bluetooth",
            "設定選單 [ 接続 ] 分頁",
            "顯示模擬藍牙裝置清單與作用中 HHKB-Hybrid_1 鍵盤狀態",
        )?;

        // Close menu and write text for orientation screenshots
        s.tap_menu_exact(MenuTouchAction::CloseMenu)?;
        check(!s.app.menu_open, "CloseMenu must close overlay menu")?;
        s.type_ascii("kaiten,hyouji,tesuto.")?;
        s.press_key(KeyCode::Enter);

        // Cycle through all 4 orientations via Ctrl+O and verify native touch round-trip on each
        let expected_sequence = [
            (
                ScreenOrientation::Portrait180,
                "orient_portrait180",
                "四向旋轉：縦 180°",
            ),
            (
                ScreenOrientation::Landscape270,
                "orient_landscape270",
                "四向旋轉：横 270°",
            ),
            (
                ScreenOrientation::Portrait0,
                "orient_portrait0",
                "四向旋轉：縦 0°",
            ),
            (
                ScreenOrientation::Landscape90,
                "orient_landscape90",
                "四向旋轉：横 90°",
            ),
        ];

        for (expected_orient, slug, title) in expected_sequence {
            s.press_ctrl(KeyCode::O);
            check(
                s.app.config.orientation == expected_orient,
                format!(
                    "expected orientation {:?}, got {:?}",
                    expected_orient, s.app.config.orientation
                ),
            )?;
            let (lw, lh) = s.logical_size();
            check(
                (lw, lh) == expected_orient.logical_size(NATIVE_W, NATIVE_H),
                "logical size mismatch for orientation",
            )?;
            s.capture(
                slug,
                title,
                "驗證 Ctrl+O 旋轉、Native->Logical 反投影與觸控座標嚴格對稱",
            )?;

            // Verify menu trigger touch works at this orientation, then close via Escape
            s.tap_rect_center(menu_trigger_rect(lw, lh));
            check(
                s.app.menu_open,
                format!("menu trigger failed at orientation {:?}", expected_orient),
            )?;
            s.press_key(KeyCode::Escape);
            check(!s.app.menu_open, "Escape should close menu")?;
            let _ = s.display.take_calls();
        }

        Ok(())
    })
}

fn run_05(assets: &SimAssets, out_dir: Option<&Path>, options: SimRenderOptions) -> ScenarioResult {
    let id = "05_modals_recovery_and_pairing";
    let desc = "啟動 .tmp 原稿復原對話框・Bluetooth SSP ConfirmPasskey 與 PIN 輸入彈窗生命週期";
    let sess = SimSession::new_with_seed(id, assets, out_dir, options, |sandbox| {
        let drafts_dir = sandbox.join("drafts");
        let _ = fs::create_dir_all(&drafts_dir);
        let _ = fs::write(drafts_dir.join("draft_1.txt"), "古い原稿");
        let _ = fs::write(
            drafts_dir.join("draft_1.txt.tmp"),
            "クラッシュ直前の最新原稿",
        );
        let _ = fs::write(sandbox.join("momoji.conf"), "last_draft_id=draft_1.txt\n");
    });
    execute_scenario(id, desc, sess, |s| {
        check(
            s.app.has_pending_recovery(),
            "seeded .tmp file must surface startup recovery modal",
        )?;
        s.render_initial();
        s.capture(
            "recovery_dialog",
            "啟動異常復原確認對話框",
            "偵測殘留 .tmp 暫存原稿並比較字數與修改時間供使用者觸控選擇",
        )?;

        let (lw, lh) = s.logical_size();
        let rec_layout = compute_recovery_dialog_layout(lw, lh);
        s.tap_rect_center(rec_layout.accept_btn);
        check(
            !s.app.has_pending_recovery(),
            "tapping accept button must resolve recovery candidate",
        )?;
        check(
            s.app.doc_buffer.text().contains("クラッシュ直前の最新原稿"),
            format!("unexpected recovered text: {:?}", s.app.doc_buffer.text()),
        )?;
        s.capture(
            "after_recovery_accepted",
            "復原套用完成後正文",
            "點擊復旧按鈕後立即將暫存內容覆寫正式檔並關閉對話框",
        )?;

        // Pairing modal lifecycle
        let actions: Arc<Mutex<Vec<PairingUiAction>>> = Arc::new(Mutex::new(Vec::new()));
        let actions_cb = Arc::clone(&actions);
        let sink = s.app.bt.pairing_sink();
        sink.set_responder(Arc::new(move |act| {
            actions_cb.lock().unwrap().push(act);
        }));

        let p1 = sink.next_prompt_id();
        let fixture = momoji_test_support::pairing_prompt("writerdeck_confirm_839201");
        sink.show(PairingPrompt {
            id: p1,
            kind: PairingPromptKind::ConfirmPasskey,
            device_mac: fixture.device_mac,
            device_name: fixture.device_name,
            code: fixture.code,
            entered: fixture.entered,
            summary: fixture.summary,
            confirmed_by_user: false,
        });
        s.tick_and_render();
        check(
            actions
                .lock()
                .unwrap()
                .contains(&PairingUiAction::Rendered { prompt_id: p1 }),
            "rendering pairing modal must dispatch PairingUiAction::Rendered",
        )?;
        check(
            s.display.wait_calls() >= 1,
            "rendering pairing modal must call wait_for_complete before acking Bluedroid",
        )?;
        s.capture(
            "pairing_confirm_passkey",
            "藍牙配對數字比對彈窗 (ConfirmPasskey)",
            "顯示 6 位確認碼並在 wait_for_complete 完成後回送 Rendered 通知",
        )?;

        let active_p1 = s
            .app
            .bt
            .active_pairing_prompt()
            .cloned()
            .ok_or("active pairing prompt missing")?;
        let pair_layout = compute_pairing_dialog_layout(lw, lh, &active_p1);
        let confirm_btn = pair_layout
            .confirm_btn
            .ok_or("confirm_btn missing on unconfirmed ConfirmPasskey")?;
        s.tap_rect_center(confirm_btn);
        check(
            actions
                .lock()
                .unwrap()
                .contains(&PairingUiAction::Confirm { prompt_id: p1 }),
            "tapping Confirm button must dispatch PairingUiAction::Confirm",
        )?;
        check(
            s.app
                .bt
                .active_pairing_prompt()
                .is_some_and(|p| p.confirmed_by_user),
            "prompt must transition to confirmed_by_user=true",
        )?;
        s.capture(
            "pairing_confirmed_waiting",
            "使用者確認後等待對方完成配對",
            "隱藏確認鈕並提示使用者於鍵盤／裝置端完成操作",
        )?;

        let p2 = sink.next_prompt_id();
        let fixture = momoji_test_support::pairing_prompt("hhkb_enter_420719");
        sink.show(PairingPrompt {
            id: p2,
            kind: PairingPromptKind::EnterOnKeyboard,
            device_mac: fixture.device_mac,
            device_name: fixture.device_name,
            code: fixture.code,
            entered: fixture.entered,
            summary: fixture.summary,
            confirmed_by_user: false,
        });
        s.tick_and_render();
        s.capture(
            "pairing_enter_pin",
            "藍牙鍵盤 PIN 輸入彈窗 (EnterOnKeyboard)",
            "提示於實體藍牙鍵盤輸入顯示數字並按 Enter",
        )?;

        s.press_key(KeyCode::Escape);
        check(
            actions
                .lock()
                .unwrap()
                .contains(&PairingUiAction::Cancel { prompt_id: p2 }),
            "Escape must dispatch PairingUiAction::Cancel",
        )?;
        check(
            s.app.bt.active_pairing_prompt().is_none(),
            "Escape must dismiss pairing prompt",
        )?;

        Ok(())
    })
}

fn run_06(assets: &SimAssets, out_dir: Option<&Path>, options: SimRenderOptions) -> ScenarioResult {
    let id = "06_sleep_and_exit_screens";
    let desc = "直橫排休眠畫面經 DisplayBackend 輸出・兩段確認退出 Kobo・重啟／低電量關機狀態頁";
    let sess = SimSession::new(id, assets, out_dir, options);
    execute_scenario(id, desc, sess, |s| {
        s.render_initial();
        let _ = s.display.take_calls();

        // Sleep screen: VerticalRl + Landscape90 via VirtualEinkDisplay::draw_gray
        s.render_sleep_to_display()?;
        let sleep_v_calls = s.capture(
            "sleep_vertical_landscape90",
            "休眠畫面（縦書き / Landscape90）",
            "直接透過 VirtualEinkDisplay::draw_gray(Gc16, flashing=true) 輸出「一行書けば、一行進む。」",
        )?;
        check(
            sleep_v_calls.len() == 1
                && sleep_v_calls[0].is_flashing
                && sleep_v_calls[0].waveform == Waveform::Gc16
                && usize::from(sleep_v_calls[0].w) == NATIVE_W
                && usize::from(sleep_v_calls[0].h) == NATIVE_H,
            format!("unexpected sleep draw calls: {:?}", sleep_v_calls),
        )?;
        if assets.is_real() {
            check(
                s.display.panel_pixels().iter().any(|&p| p < 0xFF),
                "sleep screen with real fonts must render visible ink",
            )?;
        }

        // Switch to Portrait0 + Horizontal and render sleep screen again
        for _ in 0..3 {
            s.press_ctrl(KeyCode::O);
        }
        s.press_ctrl(KeyCode::L);
        check(
            s.app.config.orientation == ScreenOrientation::Portrait0
                && s.app.config.direction == WritingDirection::Horizontal,
            "expected Portrait0 + Horizontal",
        )?;
        let _ = s.display.take_calls();
        s.render_sleep_to_display()?;
        s.capture(
            "sleep_horizontal_portrait0",
            "休眠畫面（横書き / Portrait0）",
            "依目前螢幕旋轉與橫書設定繪製橫排休眠頁",
        )?;

        // Two-stage exit confirmation in overlay menu
        let (lw, lh) = s.logical_size();
        s.tap_rect_center(menu_trigger_rect(lw, lh));
        s.tap_menu_exact(MenuTouchAction::ArmExitConfirm)?;
        check(
            s.app.exit_confirm_armed && !s.app.exit_requested,
            "first tap must arm exit confirmation without exiting",
        )?;
        s.capture(
            "exit_confirm_armed",
            "兩段退出確認武裝態",
            "點擊「Koboに戻る」後進入「もう一度タップで終了」高對比確認狀態",
        )?;

        s.tap_menu_exact(MenuTouchAction::ConfirmExit)?;
        check(
            s.app.exit_requested && s.app.exit_reason == Some(ExitReason::ReturnToKobo),
            "second tap must request ReturnToKobo exit",
        )?;

        // Render reboot and low-battery shutdown status screens via VirtualEinkDisplay
        let _ = s.display.take_calls();
        s.render_status_to_display("Returning to Kobo...\n\nRebooting cleanly...")?;
        let reboot_calls = s.capture(
            "status_return_to_kobo",
            "退出狀態頁（返回 Kobo 重開機）",
            "ExitReason::ReturnToKobo 經 VirtualEinkDisplay 輸出閃黑全刷狀態畫面",
        )?;
        check(
            reboot_calls.len() == 1
                && reboot_calls[0].is_flashing
                && reboot_calls[0].waveform == Waveform::Gc16,
            "reboot status screen must submit flashing Gc16",
        )?;

        s.render_status_to_display("Low battery.\nDraft saved. Powering off...")?;
        let lowbat_calls = s.capture(
            "status_low_battery",
            "退出狀態頁（低電量存檔關機）",
            "ExitReason::LowBattery (exit 42) 經 VirtualEinkDisplay 輸出關機前提示畫面",
        )?;
        check(
            lowbat_calls.len() == 1
                && lowbat_calls[0].is_flashing
                && lowbat_calls[0].waveform == Waveform::Gc16,
            "low-battery status screen must submit flashing Gc16",
        )?;

        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::image::{unproject_native_to_logical, write_grayscale_png, write_rgb_png};
    use momoji::render::GrayCanvas;

    #[test]
    fn all_headless_scenarios_pass_without_external_assets() {
        let opts = SimRenderOptions {
            write_pngs: false,
            dirty_overlay: false,
            native_orientation: false,
        };
        for def in all_scenarios() {
            let res = (def.run)(&SimAssets::Empty, None, opts);
            assert!(
                res.error.is_none(),
                "scenario {} failed: {:?}",
                def.id,
                res.error
            );
            assert!(
                !res.frames.is_empty(),
                "scenario {} produced zero frames",
                def.id
            );
        }
    }

    #[test]
    fn unproject_native_to_logical_inverts_project_to_native_for_all_orientations() {
        let nw = 64;
        let nh = 96;
        for orient in ScreenOrientation::ALL {
            let (lw, lh) = orient.logical_size(nw, nh);
            let mut canvas = GrayCanvas::new(lw, lh);
            for y in 0..lh {
                for x in 0..lw {
                    let val = ((x * 7 + y * 13) & 0xFF) as u8;
                    canvas.pixels[y * lw + x] = val;
                }
            }
            let mut native = vec![0xFFu8; nw * nh];
            canvas.project_to_native(orient, nw, nh, &mut native);
            let (uw, uh, unproj) = unproject_native_to_logical(&native, nw, nh, orient);
            assert_eq!((uw, uh), (lw, lh));
            assert_eq!(unproj, canvas.pixels, "mismatch on {:?}", orient);
        }
    }

    #[test]
    fn png_encoders_produce_valid_grayscale_and_rgb_files() {
        let tmp_dir = std::env::temp_dir().join(format!("momoji_png_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&tmp_dir);
        let gray_path = tmp_dir.join("gray.png");
        let rgb_path = tmp_dir.join("rgb.png");

        let gray = vec![0x80u8; 8 * 6];
        write_grayscale_png(&gray_path, 8, 6, &gray).unwrap();
        let gray_bytes = fs::read(&gray_path).unwrap();
        assert_eq!(&gray_bytes[..8], b"\x89PNG\r\n\x1a\n");

        let decoder = png::Decoder::new(fs::File::open(&gray_path).unwrap());
        let mut reader = decoder.read_info().unwrap();
        let mut out = vec![0u8; reader.output_buffer_size()];
        let info = reader.next_frame(&mut out).unwrap();
        assert_eq!((info.width, info.height), (8, 6));
        assert_eq!(&out[..info.buffer_size()], &gray[..]);

        let rgb = vec![0x2Au8; 4 * 5 * 3];
        write_rgb_png(&rgb_path, 4, 5, &rgb).unwrap();
        let decoder_rgb = png::Decoder::new(fs::File::open(&rgb_path).unwrap());
        let mut reader_rgb = decoder_rgb.read_info().unwrap();
        let mut out_rgb = vec![0u8; reader_rgb.output_buffer_size()];
        let info_rgb = reader_rgb.next_frame(&mut out_rgb).unwrap();
        assert_eq!((info_rgb.width, info_rgb.height), (4, 5));
        assert_eq!(&out_rgb[..info_rgb.buffer_size()], &rgb[..]);

        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
