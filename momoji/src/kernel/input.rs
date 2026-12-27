#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhysicalKeyboardLayout {
    Us,
    Jis,
}

impl PhysicalKeyboardLayout {
    pub fn jp_label(self) -> &'static str {
        match self {
            Self::Us => "US 配列",
            Self::Jis => "JIS 配列",
        }
    }

    pub fn as_conf_str(self) -> &'static str {
        match self {
            Self::Us => "us",
            Self::Jis => "jis",
        }
    }

    pub fn from_conf_str(s: &str) -> Option<Self> {
        if s.trim().eq_ignore_ascii_case("jis") {
            Some(Self::Jis)
        } else if s.trim().eq_ignore_ascii_case("us") {
            Some(Self::Us)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpaceWidthMode {
    GenkoFullWidth,
    MarkdownHalfWidth,
}

impl SpaceWidthMode {
    pub fn jp_label(self) -> &'static str {
        match self {
            Self::GenkoFullWidth => "原稿 (全角)",
            Self::MarkdownHalfWidth => "MD (半角)",
        }
    }

    pub fn as_conf_str(self) -> &'static str {
        match self {
            Self::GenkoFullWidth => "full",
            Self::MarkdownHalfWidth => "half",
        }
    }

    pub fn from_conf_str(s: &str) -> Option<Self> {
        if s.trim().eq_ignore_ascii_case("half") {
            Some(Self::MarkdownHalfWidth)
        } else if s.trim().eq_ignore_ascii_case("full") {
            Some(Self::GenkoFullWidth)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerticalImeArrowMode {
    StandardIme,
    VisualDirection,
}

impl VerticalImeArrowMode {
    pub fn jp_label(self) -> &'static str {
        match self {
            Self::StandardIme => "標準 IME",
            Self::VisualDirection => "視覚方向",
        }
    }

    pub fn as_conf_str(self) -> &'static str {
        match self {
            Self::StandardIme => "standard",
            Self::VisualDirection => "visual",
        }
    }

    pub fn from_conf_str(s: &str) -> Option<Self> {
        if s.trim().eq_ignore_ascii_case("visual") {
            Some(Self::VisualDirection)
        } else if s.trim().eq_ignore_ascii_case("standard") {
            Some(Self::StandardIme)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyCode {
    Num0,
    Num1,
    Num2,
    Num3,
    Num4,
    Num5,
    Num6,
    Num7,
    Num8,
    Num9,
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,
    Up,
    Down,
    Left,
    Right,
    Comma,
    Period,
    Tab,
    Space,
    Enter,
    Backspace,
    Grave,
    Minus,
    Equals,
    LeftBracket,
    RightBracket,
    Backslash,
    Semicolon,
    Apostrophe,
    Slash,
    PageUp,
    PageDown,
    Escape,
    ForwardDelete,
    Home,
    End,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    // Japanese JIS dedicated keys (including Mac JIS 英数 / かな)
    ZenkakuHankaku,
    Eisu,
    Muhenkan,
    Henkan,
    KatakanaHiragana,
    Yen,
    Ro,
    Kana,
    LeftMeta, // KEY_LEFTMETA (Start / Super key)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HardwareKeyStroke {
    pub key: KeyCode,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl HardwareKeyStroke {
    pub const fn simple(key: KeyCode) -> Self {
        Self {
            key,
            shift: false,
            ctrl: false,
            alt: false,
        }
    }

    pub const fn with_mods(key: KeyCode, shift: bool, ctrl: bool, alt: bool) -> Self {
        Self {
            key,
            shift,
            ctrl,
            alt,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImePrefs {
    pub japanese_mode: bool,
    pub keyboard_layout: PhysicalKeyboardLayout,
    pub space_width_mode: SpaceWidthMode,
    pub vertical_arrow_mode: VerticalImeArrowMode,
}

impl Default for ImePrefs {
    fn default() -> Self {
        Self {
            japanese_mode: true,
            keyboard_layout: PhysicalKeyboardLayout::Us,
            space_width_mode: SpaceWidthMode::GenkoFullWidth,
            vertical_arrow_mode: VerticalImeArrowMode::StandardIme,
        }
    }
}

impl ImePrefs {
    pub fn mode_badge(self) -> &'static str {
        if self.japanese_mode {
            "あ"
        } else {
            "A"
        }
    }
}
