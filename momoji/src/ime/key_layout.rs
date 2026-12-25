use crate::kernel::{HardwareKeyStroke, KeyCode, PhysicalKeyboardLayout};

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
