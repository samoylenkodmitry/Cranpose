#![cfg(feature = "font-hinting")]
// `FontHinting::Slight`: the flat edges of letters lie on whole rows of
// pixels in text that does not move.

use cranpose_render_common::{
    glyph_mask::GlyphMaskCache,
    text_fonts::default_typeface,
    text_raster::{TextRasterRequest, rasterize_text},
};
use cranpose_text::{FontFamilyResolver, FontHinting};
use cranpose_ui::text::{
    AnnotatedString, FontStyle, ParagraphStyle, SpanStyle, TextLayoutOptions, TextMotion,
    TextStyle, TextUnit,
};
use cranpose_ui_graphics::{Color, Rect};

const MASKS: usize = 16;

fn style(size: f32) -> TextStyle {
    TextStyle {
        span_style: SpanStyle {
            font_size: TextUnit::Sp(size),
            ..SpanStyle::default()
        },
        ..TextStyle::default()
    }
}

fn animated(size: f32) -> TextStyle {
    TextStyle {
        paragraph_style: ParagraphStyle {
            text_motion: Some(TextMotion::Animated),
            ..ParagraphStyle::default()
        },
        ..style(size)
    }
}

fn slanted(size: f32) -> TextStyle {
    let mut slanted = style(size);
    slanted.span_style.font_style = Some(FontStyle::Italic);
    slanted
}

fn cache(hinting: FontHinting) -> GlyphMaskCache {
    GlyphMaskCache::with_capacity_at_least_one(MASKS).with_static_hinting(hinting)
}

// The coverage of the darkest pixel of each row that `text` covers, from the
// top.
fn rows(cache: &mut GlyphMaskCache, text: &str, style: &TextStyle) -> Vec<u8> {
    let typeface = default_typeface().expect("the embedded typeface");
    let prepared = cranpose_ui::AppContext::new().enter(|| {
        cranpose_ui::text::set_text_fonts(FontFamilyResolver::new([typeface]));
        cranpose_ui::text::prepare_text_layout(
            &AnnotatedString::from(text),
            style,
            TextLayoutOptions::default(),
            None,
        )
    });
    let rect = Rect {
        x: 0.0,
        y: 0.0,
        width: prepared.layout.width().ceil(),
        height: prepared.layout.height().ceil(),
    };
    let request = TextRasterRequest::new(&prepared.layout, text, rect, style, Color::WHITE, 1.0);
    let image = rasterize_text(request, Some(cache)).expect("the text draws");
    let (pixels, _) = image.pixels.as_chunks::<4>();
    let width = usize::try_from(image.width).expect("a width");
    pixels
        .chunks_exact(width)
        .filter_map(|row| row.iter().map(|pixel| pixel[3]).max())
        .filter(|&coverage| coverage > 0)
        .collect()
}

#[test]
fn a_hinted_stem_fills_every_row_that_it_touches() {
    for size in 9..=20 {
        let style = style(f32::from(u8::try_from(size).expect("a small size")));
        let hinted = rows(&mut cache(FontHinting::Slight), "l", &style);
        assert!(
            hinted.iter().all(|&coverage| coverage == hinted[0]),
            "{size} px: {hinted:?}"
        );
        let plain = rows(&mut cache(FontHinting::None), "l", &style);
        assert!(
            plain[0] < plain[plain.len() / 2],
            "{size} px has a pale top row without hinting: {plain:?}"
        );
    }
}

#[test]
fn digits_of_three_pixels_cover_three_rows() {
    let hinted = rows(&mut cache(FontHinting::Slight), "0123456789", &style(3.0));
    assert_eq!(hinted.len(), 3, "{hinted:?}");
}

#[test]
fn a_cache_hints_only_the_text_that_stands_still_and_upright() {
    let mut hinting = cache(FontHinting::Slight);
    let mut plain = cache(FontHinting::None);
    let size = 13.0;
    assert_ne!(
        rows(&mut hinting, "H", &style(size)),
        rows(&mut plain, "H", &style(size))
    );
    for kept in [animated(size), slanted(size)] {
        assert_eq!(rows(&mut hinting, "H", &kept), rows(&mut plain, "H", &kept));
    }
}
