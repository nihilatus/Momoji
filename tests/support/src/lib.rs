use std::fs;
use std::path::{Component, Path, PathBuf};

/// Fields shared by the hand-built `PairingPrompt` values in Momoji tests.
///
/// The prompt kind, id, and confirmation state deliberately stay in each test:
/// several tests reuse the same device/code fields for different prompt kinds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingPromptFixture {
    pub device_mac: String,
    pub device_name: String,
    pub code: Option<String>,
    pub entered: Option<u16>,
    pub summary: String,
}

/// Returns a path below `tests/fixtures`, independent of the process cwd.
///
/// Only normal relative path components are accepted so replay/fixture names
/// cannot escape the fixture root.
pub fn fixture_path(relative_path: &str) -> PathBuf {
    let relative = Path::new(relative_path);
    assert!(
        !relative.as_os_str().is_empty()
            && relative
                .components()
                .all(|component| matches!(component, Component::Normal(_))),
        "fixture path must contain only normal relative components: {relative_path:?}"
    );
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fixtures")
        .join(relative)
}

/// Reads a fixture without changing its bytes.
pub fn fixture_bytes(relative_path: &str) -> Vec<u8> {
    let path = fixture_path(relative_path);
    fs::read(&path).unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()))
}

/// Reads a UTF-8 fixture without trimming or normalizing line endings.
pub fn fixture_text(relative_path: &str) -> String {
    let path = fixture_path(relative_path);
    String::from_utf8(fixture_bytes(relative_path))
        .unwrap_or_else(|error| panic!("fixture {} is not UTF-8: {error}", path.display()))
}

/// Loads one named entry from `bluetooth/pairing/prompts.tsv`.
///
/// Blank `code` and `entered` columns map to `None`; a blank `summary` remains
/// an empty string, matching the original test struct literals.
pub fn pairing_prompt(case: &str) -> PairingPromptFixture {
    const HEADER: &str = "case\tdevice_mac\tdevice_name\tcode\tentered\tsummary";
    let input = fixture_text("bluetooth/pairing/prompts.tsv");
    let mut lines = input.lines();
    assert_eq!(lines.next(), Some(HEADER), "unexpected pairing TSV header");

    let mut matched = None;
    for (index, line) in lines.enumerate() {
        if line.is_empty() {
            continue;
        }
        let fields: Vec<_> = line.split('\t').collect();
        assert_eq!(
            fields.len(),
            6,
            "pairing TSV row {} must have 6 columns",
            index + 2
        );
        if fields[0] != case {
            continue;
        }
        assert!(matched.is_none(), "duplicate pairing fixture case {case:?}");
        matched = Some(PairingPromptFixture {
            device_mac: fields[1].to_string(),
            device_name: fields[2].to_string(),
            code: (!fields[3].is_empty()).then(|| fields[3].to_string()),
            entered: if fields[4].is_empty() {
                None
            } else {
                Some(fields[4].parse::<u16>().unwrap_or_else(|error| {
                    panic!("invalid entered value in pairing case {case:?}: {error}")
                }))
            },
            summary: fields[5].to_string(),
        });
    }
    matched.unwrap_or_else(|| panic!("unknown pairing fixture case {case:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_text_and_bytes_preserve_payload_exactly() {
        let relative = "bluetooth/managed_objects/writerdeck_connected__empty_alias_uuid.dbus.txt";
        let text = fixture_text(relative);
        assert!(text.starts_with('\n'));
        assert!(text.ends_with('\n'));
        assert!(!text.contains('\r'));
        assert_eq!(text.as_bytes(), fixture_bytes(relative));
    }

    #[test]
    fn fixture_paths_reject_absolute_and_parent_components() {
        for invalid in ["../outside", "nested/../outside", "/absolute", "."] {
            let result = std::panic::catch_unwind(|| fixture_path(invalid));
            assert!(result.is_err(), "path should be rejected: {invalid:?}");
        }
    }

    #[test]
    fn pairing_prompt_preserves_optional_and_japanese_fields() {
        let prompt = pairing_prompt("hhkb_enter_839201");
        assert_eq!(prompt.device_mac, "E4:17:D8:EC:04:1E");
        assert_eq!(prompt.device_name, "HHKB-Hybrid_1");
        assert_eq!(prompt.code.as_deref(), Some("839201"));
        assert_eq!(prompt.entered, None);
        assert_eq!(prompt.summary, "キーボードで 839201 を入力して Enter");

        let confirm = pairing_prompt("writerdeck_confirm_042815");
        assert_eq!(confirm.code.as_deref(), Some("042815"));
        assert_eq!(confirm.summary, "");
    }
}
