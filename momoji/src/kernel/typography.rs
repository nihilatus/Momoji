#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WritingDirection {
    Horizontal,
    VerticalRl,
}

pub const WRITING_DIRECTION_DEFAULT: WritingDirection = WritingDirection::VerticalRl;

impl WritingDirection {
    pub fn jp_short(self) -> &'static str {
        match self {
            Self::Horizontal => "横",
            Self::VerticalRl => "縦",
        }
    }

    pub fn as_conf_str(self) -> &'static str {
        match self {
            Self::Horizontal => "horizontal",
            Self::VerticalRl => "vertical",
        }
    }

    pub fn from_conf_str(s: &str) -> Option<Self> {
        if s.trim().eq_ignore_ascii_case("horizontal") {
            Some(Self::Horizontal)
        } else if s.trim().eq_ignore_ascii_case("vertical") {
            Some(Self::VerticalRl)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WriterFontFamily {
    Mincho,
    Gothic,
    Kyokasho,
}

pub const FONT_FAMILY_DEFAULT: WriterFontFamily = WriterFontFamily::Mincho;

impl WriterFontFamily {
    pub const ALL: [Self; 3] = [Self::Mincho, Self::Gothic, Self::Kyokasho];

    pub fn jp_label(self) -> &'static str {
        match self {
            Self::Mincho => "明朝",
            Self::Gothic => "ゴシック",
            Self::Kyokasho => "教科書体",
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

pub const DRAFT_FOCUS_MODE_DEFAULT: bool = false;
pub const AUTO_RUBY_MODE_DEFAULT: bool = false;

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

/// Glyph measuring needed by horizontal layout, decoupled from concrete font
/// engines. Defined in `kernel` so `SwashFontEngine` implements it directly
/// without any `writer -> render` or `render -> writer` dependency (closures
/// are also supported via the blanket impl below for tests).
pub trait TextMeasurer {
    fn measure_text(
        &mut self,
        text: &str,
        family: WriterFontFamily,
        size_px: f32,
        weight: i8,
    ) -> f32;
}

impl<F> TextMeasurer for F
where
    F: FnMut(&str, WriterFontFamily, f32, i8) -> f32,
{
    fn measure_text(
        &mut self,
        text: &str,
        family: WriterFontFamily,
        size_px: f32,
        weight: i8,
    ) -> f32 {
        self(text, family, size_px, weight)
    }
}
