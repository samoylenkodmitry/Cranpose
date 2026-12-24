use std::rc::Rc;

use cranpose_render_common::{
    glyph_reach::InkSpread, text_fonts::TextFonts, text_raster::GlyphInk,
};
use cranpose_ui::{PreparedTextLayout, TextStyle, text::SharedTextStyle};
use cranpose_ui_graphics::{Color, Rect};

use crate::scene::TextDraw;

// `text` in `style` laid out with the fonts a renderer without app fonts
// hands its app, up to `width`.
pub(crate) fn laid_out(text: &str, style: &TextStyle, width: f32) -> Rc<PreparedTextLayout> {
    cranpose_ui::AppContext::new().enter(|| {
        cranpose_ui::text::set_text_fonts(TextFonts::from_fonts_or_default(&[]).resolver());
        cranpose_ui::text::prepare_text_layout(
            &cranpose_ui::text::AnnotatedString::from(text),
            style,
            Default::default(),
            Some(width),
        )
    })
}

// A draw of `text` in `style` at `font_size` pixels, laid out in `rect`.
pub(crate) fn text_draw(
    rect: Rect,
    text: &str,
    style: TextStyle,
    font_size: f32,
    color: Color,
) -> TextDraw {
    let mut style = style;
    style.span_style.font_size = cranpose_ui::text::TextUnit::Sp(font_size);
    let prepared = laid_out(text, &style, rect.width);
    let text = prepared.render_text();
    TextDraw {
        rect,
        snap_anchor: None,
        spread: InkSpread::of_text(&style, text.span_styles(), &prepared.layout),
        text,
        layout: prepared.layout.clone(),
        ink: GlyphInk::Painted,
        color,
        layer_paint: None,
        text_style: SharedTextStyle::new(style),
        scale: 1.0,
        clip: crate::item_clip::ItemClip::None,
    }
}
