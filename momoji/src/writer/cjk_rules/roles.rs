use crate::sys_util::is_variation_selector;
use std::borrow::Cow;

/// Zero-dependency per-character typesetting roles. [`char_roles`] is the
/// single source of truth driving line-start/line-end kinsoku, hanging
/// punctuation, inseparable pairs, small-kana and upper-right shifts, and
/// vertical rotation so those rules cannot drift apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CharRoles(pub(super) u8);

impl CharRoles {
    pub const NO_LINE_START: Self = Self(1 << 0);
    pub const NO_LINE_END: Self = Self(1 << 1);
    pub const HANGING_ALLOWED: Self = Self(1 << 2);
    pub const INSEPARABLE: Self = Self(1 << 3);
    pub const SMALL_KANA: Self = Self(1 << 4);
    pub const UPPER_RIGHT_PUNCT: Self = Self(1 << 5);
    pub const ROTATE_VERTICAL: Self = Self(1 << 6);

    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl std::ops::BitOr for CharRoles {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

pub const NO_LINE_START: CharRoles = CharRoles::NO_LINE_START;
pub const NO_LINE_END: CharRoles = CharRoles::NO_LINE_END;
pub const HANGING_ALLOWED: CharRoles = CharRoles::HANGING_ALLOWED;
pub const INSEPARABLE: CharRoles = CharRoles::INSEPARABLE;
pub const SMALL_KANA: CharRoles = CharRoles::SMALL_KANA;
pub const UPPER_RIGHT_PUNCT: CharRoles = CharRoles::UPPER_RIGHT_PUNCT;
pub const ROTATE_VERTICAL: CharRoles = CharRoles::ROTATE_VERTICAL;

/// Classifies one character's typesetting roles. `SMALL_KANA` includes
/// small `ヵ`/`ヶ` consistently for both line-start prohibition and
/// small-kana shift.
pub const fn char_roles(ch: char) -> CharRoles {
    let mut bits = 0u8;
    // Subsets of NO_LINE_START are classified once and unioned in,
    // so the small-kana / hanging / inseparable lists appear only
    // here instead of being repeated in the line-start match.
    let small_kana = matches!(
        ch,
        'ぁ' | 'ぃ'
            | 'ぅ'
            | 'ぇ'
            | 'ぉ'
            | 'っ'
            | 'ゃ'
            | 'ゅ'
            | 'ょ'
            | 'ゎ'
            | 'ゕ'
            | 'ゖ'
            | 'ァ'
            | 'ィ'
            | 'ゥ'
            | 'ェ'
            | 'ォ'
            | 'ッ'
            | 'ャ'
            | 'ュ'
            | 'ョ'
            | 'ヮ'
            | 'ヵ'
            | 'ヶ'
    );
    let hanging_allowed = matches!(ch, '。' | '、' | '，' | '．');
    let inseparable = matches!(ch, '…' | '⋯' | '‥' | '―' | '—' | '〳' | '〴' | '〵');
    if matches!(
        ch,
        '」' | '』'
            | '）'
            | ')'
            | '】'
            | '》'
            | '〉'
            | '〕'
            | '］'
            | '｝'
            | '〟'
            | '‐'
            | '゠'
            | '–'
            | '〜'
            | '～'
            | 'ー'
            | '！'
            | '？'
            | '!'
            | '?'
            | '‼'
            | '⁉'
            | '⁇'
            | '⁈'
            | '・'
            | '：'
            | '；'
            | '々'
            | '〻'
            | 'ゝ'
            | 'ゞ'
            | 'ヽ'
            | 'ヾ'
    ) || small_kana
        || hanging_allowed
        || inseparable
    {
        bits |= NO_LINE_START.0;
    }
    if matches!(
        ch,
        '「' | '『' | '（' | '【' | '《' | '〈' | '〔' | '［' | '｛' | '〝'
    ) {
        bits |= NO_LINE_END.0;
    }
    if hanging_allowed {
        bits |= HANGING_ALLOWED.0;
    }
    if inseparable {
        bits |= INSEPARABLE.0;
    }
    if small_kana {
        bits |= SMALL_KANA.0;
    }
    if matches!(ch, '、' | '。' | '，' | '．' | '｡' | '､') {
        bits |= UPPER_RIGHT_PUNCT.0;
    }
    let cp = ch as u32;
    if matches!(
        ch,
        'ー' | '―'
            | '—'
            | '–'
            | '‐'
            | '゠'
            | '─'
            | '…'
            | '⋯'
            | '‥'
            | '～'
            | '〜'
            | '~'
            | '-'
            | '＝'
            | '='
            | '：'
            | ':'
            | ';'
            | '←'
            | '→'
            | '↑'
            | '↓'
    ) || (cp >= 0x21 && cp <= 0x7E)
    {
        bits |= ROTATE_VERTICAL.0;
    }
    CharRoles(bits)
}

/// Roles for a whole grapheme cluster: returns the base character's roles
/// when any trailing code points are variation selectors, else empty.
pub fn char_roles_for_cluster(cluster: &str) -> CharRoles {
    let mut it = cluster.chars();
    let Some(ch) = it.next() else {
        return CharRoles(0);
    };
    if !it.all(is_variation_selector) {
        return CharRoles(0);
    }
    char_roles(ch)
}

/// Centralized typesetting geometry ratios/offsets. Every former
/// scattered literal (layout and vertical/horizontal rendering) reads
/// from [`DEFAULT_TYPESET_METRICS`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TypesetMetrics {
    pub vertical_cell_step_ratio: f32,
    pub vertical_col_step_ratio: f32,
    pub horizontal_line_step_ratio: f32,
    pub vertical_upper_right_shift: (f32, f32),
    pub vertical_small_kana_shift: (f32, f32),
    pub horizontal_min_space_ratio: f32,
    pub horizontal_min_glyph_ratio: f32,
    pub horizontal_min_word_ratio: f32,
}

/// Column-0 center inset from `bounds.right` in base-font-size units,
/// reserving the right-side ruby track (`[+0.56*S, +1.01*S]`) inside `body_rect`.
pub const VERTICAL_FIRST_COL_RIGHT_INSET_RATIO: f32 = 1.05;
/// Line-0 baseline offset below `bounds.top` in base-font-size units,
/// reserving top-side ruby headroom (`[-1.43*S, -0.98*S]`) inside `body_rect`.
pub const HORIZONTAL_FIRST_LINE_BASELINE_RATIO: f32 = 1.48;
/// Horizontal gap from a vertical base column center to the near edge of its right-side ruby.
pub const VERTICAL_RUBY_GAP_RATIO: f32 = 0.56;
/// Vertical gap from a horizontal base line's baseline to the ruby descender pad.
pub const HORIZONTAL_RUBY_GAP_RATIO: f32 = 0.98;
/// Descender padding below horizontal ruby baseline in ruby-font-size units.
pub const HORIZONTAL_RUBY_DESCENDER_RATIO: f32 = 0.12;
/// Cell advance step for vertical ruby glyphs in ruby-font-size units.
pub const RUBY_VERTICAL_CELL_STEP_RATIO: f32 = 1.04;

pub const DEFAULT_TYPESET_METRICS: TypesetMetrics = TypesetMetrics {
    vertical_cell_step_ratio: 1.12,
    vertical_col_step_ratio: 1.85,
    horizontal_line_step_ratio: 1.90,
    vertical_upper_right_shift: (0.60, -0.62),
    vertical_small_kana_shift: (0.14, -0.12),
    horizontal_min_space_ratio: 0.28,
    horizontal_min_glyph_ratio: 0.25,
    horizontal_min_word_ratio: 0.22,
};

/// Data-driven line-breaking policy for the layout core. The
/// default keeps one hanging punctuation mark (`ぶら下げ`) and
/// resolves further line-start-prohibited runs by pushing the
/// previous character out （追い出し）.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TypesetPolicy {
    pub line_start_kinsoku: bool,
    pub line_end_kinsoku: bool,
    pub inseparable_pairs: bool,
    pub max_hanging_chars: usize,
    pub push_out_kinsoku: bool,
}

