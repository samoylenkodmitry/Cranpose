// The lettering on the wall: cobalt on glaze and dark cuts in brass.

use cranpose_ui::{
    text::{FontFamily, FontStyle, TextAlign, TextUnit},
    Color, TextStyle,
};

const FAMILY: &str = "Caprasimo";
pub(super) const COBALT: Color = Color(0.135, 0.185, 0.47, 1.0);
pub(super) const CUT: Color = Color(0.24, 0.14, 0.04, 1.0);

pub(super) fn lettering(size: f32, color: Color) -> TextStyle {
    let mut style = TextStyle::default();
    style.span_style.font_family = Some(FontFamily::named(FAMILY));
    style.span_style.font_size = TextUnit::Sp(size);
    style.span_style.color = Some(color);
    // The demo ships no slanted serif, so the letters are slanted here.
    style.span_style.font_style = Some(FontStyle::Italic);
    style.span_style.letter_spacing = TextUnit::Em(0.015);
    style.paragraph_style.line_height = TextUnit::Sp(size * 1.2);
    style.paragraph_style.text_align = TextAlign::Center;
    style
}
