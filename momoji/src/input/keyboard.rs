use super::{RawEvdevEvent, EV_KEY};
use crate::ime::{HardwareKeyStroke, KeyCode};

const KEY_LEFTSHIFT: u16 = 42;
const KEY_RIGHTSHIFT: u16 = 54;
const KEY_LEFTCTRL: u16 = 29;
const KEY_RIGHTCTRL: u16 = 97;
const KEY_LEFTALT: u16 = 56;
const KEY_RIGHTALT: u16 = 100;
const KEY_CAPSLOCK: u16 = 58;

/// Stateful Linux evdev keyboard decoder tracking Shift/Ctrl/Alt/CapsLock modifiers
/// and mapping standard ANSI/JIS/Mac-JIS Linux keycodes to `HardwareKeyStroke`.
#[derive(Default)]
pub struct KeyboardStateMachine {
    left_shift: bool,
    right_shift: bool,
    left_ctrl: bool,
    right_ctrl: bool,
    left_alt: bool,
    right_alt: bool,
    caps_lock: bool,
}

impl KeyboardStateMachine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Aggregated `(shift, ctrl, alt, caps_lock)` state for
    /// `MOMOJI_INPUT_DEBUG` diagnostics (no text is exposed).
    pub fn modifiers(&self) -> (bool, bool, bool, bool) {
        (
            self.left_shift || self.right_shift,
            self.left_ctrl || self.right_ctrl,
            self.left_alt || self.right_alt,
            self.caps_lock,
        )
    }

    pub fn feed(&mut self, ev: RawEvdevEvent) -> Option<HardwareKeyStroke> {
        if ev.ev_type != EV_KEY {
            return None;
        }
        let pressed = ev.value != 0; // 1 = down, 2 = repeat, 0 = up
        match ev.code {
            KEY_LEFTSHIFT => {
                self.left_shift = pressed;
                return None;
            }
            KEY_RIGHTSHIFT => {
                self.right_shift = pressed;
                return None;
            }
            KEY_LEFTCTRL => {
                self.left_ctrl = pressed;
                return None;
            }
            KEY_RIGHTCTRL => {
                self.right_ctrl = pressed;
                return None;
            }
            KEY_LEFTALT => {
                self.left_alt = pressed;
                return None;
            }
            KEY_RIGHTALT => {
                self.right_alt = pressed;
                return None;
            }
            KEY_CAPSLOCK => {
                if ev.value == 1 {
                    self.caps_lock = !self.caps_lock;
                }
                return None;
            }
            _ => {}
        }

        if !pressed {
            return None;
        }

        let key = linux_keycode_to_ime(ev.code)?;
        let is_letter = matches!(
            key,
            KeyCode::A
                | KeyCode::B
                | KeyCode::C
                | KeyCode::D
                | KeyCode::E
                | KeyCode::F
                | KeyCode::G
                | KeyCode::H
                | KeyCode::I
                | KeyCode::J
                | KeyCode::K
                | KeyCode::L
                | KeyCode::M
                | KeyCode::N
                | KeyCode::O
                | KeyCode::P
                | KeyCode::Q
                | KeyCode::R
                | KeyCode::S
                | KeyCode::T
                | KeyCode::U
                | KeyCode::V
                | KeyCode::W
                | KeyCode::X
                | KeyCode::Y
                | KeyCode::Z
        );
        let base_shift = self.left_shift || self.right_shift;
        let shift = if is_letter {
            base_shift ^ self.caps_lock
        } else {
            base_shift
        };
        Some(HardwareKeyStroke::with_mods(
            key,
            shift,
            self.left_ctrl || self.right_ctrl,
            self.left_alt || self.right_alt,
        ))
    }
}

