//! Shared pure E-Ink drawing primitives for `ui` widgets.

use crate::kernel::{RectF, WriterFontFamily};
use crate::render::{GrayCanvas, SwashFontEngine, TextStyle};
use unicode_segmentation::UnicodeSegmentation;

/// Style and geometry for a standard E-Ink button.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ButtonSpec<'a> {
    pub rect: RectF,
    pub label: &'a str,
    /// Inverted (black fill, white bold text) when true; outlined otherwise.
    pub selected: bool,
    pub font_size: f32,
}

impl<'a> ButtonSpec<'a> {
    pub(crate) fn new(rect: RectF, label: &'a str, selected: bool, font_size: f32) -> Self {
        Self {
            rect,
            label,
            selected,
            font_size,
        }
    }
}

/// Draws the shared E-Ink button: selected buttons are filled black with bold
/// white text; unselected buttons are white with a 2px black border and
/// regular black text.
pub(crate) fn draw_button(
    canvas: &mut GrayCanvas,
    fonts: &mut SwashFontEngine,
    spec: ButtonSpec<'_>,
) {
    if spec.selected {
        canvas.fill_rect(spec.rect, 0x00);
    } else {
        canvas.fill_rect(spec.rect, 0xFF);
        canvas.stroke_rect(spec.rect, 2.0, 0x00);
    }
    fonts.draw_text_centered(
        canvas,
        spec.label,
        spec.rect,
        TextStyle::new(
            WriterFontFamily::Gothic,
            spec.font_size,
            if spec.selected { 2 } else { 0 },
            if spec.selected { 0xFF } else { 0x00 },
        ),
    );
}

/// Truncates `text` by grapheme clusters so its measured width fits
/// `max_width`, appending `…` when anything was dropped and it still fits.
pub(crate) fn truncate_to_width(
    fonts: &mut SwashFontEngine,
    text: &str,
    max_width: f32,
    size_px: f32,
    weight_level: i8,
) -> String {
    if max_width <= 0.0 {
        return String::new();
    }
    if fonts.measure_text(text, WriterFontFamily::Gothic, size_px, weight_level) <= max_width {
        return text.to_string();
    }
    let ellipsis = "…";
    let ellipsis_w = fonts.measure_text(ellipsis, WriterFontFamily::Gothic, size_px, weight_level);
    let budget = (max_width - ellipsis_w).max(0.0);
    let mut out = String::new();
    let mut used_w = 0.0f32;
    for cluster in text.graphemes(true) {
        let cluster_w =
            fonts.measure_text(cluster, WriterFontFamily::Gothic, size_px, weight_level);
        if used_w + cluster_w > budget {
            break;
        }
        used_w += cluster_w;
        out.push_str(cluster);
    }
    if used_w + ellipsis_w <= max_width {
        out.push_str(ellipsis);
    }
    out
}

/// Wraps `text` into visual lines fitting within `max_width` using grapheme
/// cluster boundaries and respecting explicit `\n` breaks. Always emits at
/// least one cluster per line when a line is non-empty so narrow widths never
/// loop forever.
pub(crate) fn wrap_text_lines(
    fonts: &mut SwashFontEngine,
    text: &str,
    max_width: f32,
    size_px: f32,
    weight_level: i8,
) -> Vec<String> {
    if max_width <= 0.0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    for raw_line in text.split('\n') {
        if raw_line.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut used_w = 0.0f32;
        for cluster in raw_line.graphemes(true) {
            let cluster_w =
                fonts.measure_text(cluster, WriterFontFamily::Gothic, size_px, weight_level);
            if !current.is_empty() && used_w + cluster_w > max_width {
                lines.push(current);
                current = String::new();
                used_w = 0.0;
            }
            used_w += cluster_w;
            current.push_str(cluster);
        }
        if !current.is_empty() {
            lines.push(current);
        }
    }
    lines
}
