#![cfg(feature = "color-glyphs")]
// Glyphs that a font draws in colors of its own: the layers and the paints of
// `COLR`, and the pictures of `CBDT` and `sbix`. Every glyph of the test
// fonts fills the square of its em, `EM` pixels wide.

use cranpose_render_common::{
    glyph_mask::GlyphMaskCache,
    layer_paint::LayerPaint,
    text_atlas::collect_solid_text_atlas_run,
    text_raster::{TextRasterRequest, rasterize_text},
};
use cranpose_text::{FontFamilyResolver, TextLayout, Typeface};
use cranpose_ui::text::{
    AnnotatedString, Shadow, SpanStyle, TextLayoutOptions, TextStyle, TextUnit,
};
use cranpose_ui_graphics::{Brush, Color, Point, Rect};

const PAINTS: &[u8] = include_bytes!("fonts/CranposeTestPaints.ttf");
const STRIKE: &[u8] = include_bytes!("fonts/CranposeTestStrike.ttf");
const SBIX: &[u8] = include_bytes!("fonts/CranposeTestSbix.ttf");
const EM: usize = 32;
const NONE: [u8; 4] = [0; 4];
const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const YELLOW: [u8; 4] = [255, 255, 0, 255];

fn style(color: Color) -> TextStyle {
    sized_style(EM as f32, color)
}

fn sized_style(size: f32, color: Color) -> TextStyle {
    TextStyle {
        span_style: SpanStyle {
            color: Some(color),
            font_size: TextUnit::Sp(size),
            ..SpanStyle::default()
        },
        ..TextStyle::default()
    }
}

// The pixels of a text, in rows of `width`.
struct Drawn {
    width: usize,
    pixels: Vec<u8>,
}

impl Drawn {
    fn pixel(&self, x: usize, y: usize) -> [u8; 4] {
        self.pixels.as_chunks::<4>().0[y * self.width + x]
    }

    // The pixels in the middles of the four quarters of the first em, in
    // reading order.
    fn quarters(&self) -> [[u8; 4]; 4] {
        let (near, far) = (EM / 4, EM * 3 / 4);
        [(near, near), (far, near), (near, far), (far, far)].map(|(x, y)| self.pixel(x, y))
    }
}

fn laid_out<T>(
    font: &[u8],
    text: &str,
    style: &TextStyle,
    read: impl FnOnce(&TextLayout) -> T,
) -> T {
    let typeface = Typeface::from_bytes(font.to_vec()).expect("the test font reads");
    let prepared = cranpose_ui::AppContext::new().enter(|| {
        cranpose_ui::text::set_text_fonts(FontFamilyResolver::new([typeface]));
        cranpose_ui::text::prepare_text_layout(
            &AnnotatedString::from(text),
            style,
            TextLayoutOptions::default(),
            None,
        )
    });
    read(&prepared.layout)
}

// `text` in `style` in a box one em taller and wider than its layout.
fn drawn_with(
    cache: &mut GlyphMaskCache,
    (font, text): (&[u8], &str),
    style: &TextStyle,
    layer_paint: &LayerPaint,
) -> Drawn {
    laid_out(font, text, style, |layout| {
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: layout.width() + EM as f32,
            height: layout.height() + EM as f32,
        };
        let request = TextRasterRequest::new(layout, text, rect, style, Color::WHITE, 1.0)
            .with_layer_paint(layer_paint);
        let image = rasterize_text(request, Some(cache)).expect("the text draws");
        Drawn {
            width: image.width as usize,
            pixels: image.pixels,
        }
    })
}

fn drawn(font: &[u8], text: &str, style: &TextStyle) -> Drawn {
    let mut cache = GlyphMaskCache::with_capacity_at_least_one(16);
    drawn_with(&mut cache, (font, text), style, &LayerPaint::NONE)
}

#[test]
fn a_layered_glyph_takes_the_text_color_only_where_its_font_asks_for_it() {
    let yellow = drawn(PAINTS, "A", &style(Color(1.0, 1.0, 0.0, 1.0)));
    assert_eq!(yellow.quarters(), [RED, YELLOW, RED, YELLOW]);
}

#[test]
fn a_cache_draws_a_layered_glyph_again_for_text_of_another_color() {
    let mut cache = GlyphMaskCache::with_capacity_at_least_one(16);
    let text = (PAINTS, "A");
    for (color, right) in [
        (Color(1.0, 1.0, 0.0, 1.0), YELLOW),
        (Color(0.0, 1.0, 0.0, 1.0), GREEN),
    ] {
        let image = drawn_with(&mut cache, text, &style(color), &LayerPaint::NONE);
        assert_eq!(image.quarters(), [RED, right, RED, right]);
    }
}

#[test]
fn texts_of_two_colors_share_a_cache_without_drawing_their_glyphs_again() {
    let mut cache = GlyphMaskCache::with_capacity_at_least_one(16);
    // `A` has a part in the color of the text, `B` has none.
    let mut frame = || {
        for color in [Color(1.0, 1.0, 0.0, 1.0), Color(0.0, 1.0, 0.0, 1.0)] {
            drawn_with(&mut cache, (PAINTS, "AB"), &style(color), &LayerPaint::NONE);
        }
        cache.stats().misses
    };
    assert_eq!([frame(), frame()], [3, 3]);
}