pub const DEFAULT_TYPESET_POLICY: TypesetPolicy = TypesetPolicy {
    line_start_kinsoku: true,
    line_end_kinsoku: true,
    inseparable_pairs: true,
    max_hanging_chars: 1,
    push_out_kinsoku: true,
};

#[derive(Debug, Clone)]
pub struct VerticalGlyph<'a> {
    pub text: Cow<'a, str>,
    pub rotate90: bool,
    pub shift_upper_right: bool,
    pub shift_small_kana: bool,
}

/// Pixel offset for a vertical glyph center under `metrics`:
/// upper-right punctuation first, then small kana, else zero.
pub fn vertical_glyph_offset(
    glyph: &VerticalGlyph<'_>,
    font_size_px: f32,
    metrics: &TypesetMetrics,
) -> (f32, f32) {
    if glyph.shift_upper_right {
        (
            font_size_px * metrics.vertical_upper_right_shift.0,
            font_size_px * metrics.vertical_upper_right_shift.1,
        )
    } else if glyph.shift_small_kana {
        (
            font_size_px * metrics.vertical_small_kana_shift.0,
            font_size_px * metrics.vertical_small_kana_shift.1,
        )
    } else {
        (0.0, 0.0)
    }
}

pub fn is_line_start_prohibited(cluster: &str) -> bool {
    char_roles_for_cluster(cluster).contains(NO_LINE_START)
}

