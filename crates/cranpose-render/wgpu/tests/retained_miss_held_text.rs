//! A pass that ends early at a kept block of tiles it cannot use, with a text
//! still held for a later draw, and starts again.

use cranpose_core::{MutableState, mutableStateOf};
use cranpose_ui::{
    Color, Column, ColumnSpec, Modifier, Size, Text, TextStyle, composable,
    text::{SpanStyle, TextUnit},
    widgets::{Box, BoxSpec},
};

use crate::{
    retained_full_repaint_cases::{CaseHarness, FORMAT, Mode, cold_pixels, solid_tile_block},
    support,
};

const PAGE: (u32, u32) = (280, 340);
const TILE: Color = Color(0.2, 0.35, 0.6, 1.0);
const SMALL: f32 = 20.0;
// A size whose glyphs make the glyph atlas grow, which drops the kept glyphs.
const LARGE: f32 = 900.0;

// Tiles without texts, a title in `size`, a label, then tiles with texts. The
// label is held at the second block, which misses once the title has grown the
// atlas.
#[composable]
fn TilesAroundLabel(size: MutableState<f32>) {
    let size = size.get();
    Column(
        Modifier::empty().padding(6.0),
        ColumnSpec::default(),
        move || {
            Box(Modifier::empty(), BoxSpec::default(), || {
                solid_tile_block(9, 16, (14.0, 12.0), TILE, '\0');
            });
            Box(
                Modifier::empty()
                    .size(Size::new(260.0, 60.0))
                    .clip_to_bounds(),
                BoxSpec::default(),
                move || {
                    let ink = SpanStyle {
                        color: Some(Color::WHITE),
                        font_size: TextUnit::Sp(size),
                        ..SpanStyle::default()
                    };
                    Text("MWQ@", Modifier::empty(), TextStyle::from_span_style(ink));
                },
            );
            Text("A held label", Modifier::empty(), TextStyle::default());
            Box(Modifier::empty(), BoxSpec::default(), || {
                solid_tile_block(9, 16, (14.0, 12.0), TILE, 'T');
            });
        },
    );
}

#[test]
fn a_label_held_when_a_kept_block_misses_draws_once() {
    let (_lock, renderer) =
        support::headless_renderer_parts_with_display_format(FORMAT).expect("a device");
    let mut page = CaseHarness::new(renderer, PAGE, || mutableStateOf(SMALL), TilesAroundLabel);
    let (_, first) = page.step(Mode::Full);
    page.step(Mode::Full);
    let (_, kept) = page.step(Mode::Full);
    assert!(
        kept.upload_bytes * 4 < first.upload_bytes,
        "both blocks are kept: {} bytes after {}",
        kept.upload_bytes,
        first.upload_bytes,
    );

    page.state.set(LARGE);
    let (grown, stats) = page.step(Mode::Full);
    assert!(stats.text_glyph_atlas_miss_pixels > 0, "{stats:?}");
    let (cold, _) = cold_pixels(
        PAGE,
        || mutableStateOf(SMALL),
        TilesAroundLabel,
        |size| {
            size.set(LARGE);
        },
    );
    support::assert_same_bytes("the grown title", PAGE.0, &grown, &cold);
}
