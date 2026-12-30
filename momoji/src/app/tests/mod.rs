mod display;
mod editor_overlay;
mod furigana_edit;
mod input_menu;
mod lexicon;
mod lexicon_overlay;
mod outline_diff;
mod persistence;
mod recovery;
mod timers;
mod workspace;
mod zhuyin_overlay;

use super::*;
use crate::bluetooth::{BluetoothBackend, BtStatusSnapshot, ConnectOutcome};
use crate::ime::{
    EmptyKkcDictionary, JapaneseImeController, UserDictionaryStore, ViterbiKkcEngine,
};
use crate::input::KeyboardLifecycle;
use crate::render::SwashFontEngine;
use crate::ui::MenuTab;
use momoji_test_support::TestSandbox;
use std::fs;

struct TestBluetoothBackend;

impl BluetoothBackend for TestBluetoothBackend {
    fn refresh_status(&mut self) -> BtStatusSnapshot {
        BtStatusSnapshot::default()
    }

    fn set_powered(&mut self, _: bool) -> Result<(), crate::kernel::BtErrorKind> {
        Ok(())
    }

    fn set_scanning(&mut self, _: bool) -> Result<(), crate::kernel::BtErrorKind> {
        Ok(())
    }

    fn connect_device(&mut self, mac: &str) -> Result<ConnectOutcome, crate::kernel::BtErrorKind> {
        Ok(ConnectOutcome {
            mac: mac.to_string(),
            name: None,
            paired: false,
        })
    }

    fn disconnect_device(&mut self, _: &str) -> Result<(), crate::kernel::BtErrorKind> {
        Ok(())
    }
}

pub(super) fn test_app(tag: &str) -> (WriterApp, TestSandbox) {
    test_app_with_config(tag, AppConfig::default())
}

pub(super) fn test_app_with_config(tag: &str, config: AppConfig) -> (WriterApp, TestSandbox) {
    test_app_with_native(tag, config, 600, 800)
}

pub(super) fn test_app_with_native(
    tag: &str,
    config: AppConfig,
    native_w: usize,
    native_h: usize,
) -> (WriterApp, TestSandbox) {
    let sandbox = TestSandbox::new(&format!("app_{tag}"));
    let root = sandbox.root();
    let user_store = UserDictionaryStore::open(&root.join("dict"));
    let lexicon = std::sync::Arc::new(crate::lexicon::CompositeLexicon::static_only());
    let ime = build_ime_controller_with_lexicon(
        Box::new(EmptyKkcDictionary),
        user_store,
        std::sync::Arc::clone(&lexicon),
    );
    let app = WriterApp::new(WriterAppDeps {
        config,
        config_path: root.join("momoji.conf"),
        ime: Box::new(ime),
        lexicon,
        drafts: DraftRepository::open(root.join("drafts")),
        fonts: SwashFontEngine::empty(),
        bt: BluetoothService::spawn(
            Box::new(TestBluetoothBackend),
            std::sync::Arc::new(crate::kernel::NoopHidProbe),
        ),
        device_state: DeviceState {
            brightness: 0,
            warmth: 0,
            battery_pct: 100,
            has_brightness: false,
            has_warmth: false,
            is_charging: true,
        },
        native_w,
        native_h,
    });
    (app, sandbox)
}

pub(super) fn stop_test_app(mut app: WriterApp, sandbox: TestSandbox) {
    app.bt.shutdown(Duration::from_secs(2));
    drop(app);
    drop(sandbox);
}

pub(super) fn ctrl_stroke(key: crate::kernel::KeyCode) -> crate::kernel::HardwareKeyStroke {
    crate::kernel::HardwareKeyStroke::with_mods(key, false, true, false)
}

pub(super) fn open_dual_dirty_app(tag: &str) -> (WriterApp, TestSandbox, String, String) {
    let (mut app, root) = test_app(tag);
    let primary_id = app.current_draft_id().to_string();
    app.drafts.save_draft("other.txt", "other-base").unwrap();
    assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
    assert!(app.set_pane_document(PaneId::Secondary, "other.txt", false));
    // Edit both documents (primary first, then secondary, then back).
    app.doc_buffer_mut().insert("P");
    app.mark_doc_dirty();
    assert_eq!(
        app.switch_active_pane(PaneId::Secondary),
        RefreshMode::QualityGc16
    );
    app.doc_buffer_mut().insert("S");
    app.mark_doc_dirty();
    assert_eq!(
        app.switch_active_pane(PaneId::Primary),
        RefreshMode::QualityGc16
    );
    (app, root, primary_id, "other.txt".to_string())
}

pub(super) fn ctrl_g() -> crate::kernel::HardwareKeyStroke {
    ctrl_stroke(crate::kernel::KeyCode::G)
}

pub(super) fn alt_stroke(key: crate::kernel::KeyCode) -> crate::kernel::HardwareKeyStroke {
    crate::kernel::HardwareKeyStroke::with_mods(key, false, false, true)
}

pub(super) fn logical_to_native_tap(
    orientation: crate::kernel::ScreenOrientation,
    native_w: usize,
    native_h: usize,
    lx: f32,
    ly: f32,
) -> (u16, u16) {
    use crate::kernel::ScreenOrientation;
    let lx = lx.round() as usize;
    let ly = ly.round() as usize;
    let (nx, ny) = match orientation {
        ScreenOrientation::Portrait0 => (lx, ly),
        ScreenOrientation::Landscape90 => (native_w.saturating_sub(1).saturating_sub(ly), lx),
        ScreenOrientation::Portrait180 => (
            native_w.saturating_sub(1).saturating_sub(lx),
            native_h.saturating_sub(1).saturating_sub(ly),
        ),
        ScreenOrientation::Landscape270 => (ly, native_h.saturating_sub(1).saturating_sub(lx)),
    };
    (nx as u16, ny as u16)
}

#[test]
fn overlay_menu_state_default_matches_app_config_default_by_field() {
    // `ui` cannot depend on `config`, so this cross-layer SSOT guard lives in
    // `app` where both `AppConfig` and `OverlayMenuState` are visible.
    let config = AppConfig::default();
    let state = crate::ui::OverlayMenuState::default();
    assert_eq!(state.direction, config.direction);
    assert_eq!(state.orientation, config.orientation);
    assert_eq!(state.font_family, config.font_family);
    assert_eq!(state.font_size_px, config.font_size_px);
    assert_eq!(state.font_weight, config.font_weight);
    assert_eq!(state.ime, config.ime);
    assert_eq!(state.draft_focus_mode, config.draft_focus_mode);
    assert_eq!(state.auto_ruby_mode, config.auto_ruby_mode);
}