/// Returns `true` when `cur` and `next` form an indivisible punctuation pair
/// (identical twins such as `……`/`――`/`──` or kunojiten pairs `〳〵`/`〴〵`).
pub fn is_inseparable_pair(cur: &str, next: &str) -> bool {
    matches!((cur, next), ("〳", "〵") | ("〴", "〵"))
        || (cur == next
            && !matches!(cur, "〳" | "〴" | "〵")
            && char_roles_for_cluster(cur).contains(INSEPARABLE))
}

pub fn map_for_vertical(cluster: &str) -> VerticalGlyph<'_> {
    let mut it = cluster.chars();
    let Some(ch) = it.next() else {
        return VerticalGlyph {
            text: Cow::Borrowed(""),
            rotate90: false,
            shift_upper_right: false,
            shift_small_kana: false,
        };
    };
    if it.next().is_some() {
        return VerticalGlyph {
            text: Cow::Borrowed(cluster),
            rotate90: false,
            shift_upper_right: false,
            shift_small_kana: false,
        };
    }

    let mapped_punct = match ch {
        '「' => Some("﹁"),
        '」' => Some("﹂"),
        '『' => Some("﹃"),
        '』' => Some("﹄"),
        '（' | '(' => Some("︵"),
        '）' | ')' => Some("︶"),
        '【' => Some("︻"),
        '】' => Some("︼"),
        '《' => Some("︽"),
        '》' => Some("︾"),
        '〈' | '＜' => Some("︿"),
        '〉' | '＞' => Some("﹀"),
        '〔' => Some("︹"),
        '〕' => Some("︺"),
        '［' => Some("﹇"),
        '］' => Some("﹈"),
        '｛' => Some("︷"),
        '｝' => Some("︸"),
        _ => None,
    };
    if let Some(p) = mapped_punct {
        return VerticalGlyph {
            text: Cow::Borrowed(p),
            rotate90: false,
            shift_upper_right: false,
            shift_small_kana: false,
        };
    }

    let roles = char_roles(ch);
    let rotate = roles.contains(ROTATE_VERTICAL);
    let shift_upper_right = roles.contains(UPPER_RIGHT_PUNCT);
    let shift_small_kana = roles.contains(SMALL_KANA);

    VerticalGlyph {
        text: Cow::Borrowed(cluster),
        rotate90: rotate,
        shift_upper_right,
        shift_small_kana,
    }
}
