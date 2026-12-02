//! Layout resolves to whole device pixels the way Compose's does: `dp` rounds
//! to pixels per value, weights give their leftover pixels to the leading
//! children, a fraction of the space rounds, and a text block's height rounds
//! up. The same screen then wraps and stacks to the same pixels as in Compose.

use cranpose_testing::{ComposeTestRule, PlacedSemanticsNode};
use cranpose_ui::{
    Alignment, Box, BoxSpec, Density, GridCells, LayoutDirection, LayoutModifierMeasureResult,
    LazyItems, LazyListScope, LazyVerticalGrid, LazyVerticalGridSpec, LazyVerticalStaggeredGrid,
    LazyVerticalStaggeredGridSpec, LinearArrangement, Modifier, PaddingValues, ParagraphStyle,
    ProvideLayoutDirection, Row, RowSpec, Size, SpanStyle, Text, TextStyle, rememberLazyGridState,
    rememberLazyStaggeredGridState,
    text::TextUnit,
    widgets::{FlowColumn, FlowRow, FlowSpec},
};

fn tagged(modifier: Modifier, label: &'static str) -> Modifier {
    modifier.semantics(move |config| {
        config.content_description = Some(label.to_string());
    })
}

fn placed(density: f32, window: Size, content: impl FnMut() + 'static) -> PlacedSemanticsNode {
    let mut rule = ComposeTestRule::with_density(density);
    rule.set_content(content).expect("the content composes");
    rule.placed_semantics(window)
        .expect("the content lays out")
        .expect("the content places something")
}

/// A node's left edge and width, in device pixels.
fn pixels(root: &PlacedSemanticsNode, label: &str, density: f32) -> (f32, f32) {
    let node = root
        .flatten()
        .into_iter()
        .find(|node| node.label.as_deref() == Some(label))
        .unwrap_or_else(|| panic!("{label} is placed"));
    (
        node.layout_bounds.x * density,
        node.layout_bounds.width * density,
    )
}

fn assert_pixels(actual: (f32, f32), expected: (f32, f32), label: &str) {
    assert!(
        (actual.0 - expected.0).abs() < 0.01 && (actual.1 - expected.1).abs() < 0.01,
        "{label}: left edge and width {actual:?} px, Compose places it at {expected:?} px"
    );
}

/// The gauntlet's card row on a Mate 20 X (#1215): three weighted cards in a
/// 1063 px row, 8.0466 dp apart at density 3. Compose rounds each gap to 24 px
/// and gives the 1015 px left over as 339, 338 and 338.
#[test]
fn weighted_children_share_whole_pixels_and_the_first_takes_the_spare() {
    let density = 3.0;
    let root = placed(density, Size::new(1063.0 / density, 400.0), || {
        Row(
            Modifier::empty().fill_max_width(),
            RowSpec::new().horizontal_arrangement(LinearArrangement::spaced_by(8.0466)),
            || {
                for label in ["first", "second", "third"] {
                    Box(
                        tagged(Modifier::empty().weight(1.0).height(40.0), label),
                        BoxSpec::default(),
                        || {},
                    );
                }
            },
        );
    });
    assert_pixels(pixels(&root, "first", density), (0.0, 339.0), "first");
    assert_pixels(pixels(&root, "second", density), (363.0, 338.0), "second");
    assert_pixels(pixels(&root, "third", density), (725.0, 338.0), "third");
}

/// Compose sizes `fillMaxWidth(fraction)` to `(maxWidth * fraction).roundToInt()`.
#[test]
fn a_fraction_of_the_width_rounds_to_a_whole_pixel() {
    let density = 2.625;
    let root = placed(density, Size::new(1080.0 / density, 400.0), || {
        Box(
            tagged(
                Modifier::empty()
                    .fill_max_width_fraction(0.3333)
                    .height(40.0),
                "third",
            ),
            BoxSpec::default(),
            || {},
        );
    });
    assert_pixels(pixels(&root, "third", density), (0.0, 360.0), "third");
}

/// A text block is as tall as its paragraph, rounded up to the next pixel, so
/// the rows below it start on a whole pixel at any density.
#[test]
fn a_text_block_height_rounds_up_to_a_whole_pixel() {
    for density in [2.625, 3.0, 1.5] {
        let root = placed(density, Size::new(400.0, 400.0), || {
            Text(
                "Commodo esse aliquip amet",
                tagged(Modifier::empty(), "text"),
                TextStyle::default(),
            );
        });
        let node = root
            .flatten()
            .into_iter()
            .find(|node| node.label.as_deref() == Some("text"))
            .expect("the text is placed");
        let height = node.layout_bounds.height * density;
        assert!(
            (height - height.round()).abs() < 0.01,
            "at density {density} the text is {height} px tall, not a whole pixel"
        );
    }
}

