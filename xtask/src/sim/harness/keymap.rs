use momoji::kernel::{HardwareKeyStroke, KeyCode, PhysicalKeyboardLayout};

pub fn char_to_keystroke(ch: char, layout: PhysicalKeyboardLayout) -> Option<HardwareKeyStroke> {
    if ch.is_ascii_lowercase() {
        let key = match ch {
            'a' => KeyCode::A,
            'b' => KeyCode::B,
            'c' => KeyCode::C,
            'd' => KeyCode::D,
            'e' => KeyCode::E,
            'f' => KeyCode::F,
            'g' => KeyCode::G,
            'h' => KeyCode::H,
            'i' => KeyCode::I,
            'j' => KeyCode::J,
            'k' => KeyCode::K,
            'l' => KeyCode::L,
            'm' => KeyCode::M,
            'n' => KeyCode::N,
            'o' => KeyCode::O,
            'p' => KeyCode::P,
            'q' => KeyCode::Q,
            'r' => KeyCode::R,
            's' => KeyCode::S,
            't' => KeyCode::T,
            'u' => KeyCode::U,
            'v' => KeyCode::V,
            'w' => KeyCode::W,
            'x' => KeyCode::X,
            'y' => KeyCode::Y,
            'z' => KeyCode::Z,
            _ => unreachable!(),
        };
        return Some(HardwareKeyStroke::simple(key));
    }
    if ch.is_ascii_uppercase() {
        let lower = char_to_keystroke(ch.to_ascii_lowercase(), layout)?;
        return Some(HardwareKeyStroke::with_mods(lower.key, true, false, false));
    }
    match ch {
        ' ' => return Some(HardwareKeyStroke::simple(KeyCode::Space)),
        '\n' => return Some(HardwareKeyStroke::simple(KeyCode::Enter)),
        '\t' => return Some(HardwareKeyStroke::simple(KeyCode::Tab)),
        '0' => return Some(HardwareKeyStroke::simple(KeyCode::Num0)),
        '1' => return Some(HardwareKeyStroke::simple(KeyCode::Num1)),
        '2' => return Some(HardwareKeyStroke::simple(KeyCode::Num2)),
        '3' => return Some(HardwareKeyStroke::simple(KeyCode::Num3)),
        '4' => return Some(HardwareKeyStroke::simple(KeyCode::Num4)),
        '5' => return Some(HardwareKeyStroke::simple(KeyCode::Num5)),
        '6' => return Some(HardwareKeyStroke::simple(KeyCode::Num6)),
        '7' => return Some(HardwareKeyStroke::simple(KeyCode::Num7)),
        '8' => return Some(HardwareKeyStroke::simple(KeyCode::Num8)),
        '9' => return Some(HardwareKeyStroke::simple(KeyCode::Num9)),
        ',' => return Some(HardwareKeyStroke::simple(KeyCode::Comma)),
        '<' => {
            return Some(HardwareKeyStroke::with_mods(
                KeyCode::Comma,
                true,
                false,
                false,
            ))
        }
        '.' => return Some(HardwareKeyStroke::simple(KeyCode::Period)),
        '>' => {
            return Some(HardwareKeyStroke::with_mods(
                KeyCode::Period,
                true,
                false,
                false,
            ))
        }
        '/' => return Some(HardwareKeyStroke::simple(KeyCode::Slash)),
        '?' => {
            return Some(HardwareKeyStroke::with_mods(
                KeyCode::Slash,
                true,
                false,
                false,
            ))
        }
        '!' => {
            return Some(HardwareKeyStroke::with_mods(
                KeyCode::Num1,
                true,
                false,
                false,
            ))
        }
        '#' => {
            return Some(HardwareKeyStroke::with_mods(
                KeyCode::Num3,
                true,
                false,
                false,
            ))
        }
        '$' => {
            return Some(HardwareKeyStroke::with_mods(
                KeyCode::Num4,
                true,
                false,
                false,
            ))
        }
        '%' => {
            return Some(HardwareKeyStroke::with_mods(
                KeyCode::Num5,
                true,
                false,
                false,
            ))
        }
        _ => {}
    }

    match layout {
        PhysicalKeyboardLayout::Us => match ch {
            '@' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Num2,
                true,
                false,
                false,
            )),
            '^' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Num6,
                true,
                false,
                false,
            )),
            '&' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Num7,
                true,
                false,
                false,
            )),
            '*' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Num8,
                true,
                false,
                false,
            )),
            '(' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Num9,
                true,
                false,
                false,
            )),
            ')' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Num0,
                true,
                false,
                false,
            )),
            '-' => Some(HardwareKeyStroke::simple(KeyCode::Minus)),
            '_' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Minus,
                true,
                false,
                false,
            )),
            '=' => Some(HardwareKeyStroke::simple(KeyCode::Equals)),
            '+' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Equals,
                true,
                false,
                false,
            )),
            '[' => Some(HardwareKeyStroke::simple(KeyCode::LeftBracket)),
            '{' => Some(HardwareKeyStroke::with_mods(
                KeyCode::LeftBracket,
                true,
                false,
                false,
            )),
            ']' => Some(HardwareKeyStroke::simple(KeyCode::RightBracket)),
            '}' => Some(HardwareKeyStroke::with_mods(
                KeyCode::RightBracket,
                true,
                false,
                false,
            )),
            '\\' => Some(HardwareKeyStroke::simple(KeyCode::Backslash)),
            '|' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Backslash,
                true,
                false,
                false,
            )),
            ';' => Some(HardwareKeyStroke::simple(KeyCode::Semicolon)),
            ':' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Semicolon,
                true,
                false,
                false,
            )),
            '\'' => Some(HardwareKeyStroke::simple(KeyCode::Apostrophe)),
            '"' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Apostrophe,
                true,
                false,
                false,
            )),
            '`' => Some(HardwareKeyStroke::simple(KeyCode::Grave)),
            '~' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Grave,
                true,
                false,
                false,
            )),
            _ => None,
        },
        PhysicalKeyboardLayout::Jis => match ch {
            '"' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Num2,
                true,
                false,
                false,
            )),
            '&' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Num6,
                true,
                false,
                false,
            )),
            '\'' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Num7,
                true,
                false,
                false,
            )),
            '(' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Num8,
                true,
                false,
                false,
            )),
            ')' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Num9,
                true,
                false,
                false,
            )),
            '-' => Some(HardwareKeyStroke::simple(KeyCode::Minus)),
            '=' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Minus,
                true,
                false,
                false,
            )),
            '^' => Some(HardwareKeyStroke::simple(KeyCode::Equals)),
            '~' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Equals,
                true,
                false,
                false,
            )),
            '¥' => Some(HardwareKeyStroke::simple(KeyCode::Yen)),
            '|' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Yen,
                true,
                false,
                false,
            )),
            '@' => Some(HardwareKeyStroke::simple(KeyCode::LeftBracket)),
            '`' => Some(HardwareKeyStroke::with_mods(
                KeyCode::LeftBracket,
                true,
                false,
                false,
            )),
            '[' => Some(HardwareKeyStroke::simple(KeyCode::RightBracket)),
            '{' => Some(HardwareKeyStroke::with_mods(
                KeyCode::RightBracket,
                true,
                false,
                false,
            )),
            ']' => Some(HardwareKeyStroke::simple(KeyCode::Backslash)),
            '}' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Backslash,
                true,
                false,
                false,
            )),
            ';' => Some(HardwareKeyStroke::simple(KeyCode::Semicolon)),
            '+' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Semicolon,
                true,
                false,
                false,
            )),
            ':' => Some(HardwareKeyStroke::simple(KeyCode::Apostrophe)),
            '*' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Apostrophe,
                true,
                false,
                false,
            )),
            '\\' => Some(HardwareKeyStroke::simple(KeyCode::Ro)),
            '_' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Ro,
                true,
                false,
                false,
            )),
            _ => None,
        },
    }
}
