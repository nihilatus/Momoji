use crate::ime::{
    ImePrefs, PhysicalKeyboardLayout, SpaceWidthMode, VerticalImeArrowMode, WritingDirection,
};
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenOrientation {
    Portrait0,
    Landscape90,
    Portrait180,
    Landscape270,
}

impl ScreenOrientation {
    pub const ALL: [Self; 4] = [
        Self::Portrait0,
        Self::Landscape90,
        Self::Portrait180,
        Self::Landscape270,
    ];

    pub fn degrees(self) -> u16 {
        match self {
            Self::Portrait0 => 0,
            Self::Landscape90 => 90,
            Self::Portrait180 => 180,
            Self::Landscape270 => 270,
        }
    }

    pub fn from_degrees(deg: u16) -> Option<Self> {
        match deg {
            0 => Some(Self::Portrait0),
            90 => Some(Self::Landscape90),
            180 => Some(Self::Portrait180),
            270 => Some(Self::Landscape270),
            _ => None,
        }
    }

    pub fn jp_label(self) -> &'static str {
        match self {
            Self::Portrait0 => "縦 0°",
            Self::Landscape90 => "横 90°",
            Self::Portrait180 => "縦 180°",
            Self::Landscape270 => "横 270°",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Portrait0 => Self::Landscape90,
            Self::Landscape90 => Self::Portrait180,
            Self::Portrait180 => Self::Landscape270,
            Self::Landscape270 => Self::Portrait0,
        }
    }

    pub fn is_landscape(self) -> bool {
        matches!(self, Self::Landscape90 | Self::Landscape270)
    }

    pub fn logical_size(self, native_w: usize, native_h: usize) -> (usize, usize) {
        if self.is_landscape() {
            (native_h, native_w)
        } else {
            (native_w, native_h)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WriterFontFamily {
    Mincho,
    Gothic,
    Kyokasho,
}

impl WriterFontFamily {
    pub const ALL: [Self; 3] = [Self::Mincho, Self::Gothic, Self::Kyokasho];

    pub fn jp_label(self) -> &'static str {
        match self {
            Self::Mincho => "明朝",
            Self::Gothic => "ゴシック",
            Self::Kyokasho => "教科書体",
        }
    }

    pub fn asset_file(self) -> &'static str {
        match self {
            Self::Mincho => "NotoSerifJP-VF.ttf",
            Self::Gothic => "NotoSansJP-VF.ttf",
            Self::Kyokasho => "KleeOne-Regular.ttf",
        }
    }

    pub fn is_variable_weight(self) -> bool {
        matches!(self, Self::Mincho | Self::Gothic)
    }

    pub fn as_conf_str(self) -> &'static str {
        match self {
            Self::Mincho => "mincho",
            Self::Gothic => "gothic",
            Self::Kyokasho => "kyokasho",
        }
    }

    pub fn from_conf_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "mincho" => Some(Self::Mincho),
            "gothic" => Some(Self::Gothic),
            "kyokasho" => Some(Self::Kyokasho),
            _ => None,
        }
    }
}

pub const FONT_SIZE_MIN_PX: u16 = 28;
pub const FONT_SIZE_MAX_PX: u16 = 72;
pub const FONT_SIZE_DEFAULT_PX: u16 = 44;
pub const FONT_SIZE_STEP_PX: u16 = 2;

pub const FONT_WEIGHT_MIN: i8 = -2;
pub const FONT_WEIGHT_MAX: i8 = 4;
pub const FONT_WEIGHT_DEFAULT: i8 = 0;

pub fn clamp_font_size(px: u16) -> u16 {
    px.clamp(FONT_SIZE_MIN_PX, FONT_SIZE_MAX_PX)
}

pub fn clamp_font_weight(level: i8) -> i8 {
    level.clamp(FONT_WEIGHT_MIN, FONT_WEIGHT_MAX)
}

pub fn font_weight_variable_axis(level: i8) -> f32 {
    match clamp_font_weight(level) {
        -2 => 280.0,
        -1 => 340.0,
        0 => 400.0,
        1 => 460.0,
        2 => 520.0,
        3 => 580.0,
        _ => 640.0,
    }
}

pub fn font_weight_jp_label(level: i8) -> String {
    let c = clamp_font_weight(level);
    let short = match c {
        -2 => "極細",
        -1 => "細め",
        0 => "標準",
        1 => "やや太",
        2 => "太め",
        3 => "くっきり",
        _ => "極濃",
    };
    if c > 0 {
        format!("{} (+{})", short, c)
    } else {
        format!("{} ({})", short, c)
    }
}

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
    pub last_draft_id: Option<String>,
    pub bt_last_mac: Option<String>,
    pub bt_last_name: Option<String>,
    pub bt_auto_connect: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            orientation: ScreenOrientation::Landscape90,
            direction: WritingDirection::VerticalRl,
            font_family: WriterFontFamily::Mincho,
            font_size_px: FONT_SIZE_DEFAULT_PX,
            font_weight: FONT_WEIGHT_DEFAULT,
            brightness: None,
            warmth: None,
            ime: ImePrefs::default(),
            draft_focus_mode: false,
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
                "japanese_mode" => match crate::sys_util::parse_bool_str(v) {
                    Some(value) => self.ime.japanese_mode = value,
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
        s.push_str(&format!("japanese_mode={}\n", self.ime.japanese_mode));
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