// A text block is exactly as tall as Android lays its lines out: whole-pixel
// line boxes stacked without the float error of adding them in `dp`, which
// made the Gauntlet's card bodies a pixel taller on a Mate 20 X (#2052).
// Each expected height is AOSP's for Cranpose Test Mono at that density.
#[test]
fn a_text_block_is_as_tall_as_android_lays_its_lines_out() {
    // (density, font size in sp, line height in em, lines, height in pixels)
    for (density, size, em, lines, expected) in [
        (2.625_f32, 10.5_f32, 1.5_f32, 1_usize, 28.0_f32),
        (3.0, 10.5, 1.25, 1, 31.0),
        (3.0, 10.0, 1.25, 3, 106.0),
        (1.5, 12.0, 1.4, 2, 44.0),
        (2.75, 11.5, 1.25, 2, 71.0),
        // Heights a `dp` round trip at these densities lands a hair above.
        (2.625, 8.5, 1.4, 1, 22.0),
        (2.75, 10.5, 1.25, 1, 29.0),
        (1.75, 8.5, 1.4, 3, 57.0),
    ] {
        let root = placed(density, Size::new(400.0, 400.0), move || {
            Text(
                vec!["a"; lines].join("\n"),
                tagged(Modifier::empty(), "text"),
                TextStyle {
                    span_style: SpanStyle {
                        font_size: TextUnit::Sp(size),
                        ..SpanStyle::default()
                    },
                    paragraph_style: ParagraphStyle {
                        line_height: TextUnit::Em(em),
                        ..ParagraphStyle::default()
                    },
                },
            );
        });
        let node = root
            .flatten()
            .into_iter()
            .find(|node| node.label.as_deref() == Some("text"))
            .expect("the text is placed");
        let height = node.layout_bounds.height * density;
        assert!(
            (height - expected).abs() < 0.01,
            "{lines} lines of {size} sp at {em} em on {density}: {height} px, Android lays them out {expected} px tall"
        );
    }
}

fn rect_pixels(root: &PlacedSemanticsNode, label: &str, density: f32) -> (f32, f32, f32, f32) {
    let node = root
        .flatten()
        .into_iter()
        .find(|node| node.label.as_deref() == Some(label))
        .unwrap_or_else(|| panic!("{label} is placed"));
    (
        node.layout_bounds.x * density,
        node.layout_bounds.y * density,
        node.layout_bounds.width * density,
        node.layout_bounds.height * density,
    )
}