/// Maps Linux `<linux/input-event-codes.h>` keycodes to `KeyCode`.
pub fn linux_keycode_to_ime(code: u16) -> Option<KeyCode> {
    Some(match code {
        1 => KeyCode::Escape,
        2 => KeyCode::Num1,
        3 => KeyCode::Num2,
        4 => KeyCode::Num3,
        5 => KeyCode::Num4,
        6 => KeyCode::Num5,
        7 => KeyCode::Num6,
        8 => KeyCode::Num7,
        9 => KeyCode::Num8,
        10 => KeyCode::Num9,
        11 => KeyCode::Num0,
        12 => KeyCode::Minus,
        13 => KeyCode::Equals,
        14 => KeyCode::Backspace,
        15 => KeyCode::Tab,
        16 => KeyCode::Q,
        17 => KeyCode::W,
        18 => KeyCode::E,
        19 => KeyCode::R,
        20 => KeyCode::T,
        21 => KeyCode::Y,
        22 => KeyCode::U,
        23 => KeyCode::I,
        24 => KeyCode::O,
        25 => KeyCode::P,
        26 => KeyCode::LeftBracket,
        27 => KeyCode::RightBracket,
        28 | 96 => KeyCode::Enter, // KEY_ENTER | KEY_KPENTER
        30 => KeyCode::A,
        31 => KeyCode::S,
        32 => KeyCode::D,
        33 => KeyCode::F,
        34 => KeyCode::G,
        35 => KeyCode::H,
        36 => KeyCode::J,
        37 => KeyCode::K,
        38 => KeyCode::L,
        39 => KeyCode::Semicolon,
        40 => KeyCode::Apostrophe,
        41 => KeyCode::Grave,
        43 => KeyCode::Backslash,
        44 => KeyCode::Z,
        45 => KeyCode::X,
        46 => KeyCode::C,
        47 => KeyCode::V,
        48 => KeyCode::B,
        49 => KeyCode::N,
        50 => KeyCode::M,
        51 => KeyCode::Comma,
        52 => KeyCode::Period,
        53 => KeyCode::Slash,
        57 => KeyCode::Space,
        64 => KeyCode::F6,
        65 => KeyCode::F7,
        66 => KeyCode::F8,
        67 => KeyCode::F9,
        68 => KeyCode::F10,
        85 => KeyCode::ZenkakuHankaku,   // KEY_ZENKAKUHANKAKU
        89 => KeyCode::Ro,               // KEY_RO
        92 => KeyCode::Henkan,           // KEY_HENKAN
        93 => KeyCode::KatakanaHiragana, // KEY_KATAKANAHIRAGANA
        94 => KeyCode::Muhenkan,         // KEY_MUHENKAN
        102 => KeyCode::Home,
        103 => KeyCode::Up,
        104 => KeyCode::PageUp,
        105 => KeyCode::Left,
        106 => KeyCode::Right,
        107 => KeyCode::End,
        108 => KeyCode::Down,
        109 => KeyCode::PageDown,
        111 => KeyCode::ForwardDelete,
        122 => KeyCode::Kana, // KEY_HANGEUL (Mac JIS かな)
        123 => KeyCode::Eisu, // KEY_HANJA (Mac JIS 英数)
        124 => KeyCode::Yen,  // KEY_YEN
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_state_machine_tracks_modifiers_and_jis_keys() {
        let mut ksm = KeyboardStateMachine::new();
        // Press Left Shift (42) + A (30)
        assert!(ksm
            .feed(RawEvdevEvent {
                ev_type: EV_KEY,
                code: KEY_LEFTSHIFT,
                value: 1,
            })
            .is_none());
        let s = ksm
            .feed(RawEvdevEvent {
                ev_type: EV_KEY,
                code: 30,
                value: 1,
            })
            .unwrap();
        assert_eq!(s.key, KeyCode::A);
        assert!(s.shift);
        assert!(!s.ctrl);

        // Release Shift, press Henkan (92)
        ksm.feed(RawEvdevEvent {
            ev_type: EV_KEY,
            code: KEY_LEFTSHIFT,
            value: 0,
        });
        let h = ksm
            .feed(RawEvdevEvent {
                ev_type: EV_KEY,
                code: 92,
                value: 1,
            })
            .unwrap();
        assert_eq!(h.key, KeyCode::Henkan);
        assert!(!h.shift);
    }
}
