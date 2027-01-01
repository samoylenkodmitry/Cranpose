#![cfg(feature = "embedded-default-font")]
// A glyph mask's ink holds every pixel of the mask that holds coverage and
// stops at the first row and column that holds some: a renderer orders a text
// against the shapes around it by the inks of its glyphs.

use cranpose_render_common::{
    glyph_mask::{GlyphInk, GlyphMaskCache},
    text_fonts::TextFonts,
    text_raster::TextRasterRequest,
};
use cranpose_text::TextLayout;
use cranpose_ui::text::{AppContextTextMeasurer, text_style_for_draw_style};
use cranpose_ui_graphics::{Color, DrawTextMeasurer, DrawTextStyle, Rect};

use crate::atlas_glyphs::{AtlasGlyph, atlas_glyphs};

#[test]
fn a_masks_ink_leaves_out_its_rows_and_columns_without_coverage() {
    // Four columns, four rows: coverage only in the middle two rows, in
    // columns 1 and 2.
    let alpha = [
        0, 0, 0, 0, //
        0, 9, 0, 0, //
        0, 0, 255, 0, //
        0, 0, 0, 0,
    ];
    assert_eq!(
        GlyphInk::of(&alpha, 4),
        GlyphInk {
            left: 1,
            top: 1,
            right: 3,
            bottom: 3,
        }
    );
    assert_eq!(GlyphInk::of(&[0; 6], 3), GlyphInk::default());
}

// The glyphs of `text` at `size` pixels.
fn collect(text: &str, size: f32) -> Vec<AtlasGlyph> {
    let style = DrawTextStyle::new(size);
    let layout = cranpose_ui::AppContext::new().enter(|| {
        cranpose_ui::text::set_text_fonts(TextFonts::from_fonts_or_default(&[]).resolver());
        let measured = AppContextTextMeasurer.measure_text(text, &style);
        let handle = measured.layout.expect("an app context lays text out");
        TextLayout::clone(&handle.downcast::<TextLayout>().expect("an engine layout"))
    });
    let rect = Rect {
        x: 0.0,
        y: 0.0,
        width: 400.0,
        height: 100.0,
    };
    let ui_style = text_style_for_draw_style(&style);
    let mut cache = GlyphMaskCache::with_capacity_at_least_one(256);
    atlas_glyphs(
        TextRasterRequest::new(&layout, text, rect, &ui_style, Color::WHITE, 1.0),
        &mut cache,
    )
    .expect("a solid run draws from the atlas")
}

#[test]
fn a_masks_ink_is_the_box_of_the_pixels_it_covers() {
    for size in [3.0, 7.5, 24.0] {
        for glyph in collect("C0.L18.0 Ogy", size) {
            let mask = glyph.mask;
            let mut rows = vec![false; mask.height];
            let mut columns = vec![false; mask.width];
            for (index, &coverage) in mask.alpha.iter().enumerate() {
                if coverage != 0 {
                    rows[index / mask.width] = true;
                    columns[index % mask.width] = true;
                }
            }
            let first = |lines: &[bool]| lines.iter().position(|&line| line).unwrap_or(0);
            let end = |lines: &[bool]| lines.iter().rposition(|&line| line).map_or(0, |at| at + 1);
            assert_eq!(
                mask.ink,
                GlyphInk {
                    left: first(&columns),
                    top: first(&rows),
                    right: end(&columns),
                    bottom: end(&rows),
                },
                "glyph {} at {size} px",
                glyph.key.glyph_id
            );
        }
    }
}