#[test]
fn fractional_density_alignment_rtl_offset_and_modifier_layout_match_compose_pixels() {
    const DENSITY: f32 = 1.75;
    let root = placed(DENSITY, Size::new(200.0, 200.0), || {
        Box(Modifier::empty(), BoxSpec::default(), || {
            // Odd pixel difference: 131 px box with 40 px child -> (131 - 40) / 2 = 45.5 -> 46 px.
            Box(
                Modifier::empty().size_points(131.0 / DENSITY, 20.0),
                BoxSpec::new().content_alignment(Alignment::TOP_CENTER),
                || {
                    Box(
                        tagged(
                            Modifier::empty().size_points(40.0 / DENSITY, 10.0),
                            "centered",
                        ),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
            // RTL relative offset: 10 dp rounds to 18 px first, then mirrors to -18 px (40 - 20 - 18 = 2 px).
            ProvideLayoutDirection(LayoutDirection::Rtl, || {
                Box(
                    Modifier::empty().size_points(40.0 / DENSITY, 20.0),
                    BoxSpec::default(),
                    || {
                        Box(
                            tagged(
                                Modifier::empty()
                                    .offset(10.0, 0.0)
                                    .size_points(20.0 / DENSITY, 10.0),
                                "rtl_off",
                            ),
                            BoxSpec::default(),
                            || {},
                        );
                    },
                );
            });
            // Modifier::layout reads `scope.density()`: 6 dp -> 11 px, so 26 dp (46 px) + 2*11 = 68 px.
            Box(
                tagged(
                    Modifier::empty().layout(|scope, measurable, constraints| {
                        let grid = Density::new(scope.density(), 1.0);
                        let pad_x = grid.dp(12.0);
                        let pad_y = grid.dp(6.0);
                        let p = measurable.measure(constraints);
                        LayoutModifierMeasureResult::new(
                            Size::new(p.width() + pad_x * 2.0, p.height() + pad_y * 2.0),
                            pad_x,
                            pad_y,
                        )
                    }),
                    "mod_layout_outer",
                ),
                BoxSpec::default(),
                || {
                    Box(
                        tagged(
                            Modifier::empty().size_points(40.0, 26.0),
                            "mod_layout_inner",
                        ),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
        });
    });

    let centered = rect_pixels(&root, "centered", DENSITY);
    assert!((centered.0 - 46.0).abs() < 0.01, "centered={centered:?}");

    let rtl_off = rect_pixels(&root, "rtl_off", DENSITY);
    assert!((rtl_off.0 - 2.0).abs() < 0.01, "rtl_off={rtl_off:?}");

    let outer = rect_pixels(&root, "mod_layout_outer", DENSITY);
    let inner = rect_pixels(&root, "mod_layout_inner", DENSITY);
    assert!((outer.3 - 68.0).abs() < 0.01, "outer={outer:?}");
    assert!((inner.1 - 11.0).abs() < 0.01, "inner={inner:?}");
}

#[test]
fn fractional_density_flow_layouts_snap_spacing_to_whole_pixels() {
    const DENSITY: f32 = 1.75;
    let root = placed(DENSITY, Size::new(400.0, 400.0), || {
        Box(Modifier::empty(), BoxSpec::default(), || {
            // 5 dp spacing snaps to 9 px at 1.75x (not 8.75 px), so 5 items of 20 px sit at 0, 29, 58, 87, 116.
            FlowRow(
                Modifier::empty().width(200.0),
                FlowSpec::new()
                    .main_axis_spacing(5.0)
                    .cross_axis_spacing(5.0),
                || {
                    for label in ["fr0", "fr1", "fr2", "fr3", "fr4"] {
                        Box(
                            tagged(Modifier::empty().size_points(20.0 / DENSITY, 10.0), label),
                            BoxSpec::default(),
                            || {},
                        );
                    }
                },
            );
            FlowColumn(
                Modifier::empty().height(60.0),
                FlowSpec::new()
                    .main_axis_spacing(5.0)
                    .cross_axis_spacing(5.0),
                || {
                    for label in ["fc0", "fc1", "fc2", "fc3"] {
                        Box(
                            tagged(
                                Modifier::empty().size_points(20.0 / DENSITY, 20.0 / DENSITY),
                                label,
                            ),
                            BoxSpec::default(),
                            || {},
                        );
                    }
                },
            );
        });
    });

    assert_pixels(pixels(&root, "fr4", DENSITY), (116.0, 20.0), "fr4");
    assert_pixels(pixels(&root, "fc3", DENSITY), (29.0, 20.0), "fc3");
}

#[test]
fn fractional_density_lazy_grids_snap_columns_and_padding_to_whole_pixels() {
    const DENSITY: f32 = 1.75;
    let root = placed(DENSITY, Size::new(400.0, 400.0), || {
        Box(Modifier::empty(), BoxSpec::default(), || {
            // LazyVerticalGrid: 535 px with 4 dp padding (7 px each -> 521 px) and 4 dp gap (7 px) -> 169 px x 3.
            let grid_state = rememberLazyGridState();
            LazyVerticalGrid(
                Modifier::empty().size_points(535.0 / DENSITY, 80.0),
                grid_state,
                LazyVerticalGridSpec::new(GridCells::Fixed(3))
                    .spacing(4.0)
                    .content_padding(PaddingValues::all(4.0)),
                |scope| {
                    let labels = ["vg0", "vg1", "vg2"];
                    scope.items(LazyItems::new(labels.len()), move |i| {
                        Box(
                            tagged(Modifier::empty().fill_max_width().height(20.0), labels[i]),
                            BoxSpec::default(),
                            || {},
                        );
                    });
                },
            );
            // LazyVerticalStaggeredGrid: 260 px with 3 dp padding -> (3+3).dp = 11 px -> 249 px, 3 dp gap (5 px) -> 122 px x 2.
            let stag_state = rememberLazyStaggeredGridState();
            LazyVerticalStaggeredGrid(
                Modifier::empty().size_points(260.0 / DENSITY, 80.0),
                stag_state,
                LazyVerticalStaggeredGridSpec::new(GridCells::Fixed(2))
                    .spacing(3.0)
                    .content_padding(PaddingValues::all(3.0)),
                |scope| {
                    let labels = ["sg0", "sg1"];
                    scope.items(LazyItems::new(labels.len()), move |i| {
                        Box(
                            tagged(Modifier::empty().fill_max_width().height(20.0), labels[i]),
                            BoxSpec::default(),
                            || {},
                        );
                    });
                },
            );
        });
    });

    assert_pixels(pixels(&root, "vg0", DENSITY), (7.0, 169.0), "vg0");
    assert_pixels(pixels(&root, "vg1", DENSITY), (183.0, 169.0), "vg1");
    assert_pixels(pixels(&root, "vg2", DENSITY), (359.0, 169.0), "vg2");
    assert_pixels(pixels(&root, "sg0", DENSITY), (5.0, 122.0), "sg0");
    assert_pixels(pixels(&root, "sg1", DENSITY), (132.0, 122.0), "sg1");
}
