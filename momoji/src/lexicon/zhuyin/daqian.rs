//! Standard Taiwan Daqian (大千) physical keyboard layout mapping and
//! slot-based syllable composer with live-query support.

use super::syllable::{format_zhuyin, is_valid_base_syllable, pack_base_syllable, ZhuyinSyllable};
use crate::kernel::KeyCode;

pub const MAX_COMPOSER_SYLLABLES: usize = 8;

/// Classification of one physical key on the standard Daqian Zhuyin keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaqianKeyKind {
    /// Initial consonant index `1..=21` (`ㄅ..ㄙ`).
    Initial(u8),
    /// Medial glide index `1..=3` (`ㄧ`, `ㄨ`, `ㄩ`).
    Medial(u8),
    /// Final rime index `1..=13` (`ㄚ..ㄦ`).
    Final(u8),
    /// Tone key `1..=5` (`Space`=1, `6`=2, `3`=3, `4`=4, `7`=5).
    Tone(u8),
}

/// Maps a physical key on a US/JIS keyboard using standard Daqian positions.
pub fn map_daqian_key(key: KeyCode) -> Option<DaqianKeyKind> {
    use DaqianKeyKind::{Final, Initial, Medial, Tone};
    Some(match key {
        // Initials (21)
        KeyCode::Num1 => Initial(1),  // ㄅ
        KeyCode::Q => Initial(2),     // ㄆ
        KeyCode::A => Initial(3),     // ㄇ
        KeyCode::Z => Initial(4),     // ㄈ
        KeyCode::Num2 => Initial(5),  // ㄉ
        KeyCode::W => Initial(6),     // ㄊ
        KeyCode::S => Initial(7),     // ㄋ
        KeyCode::X => Initial(8),     // ㄌ
        KeyCode::E => Initial(9),     // ㄍ
        KeyCode::D => Initial(10),    // ㄎ
        KeyCode::C => Initial(11),    // ㄏ
        KeyCode::R => Initial(12),    // ㄐ
        KeyCode::F => Initial(13),    // ㄑ
        KeyCode::V => Initial(14),    // ㄒ
        KeyCode::Num5 => Initial(15), // ㄓ
        KeyCode::T => Initial(16),    // ㄔ
        KeyCode::G => Initial(17),    // ㄕ
        KeyCode::B => Initial(18),    // ㄖ
        KeyCode::Y => Initial(19),    // ㄗ
        KeyCode::H => Initial(20),    // ㄘ
        KeyCode::N => Initial(21),    // ㄙ
        // Medials (3)
        KeyCode::U => Medial(1), // ㄧ
        KeyCode::J => Medial(2), // ㄨ
        KeyCode::M => Medial(3), // ㄩ
        // Finals (13)
        KeyCode::Num8 => Final(1),       // ㄚ
        KeyCode::I => Final(2),          // ㄛ
        KeyCode::K => Final(3),          // ㄜ
        KeyCode::Comma => Final(4),      // ㄝ
        KeyCode::Num9 => Final(5),       // ㄞ
        KeyCode::O => Final(6),          // ㄟ
        KeyCode::L => Final(7),          // ㄠ
        KeyCode::Period => Final(8),     // ㄡ
        KeyCode::Num0 => Final(9),       // ㄢ
        KeyCode::P => Final(10),         // ㄣ
        KeyCode::Semicolon => Final(11), // ㄤ
        KeyCode::Slash => Final(12),     // ㄥ
        KeyCode::Minus => Final(13),     // ㄦ
        // Tones (5)
        KeyCode::Space => Tone(1),
        KeyCode::Num6 => Tone(2), // ˊ
        KeyCode::Num3 => Tone(3), // ˇ
        KeyCode::Num4 => Tone(4), // ˋ
        KeyCode::Num7 => Tone(5), // ˙
        _ => return None,
    })
}

/// Stateful slot-based Daqian syllable composer supporting overwrite-in-slot,
/// tone-dropping Backspace, and live uncommitted query syllables.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DaqianComposer {
    committed: Vec<ZhuyinSyllable>,
    active_initial: u8,
    active_medial: u8,
    active_final: u8,
    invalid_active: bool,
}

