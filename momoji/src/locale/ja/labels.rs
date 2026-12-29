use crate::kernel::{
    clamp_font_weight, PhysicalKeyboardLayout, ScreenOrientation, SpaceWidthMode,
    VerticalImeArrowMode, WriterFontFamily, WritingDirection,
};

pub const IME_MODE_BADGE_NATIVE: &str = "あ";
pub const IME_MODE_BADGE_DIRECT: &str = "A";

pub fn ime_mode_badge(native_mode: bool) -> &'static str {
    if native_mode {
        IME_MODE_BADGE_NATIVE
    } else {
        IME_MODE_BADGE_DIRECT
    }
}

pub fn screen_orientation_label(orientation: ScreenOrientation) -> &'static str {
    match orientation {
        ScreenOrientation::Portrait0 => "縦 0°",
        ScreenOrientation::Landscape90 => "横 90°",
        ScreenOrientation::Portrait180 => "縦 180°",
        ScreenOrientation::Landscape270 => "横 270°",
    }
}

pub fn writing_direction_short(direction: WritingDirection) -> &'static str {
    match direction {
        WritingDirection::Horizontal => "横",
        WritingDirection::VerticalRl => "縦",
    }
}

pub fn writer_font_family_label(family: WriterFontFamily) -> &'static str {
    match family {
        WriterFontFamily::Mincho => "明朝",
        WriterFontFamily::Gothic => "ゴシック",
        WriterFontFamily::Kyokasho => "教科書体",
    }
}

pub fn font_weight_label(level: i8) -> String {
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

pub fn physical_keyboard_layout_label(layout: PhysicalKeyboardLayout) -> &'static str {
    match layout {
        PhysicalKeyboardLayout::Us => "US 配列",
        PhysicalKeyboardLayout::Jis => "JIS 配列",
    }
}

pub fn space_width_mode_label(mode: SpaceWidthMode) -> &'static str {
    match mode {
        SpaceWidthMode::GenkoFullWidth => "原稿 (全角)",
        SpaceWidthMode::MarkdownHalfWidth => "MD (半角)",
    }
}

pub fn vertical_ime_arrow_mode_label(mode: VerticalImeArrowMode) -> &'static str {
    match mode {
        VerticalImeArrowMode::StandardIme => "標準 IME",
        VerticalImeArrowMode::VisualDirection => "視覚方向",
    }
}

/// Formats genkō-yōshi sheet count from cell count and cells-per-sheet constant.
pub fn format_genko_sheets(genko_cells: usize, cells_per_sheet: usize) -> String {
    let denom = cells_per_sheet.max(1) as f64;
    format!("{:.1}", genko_cells as f64 / denom)
}
