//! - **Layer**: Layer 3（設定模型與解析引擎）
//! - **唯一職責**: 手寫解析與寫出 `momoji.conf`（runtime 診斷容錯／測試與模擬器 strict），擁有 `kernel::ImePrefs` 執行期值。
//! - **禁止事項**: 禁止直接套用前光硬體、禁止實作 IME 行為、禁止可變全域狀態、禁止與其他 Layer 3 模組互訪。
//! - **擴充接縫**: 新增偏好欄位加入 `AppConfig`（或 `kernel::ImePrefs`）後，於 `app/` 統一經 `WriterApp::update_config` 修改。

use crate::kernel::{
    clamp_font_size, clamp_font_weight, ImePrefs, PhysicalKeyboardLayout, ScreenOrientation,
    SpaceWidthMode, VerticalImeArrowMode, WriterFontFamily, WritingDirection,
    AUTO_RUBY_MODE_DEFAULT, DRAFT_FOCUS_MODE_DEFAULT, FONT_FAMILY_DEFAULT, FONT_SIZE_DEFAULT_PX,
    FONT_WEIGHT_DEFAULT, SCREEN_ORIENTATION_DEFAULT, WRITING_DIRECTION_DEFAULT,
};
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigIssue {
    pub line: usize,
    pub message: String,
}

impl ConfigIssue {
    fn new(line: usize, message: String) -> Self {
        Self { line, message }
    }
}

impl fmt::Display for ConfigIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppConfig {
    pub orientation: ScreenOrientation,
    pub direction: WritingDirection,
    pub font_family: WriterFontFamily,
    pub font_size_px: u16,
    pub font_weight: i8,
    pub brightness: Option<u8>,
    pub warmth: Option<u8>,
    pub ime: ImePrefs,
    pub draft_focus_mode: bool,
    pub auto_ruby_mode: bool,
    pub last_draft_id: Option<String>,
    pub bt_last_mac: Option<String>,
    pub bt_last_name: Option<String>,
    pub bt_auto_connect: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            orientation: SCREEN_ORIENTATION_DEFAULT,
            direction: WRITING_DIRECTION_DEFAULT,
            font_family: FONT_FAMILY_DEFAULT,
            font_size_px: FONT_SIZE_DEFAULT_PX,
            font_weight: FONT_WEIGHT_DEFAULT,
            brightness: None,
            warmth: None,
            ime: ImePrefs::default(),
            draft_focus_mode: DRAFT_FOCUS_MODE_DEFAULT,
            auto_ruby_mode: AUTO_RUBY_MODE_DEFAULT,
            last_draft_id: None,
            bt_last_mac: None,
            bt_last_name: None,
            bt_auto_connect: true,
        }
    }
}

impl AppConfig {
    fn read_file(path: &Path) -> io::Result<(Self, Vec<ConfigIssue>)> {
        match fs::read_to_string(path) {
            Ok(text) => {
                let mut config = Self::default();
                let issues = config.apply_str(&text);
                Ok((config, issues))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Ok((Self::default(), Vec::new()))
            }
            Err(error) => Err(error),
        }
    }

    /// Loads with safe fallbacks for normal runtime use, making every fallback
    /// visible instead of conflating a missing file with an I/O failure.
    pub fn load_file(path: &Path) -> Self {
        match Self::read_file(path) {
            Ok((config, issues)) => {
                for issue in issues {
                    eprintln!("[config] {}: {}", path.display(), issue);
                }
                config
            }
            Err(error) => {
                eprintln!(
                    "[config] Could not read {}: {}; using default settings",
                    path.display(),
                    error
                );
                Self::default()
            }
        }
    }