impl DaqianComposer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.committed.is_empty() && !self.has_active()
    }

    pub fn has_active(&self) -> bool {
        self.active_initial != 0 || self.active_medial != 0 || self.active_final != 0
    }

    pub fn has_invalid_active(&self) -> bool {
        self.invalid_active
    }

    pub fn committed(&self) -> &[ZhuyinSyllable] {
        &self.committed
    }

    fn active_base(&self) -> u16 {
        pack_base_syllable(self.active_initial, self.active_medial, self.active_final)
    }

    fn clear_active(&mut self) {
        self.active_initial = 0;
        self.active_medial = 0;
        self.active_final = 0;
        self.invalid_active = false;
    }

    /// Feeds one Daqian keystroke into the composer. Returns `true` when the
    /// composer state changed (including flagging an invalid commit attempt).
    pub fn feed_key(&mut self, key: KeyCode) -> bool {
        let Some(kind) = map_daqian_key(key) else {
            return false;
        };
        match kind {
            DaqianKeyKind::Initial(idx) => {
                if self.committed.len() >= MAX_COMPOSER_SYLLABLES && !self.has_active() {
                    return false;
                }
                self.active_initial = idx;
                self.invalid_active = false;
                true
            }
            DaqianKeyKind::Medial(idx) => {
                if self.committed.len() >= MAX_COMPOSER_SYLLABLES && !self.has_active() {
                    return false;
                }
                self.active_medial = idx;
                self.invalid_active = false;
                true
            }
            DaqianKeyKind::Final(idx) => {
                if self.committed.len() >= MAX_COMPOSER_SYLLABLES && !self.has_active() {
                    return false;
                }
                self.active_final = idx;
                self.invalid_active = false;
                true
            }
            DaqianKeyKind::Tone(tone) => {
                let base = self.active_base();
                if base == 0 {
                    return false;
                }
                if !is_valid_base_syllable(base) {
                    let changed = !self.invalid_active;
                    self.invalid_active = true;
                    return changed;
                }
                if self.committed.len() >= MAX_COMPOSER_SYLLABLES {
                    return false;
                }
                self.committed.push(ZhuyinSyllable::new(base, tone));
                self.clear_active();
                true
            }
        }
    }

    /// Deletes the last active slot (`final -> medial -> initial`), or pops the
    /// last committed syllable back into active state with its tone stripped so
    /// fixing a mistyped tone takes one Backspace plus one tone key.
    pub fn backspace(&mut self) -> bool {
        if self.active_final != 0 {
            self.active_final = 0;
            self.invalid_active = false;
            return true;
        }
        if self.active_medial != 0 {
            self.active_medial = 0;
            self.invalid_active = false;
            return true;
        }
        if self.active_initial != 0 {
            self.active_initial = 0;
            self.invalid_active = false;
            return true;
        }
        if let Some(prev) = self.committed.pop() {
            let (i, m, f) = super::syllable::unpack_base_syllable(prev.base);
            self.active_initial = i;
            self.active_medial = m;
            self.active_final = f;
            self.invalid_active = false;
            return true;
        }
        false
    }

    pub fn clear(&mut self) -> bool {
        if self.is_empty() && !self.invalid_active {
            return false;
        }
        self.committed.clear();
        self.clear_active();
        true
    }

    /// Formats committed syllables (space-separated) plus any in-progress
    /// active syllable for display in the lookup input strip.
    pub fn display_text(&self) -> String {
        let mut parts: Vec<String> = self
            .committed
            .iter()
            .map(|syl| format_zhuyin(syl.base, syl.tone))
            .collect();
        let active = self.active_base();
        if active != 0 {
            parts.push(format_zhuyin(active, 0));
        }
        parts.join(" ")
    }

    /// Returns the syllables to query in [`super::ZhuyinStore::search`].
    /// Committed syllables keep their explicit tones (`1..=5`); a valid
    /// non-empty active syllable is appended with `tone = 0` (any tone) so
    /// candidates stream live as the user types.
    pub fn query_syllables(&self) -> Vec<ZhuyinSyllable> {
        let mut out = self.committed.clone();
        let active = self.active_base();
        if active != 0 && is_valid_base_syllable(active) {
            out.push(ZhuyinSyllable::new(active, 0));
        }
        out
    }
}
