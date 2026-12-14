use crate::ime::{
    ImePrefs, PhysicalKeyboardLayout, SpaceWidthMode, VerticalImeArrowMode, WritingDirection,
};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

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

    pub fn from_degrees(deg: u16) -> Self {
        match deg {
            0 => Self::Portrait0,
            90 => Self::Landscape90,
            180 => Self::Portrait180,
            270 => Self::Landscape270,
            _ => Self::Landscape90,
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

    pub fn from_conf_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "gothic" => Self::Gothic,
            "kyokasho" => Self::Kyokasho,
            _ => Self::Mincho,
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
    pub fn load_file(path: &Path) -> Self {
        let mut cfg = Self::default();
        if let Ok(text) = fs::read_to_string(path) {
            cfg.apply_str(&text);
        }
        cfg
    }

    pub fn apply_str(&mut self, text: &str) {
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let k = k.trim();
            let v = v.trim();
            match k {
                "orientation" => {
                    if let Ok(deg) = v.parse::<u16>() {
                        self.orientation = ScreenOrientation::from_degrees(deg);
                    }
                }
                "direction" => self.direction = WritingDirection::from_conf_str(v),
                "font_family" => self.font_family = WriterFontFamily::from_conf_str(v),
                "font_size_px" => {
                    if let Ok(px) = v.parse::<u16>() {
                        self.font_size_px = clamp_font_size(px);
                    }
                }
                "font_weight" => {
                    if let Ok(w) = v.parse::<i8>() {
                        self.font_weight = clamp_font_weight(w);
                    }
                }
                "brightness" => {
                    if let Ok(b) = v.parse::<u8>() {
                        self.brightness = Some(b.min(100));
                    }
                }
                "warmth" => {
                    if let Ok(w) = v.parse::<u8>() {
                        self.warmth = Some(w.min(100));
                    }
                }
                "japanese_mode" => self.ime.japanese_mode = parse_bool(v, true),
                "keyboard_layout" => {
                    self.ime.keyboard_layout = PhysicalKeyboardLayout::from_conf_str(v)
                }
                "space_width_mode" => self.ime.space_width_mode = SpaceWidthMode::from_conf_str(v),
                "vertical_arrow_mode" => {
                    self.ime.vertical_arrow_mode = VerticalImeArrowMode::from_conf_str(v)
                }
                "draft_focus_mode" => self.draft_focus_mode = parse_bool(v, false),
                "last_draft_id" if !v.is_empty() => self.last_draft_id = Some(v.to_string()),
                "bt_last_mac" if !v.is_empty() => self.bt_last_mac = Some(v.to_string()),
                "bt_last_name" if !v.is_empty() => self.bt_last_name = Some(v.to_string()),
                "bt_auto_connect" => self.bt_auto_connect = parse_bool(v, true),
                _ => {}
            }
        }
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
        let mut tmp = path.as_os_str().to_os_string();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        let result = (|| -> io::Result<()> {
            let parent = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            fs::create_dir_all(parent)?;

            let mut file = File::create(&tmp)?;
            file.write_all(self.to_conf_string().as_bytes())?;
            file.sync_all()?;
            fs::rename(&tmp, path)?;
            sync_dir(parent)?;
            Ok(())
        })();

        if let Err(ref err) = result {
            eprintln!("[config] Failed to save {}: {}", path.display(), err);
            if let Err(cleanup_err) = fs::remove_file(&tmp) {
                if cleanup_err.kind() != io::ErrorKind::NotFound {
                    eprintln!(
                        "[config] Failed to remove temporary file {}: {}",
                        tmp.display(),
                        cleanup_err
                    );
                }
            }
        }
        result
    }
}

fn filter_conf_line_breaks(value: &str) -> String {
    value.replace('\r', "").replace('\n', "")
}

fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let directory = File::open(dir)?;
        match directory.sync_all() {
            Ok(()) => Ok(()),
            Err(error)
                if error.kind() == io::ErrorKind::InvalidInput
                    || error.kind() == io::ErrorKind::Unsupported =>
            {
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

fn parse_bool(s: &str, default: bool) -> bool {
    match s.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => true,
        "0" | "false" | "no" | "off" => false,
        _ => default,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_string_filters_line_breaks_from_string_values() {
        let mut config = AppConfig::default();
        config.last_draft_id = Some("draft\r\nbt_auto_connect=false".to_string());
        config.bt_last_mac = Some("AA:BB\ninjected=value".to_string());
        config.bt_last_name = Some("keyboard\r\norientation=0".to_string());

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
                japanese_mode: false,
                keyboard_layout: PhysicalKeyboardLayout::Jis,
                space_width_mode: SpaceWidthMode::MarkdownHalfWidth,
                vertical_arrow_mode: VerticalImeArrowMode::VisualDirection,
            },
            ..AppConfig::default()
        };

        let serialized = config.to_conf_string();
        assert!(serialized.contains("japanese_mode=false\n"));
        assert!(serialized.contains("keyboard_layout=jis\n"));
        assert!(serialized.contains("space_width_mode=half\n"));
        assert!(serialized.contains("vertical_arrow_mode=visual\n"));

        let mut parsed = AppConfig::default();
        parsed.apply_str(&serialized);
        assert_eq!(parsed.ime, config.ime);
    }
}