    /// Loads configuration for tests and simulator fixtures. A missing file is
    /// still a default config, but malformed content or another I/O error fails.
    pub fn load_file_strict(path: &Path) -> io::Result<Self> {
        let (config, issues) = Self::read_file(path)?;
        if issues.is_empty() {
            return Ok(config);
        }
        let details = issues
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ");
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid configuration {}: {details}", path.display()),
        ))
    }

    #[must_use]
    pub fn apply_str(&mut self, text: &str) -> Vec<ConfigIssue> {
        const BOOL_EXPECTED: &str = "1/0, true/false, yes/no, or on/off";

        fn invalid(line: usize, key: &str, value: &str, expected: &str) -> ConfigIssue {
            ConfigIssue::new(
                line,
                format!("invalid {key}={value:?}; expected {expected}; keeping the previous value"),
            )
        }

        fn clamped(line: usize, key: &str, value: &str, actual: impl fmt::Display) -> ConfigIssue {
            ConfigIssue::new(
                line,
                format!("{key}={value:?} is out of range; clamped to {actual}"),
            )
        }

        let mut issues = Vec::new();
        for (line_index, raw) in text.lines().enumerate() {
            let line_no = line_index + 1;
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                issues.push(ConfigIssue::new(
                    line_no,
                    format!("expected key=value, got {line:?}"),
                ));
                continue;
            };
            let k = k.trim();
            let v = v.trim();
            if k.is_empty() {
                issues.push(ConfigIssue::new(
                    line_no,
                    "empty key; ignoring this entry".to_string(),
                ));
                continue;
            }
            match k {
                "orientation" => {
                    match v
                        .parse::<u16>()
                        .ok()
                        .and_then(ScreenOrientation::from_degrees)
                    {
                        Some(orientation) => self.orientation = orientation,
                        None => issues.push(invalid(line_no, k, v, "0, 90, 180, or 270")),
                    }
                }
                "direction" => match WritingDirection::from_conf_str(v) {
                    Some(direction) => self.direction = direction,
                    None => issues.push(invalid(line_no, k, v, "vertical or horizontal")),
                },
                "font_family" => match WriterFontFamily::from_conf_str(v) {
                    Some(family) => self.font_family = family,
                    None => issues.push(invalid(line_no, k, v, "mincho, gothic, or kyokasho")),
                },
                "font_size_px" => match v.parse::<u16>() {
                    Ok(px) => {
                        let actual = clamp_font_size(px);
                        self.font_size_px = actual;
                        if actual != px {
                            issues.push(clamped(line_no, k, v, actual));
                        }
                    }
                    Err(_) => issues.push(invalid(line_no, k, v, "an integer from 28 to 72")),
                },
                "font_weight" => match v.parse::<i8>() {
                    Ok(weight) => {
                        let actual = clamp_font_weight(weight);
                        self.font_weight = actual;
                        if actual != weight {
                            issues.push(clamped(line_no, k, v, actual));
                        }
                    }
                    Err(_) => issues.push(invalid(line_no, k, v, "an integer from -2 to 4")),
                },
                "brightness" => match v.parse::<u8>() {
                    Ok(value) => {
                        let actual = value.min(100);
                        self.brightness = Some(actual);
                        if actual != value {
                            issues.push(clamped(line_no, k, v, actual));
                        }
                    }
                    Err(_) => issues.push(invalid(line_no, k, v, "an integer from 0 to 100")),
                },
                "warmth" => match v.parse::<u8>() {
                    Ok(value) => {
                        let actual = value.min(100);
                        self.warmth = Some(actual);
                        if actual != value {
                            issues.push(clamped(line_no, k, v, actual));
                        }
                    }
                    Err(_) => issues.push(invalid(line_no, k, v, "an integer from 0 to 100")),
                },
                "japanese_mode" | "native_mode" => match crate::sys_util::parse_bool_str(v) {
                    Some(value) => self.ime.native_mode = value,
                    None => issues.push(invalid(line_no, k, v, BOOL_EXPECTED)),
                },
                "keyboard_layout" => match PhysicalKeyboardLayout::from_conf_str(v) {
                    Some(layout) => self.ime.keyboard_layout = layout,
                    None => issues.push(invalid(line_no, k, v, "us or jis")),
                },
                "space_width_mode" => match SpaceWidthMode::from_conf_str(v) {
                    Some(mode) => self.ime.space_width_mode = mode,
                    None => issues.push(invalid(line_no, k, v, "full or half")),
                },
                "vertical_arrow_mode" => match VerticalImeArrowMode::from_conf_str(v) {
                    Some(mode) => self.ime.vertical_arrow_mode = mode,
                    None => issues.push(invalid(line_no, k, v, "standard or visual")),
                },
                "draft_focus_mode" => match crate::sys_util::parse_bool_str(v) {
                    Some(value) => self.draft_focus_mode = value,
                    None => issues.push(invalid(line_no, k, v, BOOL_EXPECTED)),
                },
                "auto_ruby_mode" => match crate::sys_util::parse_bool_str(v) {
                    Some(value) => self.auto_ruby_mode = value,
                    None => issues.push(invalid(line_no, k, v, BOOL_EXPECTED)),
                },
                "last_draft_id" if !v.is_empty() => self.last_draft_id = Some(v.to_string()),
                "bt_last_mac" if !v.is_empty() => self.bt_last_mac = Some(v.to_string()),
                "bt_last_name" if !v.is_empty() => self.bt_last_name = Some(v.to_string()),
                "last_draft_id" | "bt_last_mac" | "bt_last_name" => {
                    issues.push(invalid(line_no, k, v, "a non-empty string"));
                }
                "bt_auto_connect" => match crate::sys_util::parse_bool_str(v) {
                    Some(value) => self.bt_auto_connect = value,
                    None => issues.push(invalid(line_no, k, v, BOOL_EXPECTED)),
                },
                _ => issues.push(ConfigIssue::new(
                    line_no,
                    format!("unknown key {k:?}; ignoring this entry"),
                )),
            }
        }
        issues
    }

    pub fn to_conf_string(&self) -> String {
        let mut s = String::new();
        s.push_str(&format!("orientation={}\n", self.orientation.degrees()));
        s.push_str(&format!("direction={}\n", self.direction.as_conf_str()));
        s.push_str(&format!("font_family={}\n", self.font_family.as_conf_str()));
        s.push_str(&format!(
            "font_size_px={}\n",
            clamp_font_size(self.font_size_px)
        ));
        s.push_str(&format!(
            "font_weight={}\n",
            clamp_font_weight(self.font_weight)
        ));
        if let Some(b) = self.brightness {
            s.push_str(&format!("brightness={}\n", b.min(100)));
        }
        if let Some(w) = self.warmth {
            s.push_str(&format!("warmth={}\n", w.min(100)));
        }
        s.push_str(&format!("japanese_mode={}\n", self.ime.native_mode));
        s.push_str(&format!(
            "keyboard_layout={}\n",
            self.ime.keyboard_layout.as_conf_str()
        ));
        s.push_str(&format!(
            "space_width_mode={}\n",
            self.ime.space_width_mode.as_conf_str()
        ));
        s.push_str(&format!(
            "vertical_arrow_mode={}\n",
            self.ime.vertical_arrow_mode.as_conf_str()
        ));
        s.push_str(&format!("draft_focus_mode={}\n", self.draft_focus_mode));
        s.push_str(&format!("auto_ruby_mode={}\n", self.auto_ruby_mode));
        if let Some(ref id) = self.last_draft_id {
            s.push_str(&format!("last_draft_id={}\n", filter_conf_line_breaks(id)));
        }
        if let Some(ref mac) = self.bt_last_mac {
            s.push_str(&format!("bt_last_mac={}\n", filter_conf_line_breaks(mac)));
        }
        if let Some(ref name) = self.bt_last_name {
            s.push_str(&format!("bt_last_name={}\n", filter_conf_line_breaks(name)));
        }
        s.push_str(&format!("bt_auto_connect={}\n", self.bt_auto_connect));
        s
    }

    pub fn save_file(&self, path: &Path) -> std::io::Result<()> {
        let result = crate::sys_util::write_atomic_bytes(path, self.to_conf_string().as_bytes());
        if let Err(ref err) = result {
            eprintln!("[config] Failed to save {}: {}", path.display(), err);
        }
        result
    }
}

fn filter_conf_line_breaks(value: &str) -> String {
    value.replace(['\r', '\n'], "")
}

#[cfg(test)]
mod tests;
