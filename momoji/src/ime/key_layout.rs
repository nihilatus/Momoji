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
    F6,
    F7,
    F8,
    F9,
    F10,
    // Japanese JIS dedicated keys (including Mac JIS 英数 / かな)
    ZenkakuHankaku,
    Eisu,
    Muhenkan,
    Henkan,
    KatakanaHiragana,
    Yen,
    Ro,
    Kana,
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

/// Resolves printable ASCII characters for both US ANSI and Japanese JIS 106/109 physical keyboards
/// directly from Linux evdev physical key positions.
pub fn resolve_printable_char(
    stroke: HardwareKeyStroke,
    layout: PhysicalKeyboardLayout,
) -> Option<char> {
    if stroke.ctrl || stroke.alt {
        return None;
    }

    if let Some(letter) = letter_char(stroke.key, stroke.shift) {
        return Some(letter);
    }

    match layout {
        PhysicalKeyboardLayout::Us => resolve_us_key(stroke.key, stroke.shift),
        PhysicalKeyboardLayout::Jis => resolve_jis_key(stroke.key, stroke.shift),
    }
}

fn letter_char(key: KeyCode, shift: bool) -> Option<char> {
    let base = match key {
        KeyCode::A => 'a',
        KeyCode::B => 'b',
        KeyCode::C => 'c',
        KeyCode::D => 'd',
        KeyCode::E => 'e',
        KeyCode::F => 'f',
        KeyCode::G => 'g',
        KeyCode::H => 'h',
        KeyCode::I => 'i',
        KeyCode::J => 'j',
        KeyCode::K => 'k',
        KeyCode::L => 'l',
        KeyCode::M => 'm',
        KeyCode::N => 'n',
        KeyCode::O => 'o',
        KeyCode::P => 'p',
        KeyCode::Q => 'q',
        KeyCode::R => 'r',
        KeyCode::S => 's',
        KeyCode::T => 't',
        KeyCode::U => 'u',
        KeyCode::V => 'v',
        KeyCode::W => 'w',
        KeyCode::X => 'x',
        KeyCode::Y => 'y',
        KeyCode::Z => 'z',
        _ => return None,
    };
    Some(if shift {
        base.to_ascii_uppercase()
    } else {
        base
    })
}

fn resolve_us_key(key: KeyCode, shift: bool) -> Option<char> {
    Some(match key {
        KeyCode::Num1 => {
            if shift {
                '!'
            } else {
                '1'
            }
        }
        KeyCode::Num2 => {
            if shift {
                '@'
            } else {
                '2'
            }
        }
        KeyCode::Num3 => {
            if shift {
                '#'
            } else {
                '3'
            }
        }
        KeyCode::Num4 => {
            if shift {
                '$'
            } else {
                '4'
            }
        }
        KeyCode::Num5 => {
            if shift {
                '%'
            } else {
                '5'
            }
        }
        KeyCode::Num6 => {
            if shift {
                '^'
            } else {
                '6'
            }
        }
        KeyCode::Num7 => {
            if shift {
                '&'
            } else {
                '7'
            }
        }
        KeyCode::Num8 => {
            if shift {
                '*'
            } else {
                '8'
            }
        }
        KeyCode::Num9 => {
            if shift {
                '('
            } else {
                '9'
            }
        }
        KeyCode::Num0 => {
            if shift {
                ')'
            } else {
                '0'
            }
        }
        KeyCode::Minus => {
            if shift {
                '_'
            } else {
                '-'
            }
        }
        KeyCode::Equals => {
            if shift {
                '+'
            } else {
                '='
            }
        }
        KeyCode::LeftBracket => {
            if shift {
                '{'
            } else {
                '['
            }
        }
        KeyCode::RightBracket => {
            if shift {
                '}'
            } else {
                ']'
            }
        }
        KeyCode::Backslash => {
            if shift {
                '|'
            } else {
                '\\'
            }
        }
        KeyCode::Semicolon => {
            if shift {
                ':'
            } else {
                ';'
            }
        }
        KeyCode::Apostrophe => {
            if shift {
                '"'
            } else {
                '\''
            }
        }
        KeyCode::Comma => {
            if shift {
                '<'
            } else {
                ','
            }
        }
        KeyCode::Period => {
            if shift {
                '>'
            } else {
                '.'
            }
        }
        KeyCode::Slash => {
            if shift {
                '?'
            } else {
                '/'
            }
        }
        KeyCode::Grave => {
            if shift {
                '~'
            } else {
                '`'
            }
        }
        _ => return None,
    })
}

fn resolve_jis_key(key: KeyCode, shift: bool) -> Option<char> {
    Some(match key {
        KeyCode::Num1 => {
            if shift {
                '!'
            } else {
                '1'
            }
        }
        KeyCode::Num2 => {
            if shift {
                '"'
            } else {
                '2'
            }
        }
        KeyCode::Num3 => {
            if shift {
                '#'
            } else {
                '3'
            }
        }
        KeyCode::Num4 => {
            if shift {
                '$'
            } else {
                '4'
            }
        }
        KeyCode::Num5 => {
            if shift {
                '%'
            } else {
                '5'
            }
        }
        KeyCode::Num6 => {
            if shift {
                '&'
            } else {
                '6'
            }
        }
        KeyCode::Num7 => {
            if shift {
                '\''
            } else {
                '7'
            }
        }
        KeyCode::Num8 => {
            if shift {
                '('
            } else {
                '8'
            }
        }
        KeyCode::Num9 => {
            if shift {
                ')'
            } else {
                '9'
            }
        }
        KeyCode::Num0 => {
            if shift {
                '~'
            } else {
                '0'
            }
        }
        KeyCode::Minus => {
            if shift {
                '='
            } else {
                '-'
            }
        }
        KeyCode::Equals => {
            if shift {
                '~'
            } else {
                '^'
            }
        }
        KeyCode::Yen => {
            if shift {
                '|'
            } else {
                '¥'
            }
        }
        KeyCode::LeftBracket => {
            if shift {
                '`'
            } else {
                '@'
            }
        }
        KeyCode::RightBracket => {
            if shift {
                '{'
            } else {
                '['
            }
        }
        KeyCode::Backslash => {
            if shift {
                '}'
            } else {
                ']'
            }
        }
        KeyCode::Semicolon => {
            if shift {
                '+'
            } else {
                ';'
            }
        }
        KeyCode::Apostrophe => {
            if shift {
                '*'
            } else {
                ':'
            }
        }
        KeyCode::Comma => {
            if shift {
                '<'
            } else {
                ','
            }
        }
        KeyCode::Period => {
            if shift {
                '>'
            } else {
                '.'
            }
        }
        KeyCode::Slash => {
            if shift {
                '?'
            } else {
                '/'
            }
        }
        KeyCode::Ro => {
            if shift {
                '_'
            } else {
                '\\'
            }
        }
        _ => return None,
    })
}