#[test]
fn a_gradient_runs_the_way_its_paint_names() {
    let image = drawn(PAINTS, "B", &style(Color::BLACK));
    let left = image.pixel(1, EM / 2);
    let right = image.pixel(EM - 2, EM / 2);
    assert!(
        left[0] > 230 && left[2] < 25,
        "the left edge is red: {left:?}"
    );
    assert!(
        right[2] > 230 && right[0] < 25,
        "the right edge is blue: {right:?}"
    );

    let image = drawn(PAINTS, "C", &style(Color::BLACK));
    let middle = image.pixel(EM / 2, EM / 2);
    assert!(middle[0] > 230, "the middle is red: {middle:?}");
    assert_eq!(image.pixel(0, 0), BLUE);

    // A sweep goes against the clock from the right: what lies above the
    // middle comes before what lies below it.
    let image = drawn(PAINTS, "D", &style(Color::BLACK));
    let above = image.pixel(EM - 2, EM / 2 - 3);
    let below = image.pixel(EM - 2, EM / 2 + 3);
    assert!(above[0] > 200, "the sweep starts red: {above:?}");
    assert!(below[2] > 200, "the sweep ends blue: {below:?}");
}

#[test]
fn a_composite_paint_keeps_the_part_that_its_mode_names() {
    let image = drawn(PAINTS, "E", &style(Color::BLACK));
    assert_eq!(image.quarters(), [NONE, NONE, GREEN, NONE]);
}

#[test]
fn a_moved_paint_keeps_its_opacity_under_that_of_the_text() {
    let image = drawn(PAINTS, "F", &style(Color::BLACK));
    let half_red = [255, 0, 0, 128];
    assert_eq!(image.quarters(), [NONE, half_red, NONE, half_red]);

    let image = drawn(PAINTS, "F", &style(Color(0.0, 0.0, 0.0, 0.5)));
    assert_eq!(image.pixel(EM * 3 / 4, EM / 4), [255, 0, 0, 64]);
}

#[test]
fn a_glyph_that_draws_past_its_advance_is_told_by_its_layout() {
    let style = style(Color::BLACK);
    let reach = laid_out(PAINTS, "G", &style, TextLayout::glyph_reach);
    let (right, middle) = (reach.x + reach.width, EM / 2);
    assert_eq!(right, (EM + middle) as f32);
    let image = drawn(PAINTS, "G", &style);
    assert_eq!(image.pixel(EM + middle / 2, middle), RED);
}

#[test]
fn a_picture_of_a_strike_sits_on_the_baseline() {
    for font in [STRIKE, SBIX] {
        let image = drawn(font, "A", &style(Color::BLACK));
        assert_eq!(image.quarters(), [RED, GREEN, BLUE, NONE]);
        assert_eq!(image.pixel(0, 0), RED);
        assert_eq!(image.pixel(EM / 2 - 1, EM - 1), BLUE);
        assert_eq!(image.pixel(0, EM), NONE);
    }
}

#[test]
fn a_picture_takes_the_size_of_its_text() {
    for font in [STRIKE, SBIX] {
        for times in [0.25, 2.0] {
            let size = EM as f32 * times;
            let image = drawn(font, "A", &sized_style(size, Color::BLACK));
            let at = |x: f32, y: f32| image.pixel((x * size) as usize, (y * size) as usize);
            assert_eq!(at(0.25, 0.25), RED, "{times}");
            assert_eq!(at(0.75, 0.25), GREEN, "{times}");
            assert_eq!(at(0.25, 0.75), BLUE, "{times}");
            assert_eq!(at(0.75, 0.75), NONE, "{times}");
        }
    }
}

#[test]
fn a_shadow_falls_from_a_color_glyph() {
    let mut style = style(Color::BLACK);
    style.span_style.shadow = Some(Shadow {
        color: Color(0.0, 0.0, 1.0, 1.0),
        offset: Point::new(0.0, EM as f32 / 2.0),
        blur_radius: 0.0,
    });
    let image = drawn(PAINTS, "F", &style);
    let below = image.pixel(EM * 3 / 4, EM + EM / 4);
    assert!(
        below[2] > 200 && below[0] == 0,
        "the shadow is blue: {below:?}"
    );
    let above = image.pixel(EM * 3 / 4, EM / 4);
    assert!(above[0] > 200, "the glyph lies over its shadow: {above:?}");
}

#[test]
fn a_gradient_text_draws_a_color_glyph_in_the_colors_of_its_font() {
    let mut style = style(Color::BLACK);
    style.span_style.color = None;
    style.span_style.brush = Some(Brush::linear_gradient(vec![Color::WHITE, Color::WHITE]));
    let image = drawn(PAINTS, "A", &style);
    assert_eq!(image.quarters(), [RED, [0, 0, 0, 255], RED, [0, 0, 0, 255]]);
}

#[test]
fn text_in_a_color_font_stays_out_of_the_one_color_atlas() {
    let style = style(Color::BLACK);
    let mut cache = GlyphMaskCache::with_capacity_at_least_one(16);
    let mut run = Vec::new();
    let collected = laid_out(PAINTS, "A", &style, |layout| {
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: layout.width(),
            height: layout.height(),
        };
        let request = TextRasterRequest::new(layout, "A", rect, &style, Color::WHITE, 1.0);
        collect_solid_text_atlas_run(request, &mut cache, &mut run)
    });
    assert!(collected.is_none() && run.is_empty());
}
