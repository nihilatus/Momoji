use super::*;
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

struct TempPath {
    path: PathBuf,
    is_dir: bool,
}

impl TempPath {
    fn unique(tag: &str, is_dir: bool) -> Self {
        let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "momoji-bt-config-{}-{}-{}",
            std::process::id(),
            id,
            tag
        ));
        Self { path, is_dir }
    }

    fn write_file(tag: &str, contents: &[u8]) -> Self {
        let temp = Self::unique(tag, false);
        fs::write(&temp.path, contents).expect("write temp bt_config test file");
        temp
    }

    fn create_dir(tag: &str) -> Self {
        let temp = Self::unique(tag, true);
        fs::create_dir(&temp.path).expect("create temp bt_config test dir");
        temp
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        if self.is_dir {
            let _ = fs::remove_dir_all(&self.path);
        } else {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[test]
fn parses_realistic_kobo_bt_config_and_ignores_adapter_and_secret_keys() {
    let sample = "\
[Info]
FileSource = Empty
TimeCreated = 2026-12-11 11:14:18

[Adapter]
Address = 00:11:22:33:44:55
LE_LOCAL_KEY_IRK = SYNTHETIC_TEST_KEY
Name = Local Kobo Adapter
LE_LOCAL_KEY_ER = SYNTHETIC_TEST_KEY

[d1:23:45:67:89:72]
Timestamp = 1797773936
DevClass = 9536
Name = MOBO K2TF83J
LinkKeyType = 4
LinkKey = SYNTHETIC_LINK_KEY
HidDescriptor = 05010906
";
    let names = parse_bt_config_names(sample.as_bytes());
    assert_eq!(names.len(), 1);
    assert_eq!(
        names.get("D1:23:45:67:89:72").map(String::as_str),
        Some("MOBO K2TF83J")
    );
}

#[test]
fn supports_case_insensitive_macs_utf8_equals_bom_crlf_and_comments() {
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(
        "# leading comment\r\n\
         ; semicolon comment\r\n\
         [aa:Bb:cc:Dd:ee:01]\r\n\
         Name = 日本語 Key=Board \r\n\
         [AA:BB:CC:DD:EE:02]\r\n\
         Name = First Name\r\n\
         Name = Updated Name\r\n"
            .as_bytes(),
    );
    let names = parse_bt_config_names(&bytes);
    assert_eq!(names.len(), 2);
    assert_eq!(
        names.get("AA:BB:CC:DD:EE:01").map(String::as_str),
        Some("日本語 Key=Board")
    );
    assert_eq!(
        names.get("AA:BB:CC:DD:EE:02").map(String::as_str),
        Some("Updated Name")
    );
}

#[test]
fn malformed_and_non_mac_sections_reset_active_section_without_bleeding() {
    let sample = "\
[11:22:33:44:55:66]
Name = Valid Before
[Adapter]
Name = Should Not Bleed Adapter
[11:22:33:44:55:67]
Name = Second Valid
[Info]
Name = Should Not Bleed Info
[not-a-mac]
Name = Should Not Bleed Invalid
[11-22-33-44-55-68]
Name = Should Not Bleed Dash Mac
[11:22:33:44:55:69
Name = Should Not Bleed Unclosed
[11:22:33:44:55:6a]
NoEqualsLine
Name = Third Valid
";
    let names = parse_bt_config_names(sample.as_bytes());
    assert_eq!(names.len(), 3);
    assert_eq!(
        names.get("11:22:33:44:55:66").map(String::as_str),
        Some("Valid Before")
    );
    assert_eq!(
        names.get("11:22:33:44:55:67").map(String::as_str),
        Some("Second Valid")
    );
    assert_eq!(
        names.get("11:22:33:44:55:6A").map(String::as_str),
        Some("Third Valid")
    );
}

#[test]
fn invalid_utf8_lines_and_headers_do_not_break_other_sections() {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"[11:22:33:44:55:01]\n");
    bytes.extend_from_slice(b"Junk = \xff\xfe\n");
    bytes.extend_from_slice(b"Name = First KB\n");
    bytes.extend_from_slice(b"[bad\xffheader]\n");
    bytes.extend_from_slice(b"Name = Must Be Ignored\n");
    bytes.extend_from_slice(b"[11:22:33:44:55:02]\n");
    bytes.extend_from_slice(b"Name = \xffbad\n");
    bytes.extend_from_slice(b"[11:22:33:44:55:03]\n");
    bytes.extend_from_slice(b"Name = Last KB\n");

    let names = parse_bt_config_names(&bytes);
    assert_eq!(names.len(), 2);
    assert_eq!(
        names.get("11:22:33:44:55:01").map(String::as_str),
        Some("First KB")
    );
    assert_eq!(
        names.get("11:22:33:44:55:03").map(String::as_str),
        Some("Last KB")
    );
}

#[test]
fn rejects_empty_control_char_and_mac_like_names() {
    let sample = "\
[d1:23:45:67:89:01]
Name =
[d1:23:45:67:89:02]
Name = Foo\x00Bar
[d1:23:45:67:89:03]
Name = Foo\x1bBar
[d1:23:45:67:89:04]
Name = d1:23:45:67:89:04
[d1:23:45:67:89:05]
Name = D1-23-45-67-89-05
[d1:23:45:67:89:06]
Name = Real Keyboard
";
    let names = parse_bt_config_names(sample.as_bytes());
    assert_eq!(names.len(), 1);
    assert_eq!(
        names.get("D1:23:45:67:89:06").map(String::as_str),
        Some("Real Keyboard")
    );
}

#[test]
fn load_bt_config_names_handles_missing_dir_valid_and_oversize_files() {
    let missing = TempPath::unique("missing", false);
    assert!(load_bt_config_names(missing.path()).is_empty());

    let dir = TempPath::create_dir("dir");
    assert!(load_bt_config_names(dir.path()).is_empty());

    let valid = TempPath::write_file(
        "valid",
        b"[d1:23:45:67:89:72]\nName = MOBO K2TF83J\nLinkKey = SYNTHETIC_LINK_KEY\n",
    );
    let loaded = load_bt_config_names(valid.path());
    assert_eq!(
        loaded.get("D1:23:45:67:89:72").map(String::as_str),
        Some("MOBO K2TF83J")
    );

    let mut oversized = b"[d1:23:45:67:89:72]\nName = MOBO K2TF83J\n".to_vec();
    oversized.resize(MAX_BT_CONFIG_BYTES + 1, b' ');
    let too_big = TempPath::write_file("oversized", &oversized);
    assert!(load_bt_config_names(too_big.path()).is_empty());
}
