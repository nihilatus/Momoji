use super::*;
use crate::kernel::FONT_SIZE_MAX_PX;

#[test]
fn config_string_filters_line_breaks_from_string_values() {
    let config = AppConfig {
        last_draft_id: Some("draft\r\nbt_auto_connect=false".to_string()),
        bt_last_mac: Some("AA:BB\ninjected=value".to_string()),
        bt_last_name: Some("keyboard\r\norientation=0".to_string()),
        ..Default::default()
    };

    let serialized = config.to_conf_string();

    assert!(serialized.contains("last_draft_id=draftbt_auto_connect=false\n"));
    assert!(serialized.contains("bt_last_mac=AA:BBinjected=value\n"));
    assert!(serialized.contains("bt_last_name=keyboardorientation=0\n"));
    assert!(!serialized.contains("\r"));
}

#[test]
fn ime_prefs_conf_round_trip_preserves_legacy_keys() {
    let config = AppConfig {
        ime: ImePrefs {
            native_mode: false,
            keyboard_layout: PhysicalKeyboardLayout::Jis,
            space_width_mode: SpaceWidthMode::MarkdownHalfWidth,
            vertical_arrow_mode: VerticalImeArrowMode::VisualDirection,
        },
        ..AppConfig::default()
    };

    let serialized = config.to_conf_string();
    assert!(serialized.contains("japanese_mode=false\n"));
    assert!(!serialized.contains("native_mode="));
    assert!(serialized.contains("keyboard_layout=jis\n"));
    assert!(serialized.contains("space_width_mode=half\n"));
    assert!(serialized.contains("vertical_arrow_mode=visual\n"));

    let mut parsed = AppConfig::default();
    let issues = parsed.apply_str(&serialized);
    assert!(issues.is_empty(), "{issues:?}");
    assert_eq!(parsed.ime, config.ime);
}

#[test]
fn native_mode_and_japanese_mode_both_parse_while_save_writes_japanese_mode() {
    let sandbox = momoji_test_support::TestSandbox::new("config_dual_mode_key");

    let legacy_path = sandbox.path("legacy.conf");
    sandbox.write_text("legacy.conf", "japanese_mode=false\n");
    assert!(!AppConfig::load_file(&legacy_path).ime.native_mode);
    assert!(
        !AppConfig::load_file_strict(&legacy_path)
            .unwrap()
            .ime
            .native_mode
    );

    let neutral_path = sandbox.path("neutral.conf");
    sandbox.write_text("neutral.conf", "native_mode=false\n");
    let loaded = AppConfig::load_file(&neutral_path);
    assert!(!loaded.ime.native_mode);
    assert!(
        !AppConfig::load_file_strict(&neutral_path)
            .unwrap()
            .ime
            .native_mode
    );

    let saved_path = sandbox.path("saved.conf");
    loaded.save_file(&saved_path).unwrap();
    let saved_text = fs::read_to_string(&saved_path).unwrap();
    assert!(saved_text.contains("japanese_mode=false\n"));
    assert!(!saved_text.contains("native_mode="));

    let mut cfg = AppConfig::default();
    let issues = cfg.apply_str("native_mode=maybe\n");
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert!(issues[0].message.contains("native_mode"), "{issues:?}");
    assert!(cfg.ime.native_mode);
}

#[test]
fn malformed_values_produce_line_diagnostics_and_preserve_valid_values() {
    let mut config = AppConfig {
        orientation: ScreenOrientation::Portrait180,
        font_family: WriterFontFamily::Gothic,
        ..AppConfig::default()
    };
    let original = config.clone();
    let issues = config.apply_str(
            "orientation=45\nfont_family=unknown\njapanese_mode=maybe\nbroken line\nmystery=1\nfont_size_px=100\n",
        );

    assert_eq!(issues.len(), 6, "{issues:?}");
    assert_eq!(
        issues.iter().map(|issue| issue.line).collect::<Vec<_>>(),
        vec![1, 2, 3, 4, 5, 6]
    );
    assert!(issues[0].message.contains("orientation"), "{issues:?}");
    assert!(issues[0].message.contains("45"), "{issues:?}");
    assert!(issues[0].message.contains("previous value"), "{issues:?}");
    assert!(issues[3].message.contains("key=value"), "{issues:?}");
    assert!(issues[4].message.contains("unknown key"), "{issues:?}");
    assert!(issues[5].message.contains("clamped to 72"), "{issues:?}");

    assert_eq!(config.orientation, original.orientation);
    assert_eq!(config.font_family, original.font_family);
    assert_eq!(config.ime.native_mode, original.ime.native_mode);
    assert_eq!(config.font_size_px, FONT_SIZE_MAX_PX);
}

#[test]
fn strict_loader_distinguishes_missing_files_from_invalid_content() {
    let sandbox = momoji_test_support::TestSandbox::new("config_strict");
    let path = sandbox.path("momoji.conf");
    assert_eq!(
        AppConfig::load_file_strict(&path).expect("missing config uses defaults"),
        AppConfig::default()
    );

    sandbox.write_text(
        "momoji.conf",
        "orientation=0\norientation=45\nunknown=true\n",
    );
    let error = AppConfig::load_file_strict(&path)
        .expect_err("malformed simulator config must fail closed");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    let message = error.to_string();
    assert!(
        message.contains(path.to_string_lossy().as_ref()),
        "{message}"
    );
    assert!(message.contains("line 2"), "{message}");
    assert!(message.contains("line 3"), "{message}");

    let lenient = AppConfig::load_file(&path);
    assert_eq!(lenient.orientation, ScreenOrientation::Portrait0);
    assert_eq!(lenient.font_family, WriterFontFamily::Mincho);
}

#[test]
fn save_file_and_load_file_round_trip_leaves_no_tmp() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "momoji_config_test_{}_{}",
        std::process::id(),
        nanos
    ));
    let path = root.join("nested/momoji.conf");
    let tmp = crate::sys_util::append_path_suffix(&path, ".tmp");

    let config = AppConfig {
        orientation: ScreenOrientation::Portrait180,
        font_size_px: 34,
        draft_focus_mode: true,
        auto_ruby_mode: true,
        bt_auto_connect: false,
        last_draft_id: Some("chapter1.txt".to_string()),
        ..AppConfig::default()
    };

    config.save_file(&path).unwrap();
    assert!(path.is_file());
    assert!(!tmp.exists());

    let loaded = AppConfig::load_file(&path);
    assert_eq!(loaded.to_conf_string(), config.to_conf_string());
    assert!(loaded.auto_ruby_mode);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn auto_ruby_mode_defaults_false_and_diagnoses_invalid_value() {
    let mut config = AppConfig::default();
    assert!(!config.auto_ruby_mode);
    assert!(config.to_conf_string().contains("auto_ruby_mode=false\n"));

    let issues = config.apply_str("auto_ruby_mode=maybe\n");
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0].line, 1);
    assert!(issues[0].message.contains("auto_ruby_mode"), "{issues:?}");
    assert!(!config.auto_ruby_mode);

    let issues = config.apply_str("auto_ruby_mode=true\n");
    assert!(issues.is_empty(), "{issues:?}");
    assert!(config.auto_ruby_mode);
}
