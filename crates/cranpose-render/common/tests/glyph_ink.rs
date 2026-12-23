#![cfg(feature = "embedded-default-font")]
// A glyph mask's ink holds every pixel of the mask that holds coverage and
// stops at the first row and column that holds some, and a run's ink is
// the box of its glyphs' inks: the pixels a renderer orders the run's text
// against the shapes around it by.

use cranpose_render_common::{
    glyph_mask::{GlyphInk, GlyphMaskCache},
    text_atlas::{AtlasGlyph, RunInk, collect_solid_text_atlas_run},
    text_fonts::TextFonts,
    text_raster::TextRasterRequest,
};
use cranpose_text::TextLayout;
use cranpose_ui::text::{AppContextTextMeasurer, text_style_for_draw_style};
use cranpose_ui_graphics::{Color, DrawTextMeasurer, DrawTextStyle, Rect};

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

#[test]
fn a_run_without_ink_and_an_inkless_glyph_add_nothing() {
    let mut ink = RunInk::EMPTY;
    ink.add(5, 5, GlyphInk::default());
    assert_eq!(ink, RunInk::EMPTY);
    ink.add(
        2,
        3,
        GlyphInk {
            left: 1,
            top: 0,
            right: 4,
            bottom: 2,
        },
    );
    assert_eq!(
        ink,
        RunInk {
            min: [3, 3],
            max: [6, 5],
        }
    );
}

// The glyphs of `text` at `size` pixels, the run's ink and the cache that
// holds their masks.
fn collect(text: &str, size: f32) -> (Vec<AtlasGlyph>, RunInk, GlyphMaskCache, TextLayout) {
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
    let mut glyphs = Vec::new();
    let ink = collect_solid_text_atlas_run(
        TextRasterRequest::new(&layout, text, rect, &ui_style, Color::WHITE, 1.0),
        &mut cache,
        &mut glyphs,
    )
    .expect("a solid run draws from the atlas");
    (glyphs, ink, cache, layout)
}

#[test]
fn a_runs_ink_is_the_box_of_the_pixels_its_masks_cover() {
    for size in [3.0, 7.5, 24.0] {
        let (glyphs, ink, mut cache, layout) = collect("C0.L18.0 Ogy", size);
        let mut covered = RunInk::EMPTY;
        for glyph in &glyphs {
            let mask = cache
                .mask_under(&glyph.key, layout.typefaces())
                .expect("a glyph of the run has a mask");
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
            covered.add(glyph.x, glyph.y, mask.ink);
        }
        assert_eq!(ink, covered, "{size} px");
    }
}
