// A run joins an older draw of its kind across the draws after that one only
// while it shares no pixel with them. Each scene here holds shapes that must
// not join, for one reason each, beside shapes that do. It draws the same with
// the grouping and without it (`CRANPOSE_ABLATE=grouped_draws`), with the
// depth pre-pass of opaque interiors and without it, on storage buffers and on
// the uniform blocks of WebGL.

use cranpose_render_common::graph::{
    DrawRunNode, LayerNode, PrimitivePhase, ProjectiveTransform, RenderNode,
};
use cranpose_ui_graphics::{
    BlendMode, Brush, Color, CommandRecording, DrawPrimitive, DrawScope, DrawScopeDefault,
    DrawStyle, GraphicsLayer, Path, Point, Rect, RenderEffect, Size, Stroke,
};

use crate::support::{
    self,
    ablated::{Ablated, capture_without, layer, page, pixel, rect, turned_under},
    round_rect_fill,
};

const RED: Color = Color::from_rgb_u8(220, 40, 40);
const GREEN: Color = Color::from_rgb_u8(40, 200, 90);
const BLUE: Color = Color::from_rgb_u8(40, 80, 220);

fn fill(area: Rect, color: Color) -> RenderNode {
    round_rect_fill(area, color, 0.0, None)
}

// What `draw` draws, as one run.
fn run(draw: impl FnOnce(&mut dyn DrawScope)) -> RenderNode {
    let mut recording = CommandRecording::default();
    let mut scope = DrawScopeDefault::new(Size::new(200.0, 200.0), &mut recording);
    draw(&mut scope);
    RenderNode::DrawRun(DrawRunNode::new(
        PrimitivePhase::BeforeChildren,
        scope.into_primitives(),
    ))
}

// A stroke through `points`, `width` pixels wide, with mitred joins.
fn stroke(points: &[[f32; 2]], width: f32) -> RenderNode {
    run(|scope| {
        let mut path = Path::new();
        path.move_to(Point::new(points[0][0], points[0][1]));
        for point in &points[1..] {
            path.line_to(Point::new(point[0], point[1]));
        }
        scope.draw_path(
            &path,
            Brush::solid(BLUE),
            DrawStyle::Stroke(Stroke::new(width)),
        );
    })
}

// `shapes` between a fill and a stroke that lie apart from them and later
// ones of both kinds: those join the draws before, or those of `shapes`.
fn scene(shapes: Vec<RenderNode>) -> LayerNode {
    let mut children = vec![
        fill(rect(0.0, 0.0, 200.0, 200.0), Color::WHITE),
        stroke(&[[4.0, 4.0], [60.0, 4.0]], 2.0),
    ];
    children.extend(shapes);
    children.extend([
        fill(rect(180.0, 180.0, 16.0, 16.0), RED),
        stroke(&[[4.0, 192.0], [60.0, 192.0]], 2.0),
        fill(rect(180.0, 160.0, 16.0, 16.0), RED),
    ]);
    page(children)
}

fn draw(shapes: impl Fn() -> Vec<RenderNode>) -> Vec<Ablated> {
    draw_page(&scene(shapes()))
}

// Draws `page` with the grouping and without it, and checks that they are one
// picture in fewer draws.
fn draw_page(page: &LayerNode) -> Vec<Ablated> {
    let limits = [
        wgpu::Limits::default(),
        wgpu::Limits::downlevel_webgl2_defaults(),
    ];
    let mut frames = Vec::new();
    for limits in limits {
        let pairs = capture_without("grouped_draws", limits, 1.0, page);
        frames.extend(pairs.into_iter().flatten());
    }
    for pair in &frames {
        pair.assert_same_pixels();
        assert!(
            pair.whole.stats.draw_calls < pair.without.stats.draw_calls,
            "the shapes that lie apart join: {} draws, {} without the grouping",
            pair.whole.stats.draw_calls,
            pair.without.stats.draw_calls
        );
    }
    frames
}

// The colour of each frame's pixel at `x` and `y`.
fn colors(frames: &[Ablated], x: usize, y: usize) -> impl Iterator<Item = [u8; 3]> {
    frames
        .iter()
        .map(move |pair| pixel(&pair.whole.pixels, x, y))
}

const GREEN_RGB: [u8; 3] = [40, 200, 90];
const BLUE_RGB: [u8; 3] = [40, 80, 220];

// The stroke ends at 50.4 and the fill starts at 50.5: they share the pixel
// between them, which each covers in part.
#[test]
fn a_fill_that_shares_the_fringe_of_a_stroke_stays_over_it() {
    draw(|| {
        vec![
            stroke(&[[48.2, 40.0], [48.2, 100.0]], 4.4),
            fill(rect(50.5, 40.0, 40.0, 60.0), GREEN),
        ]
    });
}

// The fill covers the tip of the mitre alone, past the corner's point.
#[test]
fn a_fill_over_the_tip_of_a_mitre_stays_over_it() {
    let frames = draw(|| {
        vec![
            stroke(&[[90.0, 60.0], [100.0, 30.0], [110.0, 60.0]], 6.0),
            fill(rect(85.0, 10.0, 30.0, 14.0), GREEN),
        ]
    });
    for color in colors(&frames, 100, 22) {
        assert_eq!(color, GREEN_RGB, "the fill covers the tip");
    }
}

// The stroke reaches the fill once its layer is turned.
#[test]
fn a_fill_over_the_end_of_a_turned_stroke_stays_over_it() {
    let frames = draw(|| {
        vec![
            turned_under(45.0, vec![stroke(&[[30.0, 100.0], [170.0, 100.0]], 6.0)]),
            fill(rect(136.0, 136.0, 16.0, 16.0), GREEN),
        ]
    });
    for color in colors(&frames, 142, 142) {
        assert_eq!(color, GREEN_RGB, "the fill covers the stroke's end");
    }
}

// The turned fill reaches the stroke with a corner.
#[test]
fn a_turned_fill_over_a_stroke_stays_over_it() {
    draw(|| {
        vec![
            stroke(&[[100.0, 40.0], [100.0, 50.0]], 8.0),
            turned_under(45.0, vec![fill(rect(65.0, 65.0, 70.0, 70.0), GREEN)]),
        ]
    });
}

// A shadow colours a stroke that lies within its blur alone.
#[test]
fn a_shadow_that_reaches_a_stroke_with_its_blur_lies_over_it() {
    let shadow = |alpha: f32| {
        move || {
            vec![
                stroke(&[[60.0, 100.0], [140.0, 100.0]], 4.0),
                support::drop_shadow(
                    rect(60.0, 110.0, 80.0, 40.0),
                    Color(0.0, 0.0, 0.0, alpha),
                    16.0,
                ),
                fill(rect(60.0, 110.0, 80.0, 40.0), GREEN),
            ]
        }
    };
    let (shaded, plain) = (draw(shadow(1.0)), draw(shadow(0.0)));
    for (shaded, plain) in colors(&shaded, 100, 100).zip(colors(&plain, 100, 100)) {
        assert!(
            shaded[2] + 8 < plain[2],
            "the shadow darkens the stroke: {shaded:?}, {plain:?} without it"
        );
    }
}

// The first and the last fill add to what the ones before them left.
#[test]
fn fills_that_blend_with_what_lies_behind_them_keep_their_order() {
    let add = |area: Rect, color: Color| {
        support::draw_node(
            DrawPrimitive::Blend {
                primitive: Box::new(DrawPrimitive::Rect {
                    rect: area,
                    brush: Brush::solid(color),
                    stroke: None,
                }),
                blend_mode: BlendMode::Plus,
            },
            None,
        )
    };
    let frames = draw(|| {
        vec![
            add(rect(40.0, 40.0, 60.0, 60.0), RED),
            fill(rect(70.0, 70.0, 60.0, 60.0), GREEN),
            add(rect(90.0, 90.0, 60.0, 60.0), BLUE),
        ]
    });
    for color in colors(&frames, 80, 80) {
        assert_eq!(color, GREEN_RGB, "the fill hides the red one");
    }
    for color in colors(&frames, 110, 110) {
        assert_eq!(color, [80, 255, 255], "the blue one adds to the green");
    }
}

// Two layers that fade as wholes, whose surfaces lie side by side in one
// target. The stroke of each may colour a pixel past its surface, so it draws
// under a scissor, which keeps no shape of the other surface.
#[test]
fn a_stroke_scissored_to_its_surface_cuts_no_shape_of_another() {
    let faded = |x: f32, color: Color| {
        RenderNode::Layer(Box::new(crate::shared_test_support::layer_node(
            rect(0.0, 0.0, 1200.0, 40.0),
            ProjectiveTransform::translation(x, 60.0),
            GraphicsLayer {
                alpha: 0.5,
                ..GraphicsLayer::default()
            },
            vec![
                fill(rect(0.0, 0.0, 1200.0, 40.0), color),
                fill(rect(600.0, 20.0, 10.0, 10.0), Color::WHITE),
                stroke(&[[0.0, 8.0], [1200.0, 8.0]], 4.0),
            ],
        )))
    };
    let frames = draw(|| vec![faded(170.0, RED), faded(-1170.0, GREEN)]);
    for (x, faded) in [(185, [238, 148, 148]), (15, [148, 228, 173])] {
        for color in colors(&frames, x, 95) {
            let off = std::iter::zip(color, faded).map(|(shown, meant)| shown.abs_diff(meant));
            assert!(off.max() <= Some(1), "at {x}: {color:?} for {faded:?}");
        }
    }
    for x in [35, 100, 165] {
        for color in colors(&frames, x, 95) {
            assert_eq!(color, [255; 3], "nothing shows past the layers, at {x}");
        }
    }
}

// The panel blurs the shapes before it and none of those after it.
#[test]
fn a_panel_that_reads_what_lies_behind_it_ends_the_search() {
    let frames = draw(|| {
        vec![
            fill(rect(40.0, 40.0, 60.0, 60.0), RED),
            layer(
                GraphicsLayer {
                    backdrop_effect: Some(RenderEffect::blur(8.0)),
                    clip: true,
                    ..GraphicsLayer::default()
                },
                ProjectiveTransform::translation(60.0, 0.0),
                Vec::new(),
            ),
            fill(rect(120.0, 40.0, 40.0, 40.0), GREEN),
            stroke(&[[100.0, 20.0], [100.0, 140.0]], 4.0),
        ]
    });
    for color in colors(&frames, 122, 60) {
        assert_eq!(color, GREEN_RGB, "the fill after the panel is sharp");
    }
}

// The clip of each layer cuts its fill, which reaches past it.
#[test]
fn fills_under_two_clips_keep_each_its_own() {
    let clipped = |x: f32| {
        RenderNode::Layer(Box::new(crate::shared_test_support::layer_node(
            rect(0.0, 0.0, 30.0, 60.0),
            ProjectiveTransform::translation(x, 60.0),
            GraphicsLayer {
                clip: true,
                ..GraphicsLayer::default()
            },
            vec![round_rect_fill(
                rect(-10.0, 0.0, 60.0, 60.0),
                GREEN,
                8.0,
                None,
            )],
        )))
    };
    let frames = draw(|| {
        vec![
            clipped(20.0),
            stroke(&[[20.0, 140.0], [180.0, 140.0]], 4.0),
            clipped(110.0),
        ]
    });
    for (x, shown) in [
        (16, false),
        (30, true),
        (60, false),
        (104, false),
        (120, true),
        (150, false),
    ] {
        for color in colors(&frames, x, 90) {
            assert_eq!(color == GREEN_RGB, shown, "at {x}: {color:?}");
        }
    }
    for color in colors(&frames, 90, 140) {
        assert_eq!(color, BLUE_RGB, "no clip cuts the stroke");
    }
}

// The second fill joins the first across the stroke. The second shadow, which
// draws ahead of all three, lies under it all the same.
#[test]
fn a_fill_that_joins_an_older_draw_covers_the_shadow_before_it() {
    let shaded = |x: f32| {
        RenderNode::Layer(Box::new(crate::shared_test_support::layer_node(
            rect(0.0, 0.0, 50.0, 50.0),
            ProjectiveTransform::translation(x, 60.0),
            GraphicsLayer {
                shadow_elevation: 8.0,
                ambient_shadow_color: Color::BLACK,
                spot_shadow_color: Color::BLACK,
                ..GraphicsLayer::default()
            },
            vec![fill(rect(0.0, 0.0, 50.0, 50.0), GREEN)],
        )))
    };
    let mut shapes = vec![fill(rect(4.0, 4.0, 16.0, 16.0), BLUE)];
    shapes.push(shaded(20.0));
    shapes.push(stroke(&[[4.0, 180.0], [160.0, 180.0]], 4.0));
    shapes.push(shaded(120.0));
    let frames = draw_page(&page(shapes));
    for x in [45, 145] {
        for color in colors(&frames, x, 85) {
            assert_eq!(color, GREEN_RGB, "the fill covers the shadow, at {x}");
        }
    }
}

// The last fill of the run lies over the red one, which adds to what lies
// behind it, so it does not join the first.
#[test]
fn the_shapes_of_one_run_keep_their_order() {
    let frames = draw(|| {
        vec![run(|scope| {
            scope.draw_rect_at(rect(40.0, 60.0, 40.0, 40.0), Brush::solid(GREEN));
            scope.draw_rect_at_blend(
                rect(30.0, 75.0, 140.0, 10.0),
                Brush::solid(RED),
                BlendMode::Plus,
            );
            scope.draw_rect_at(rect(120.0, 60.0, 40.0, 40.0), Brush::solid(GREEN));
        })]
    });
    for color in colors(&frames, 140, 80) {
        assert_eq!(color, GREEN_RGB, "the last fill covers the red one");
    }
    for color in colors(&frames, 60, 80) {
        assert_eq!(color, [255, 240, 130], "the red one adds to the green");
    }
}

// Two layers that fade as wholes, each drawn in a surface of its own, whose
// shapes reach past it.
#[test]
fn the_shapes_of_two_surfaces_stay_in_their_own() {
    let faded = |x: f32| {
        RenderNode::Layer(Box::new(LayerNode {
            transform_to_parent: ProjectiveTransform::translation(x, 60.0),
            ..crate::shared_test_support::layer_node(
                rect(0.0, 0.0, 40.0, 40.0),
                ProjectiveTransform::translation(x, 60.0),
                GraphicsLayer {
                    alpha: 0.5,
                    clip: true,
                    ..GraphicsLayer::default()
                },
                vec![
                    fill(rect(-20.0, 0.0, 80.0, 40.0), RED),
                    stroke(&[[-20.0, 20.0], [60.0, 20.0]], 4.0),
                    fill(rect(10.0, 10.0, 20.0, 20.0), GREEN),
                ],
            )
        }))
    };
    let frames = draw(|| vec![faded(30.0), faded(75.0)]);
    for x in [28, 72, 118] {
        for color in colors(&frames, x, 80) {
            assert_eq!(color, [255; 3], "nothing shows past the layers, at {x}");
        }
    }
}

// The layer covers the stroke before it; the fill after it covers both.
#[test]
fn a_fill_over_a_layer_drawn_apart_stays_over_it() {
    let frames = draw(|| {
        vec![
            stroke(&[[20.0, 100.0], [180.0, 100.0]], 8.0),
            layer(
                GraphicsLayer {
                    alpha: 0.5,
                    ..GraphicsLayer::default()
                },
                ProjectiveTransform::identity(),
                vec![
                    fill(rect(60.0, 60.0, 80.0, 80.0), RED),
                    fill(rect(70.0, 70.0, 60.0, 60.0), BLUE),
                ],
            ),
            fill(rect(80.0, 60.0, 40.0, 30.0), GREEN),
            stroke(&[[60.0, 130.0], [140.0, 130.0]], 4.0),
        ]
    });
    for color in colors(&frames, 100, 80) {
        assert_eq!(color, GREEN_RGB, "the fill covers the layer");
    }
    for color in colors(&frames, 100, 130) {
        assert_eq!(color, BLUE_RGB, "the stroke covers the layer");
    }
}

// A label waits for the shapes after it, to draw with the labels after them.
#[test]
fn a_fill_over_a_label_stays_over_it() {
    let label = || support::text_node(1, "label", rect(60.0, 60.0, 80.0, 24.0), 20.0);
    let frames = draw(|| {
        vec![
            round_rect_fill(rect(50.0, 50.0, 100.0, 40.0), BLUE, 8.0, None),
            label(),
            fill(rect(90.0, 50.0, 60.0, 40.0), GREEN),
        ]
    });
    for x in 92..148 {
        for color in colors(&frames, x, 74) {
            assert_eq!(color, GREEN_RGB, "the fill covers the label at {x}");
        }
    }
}

// Later fills move ahead of the rounded one, whose place in the chunk moves
// with them. The label still draws over it.
#[test]
fn a_label_stays_over_a_fill_that_later_fills_move() {
    let label = || support::text_node(1, "label", rect(60.0, 60.0, 80.0, 24.0), 20.0);
    let shapes = |label: Option<RenderNode>| {
        let mut shapes = vec![round_rect_fill(
            rect(50.0, 50.0, 100.0, 40.0),
            BLUE,
            8.0,
            None,
        )];
        shapes.extend(label);
        shapes.extend(
            (0..6).map(|index| fill(rect(4.0 + index as f32 * 24.0, 120.0, 16.0, 16.0), GREEN)),
        );
        shapes
    };
    let labelled = draw(|| shapes(Some(label())));
    let plain = draw(|| shapes(None));
    for (labelled, plain) in labelled.iter().zip(&plain) {
        let ink = support::differing_pixels(200, &labelled.whole.pixels, &plain.whole.pixels);
        assert!(ink.len() > 100, "the label shows: {} pixels", ink.len());
    }
}

// A run of many shapes keeps tables of its own and draws between the chunk's
// draws.
#[test]
fn a_fill_over_a_stored_run_stays_over_it() {
    let frames = draw(|| {
        vec![
            stroke(&[[20.0, 100.0], [180.0, 100.0]], 8.0),
            RenderNode::Layer(Box::new(support::stored_run_graph(200, 200, &[RED; 160]))),
            fill(rect(40.0, 40.0, 40.0, 40.0), GREEN),
            stroke(&[[20.0, 150.0], [180.0, 150.0]], 8.0),
        ]
    });
    for color in colors(&frames, 50, 52) {
        assert_eq!(color, GREEN_RGB, "the fill covers the run");
    }
}

// More shapes than the search keeps, each fill over a part of the stroke
// before it.
#[test]
fn a_page_of_more_shapes_than_the_search_keeps_draws_the_same() {
    draw(|| {
        (0..100)
            .flat_map(|index| {
                let (x, y) = ((index % 10) as f32 * 17.0, (index / 10) as f32 * 14.0);
                let area = rect(x + 14.0, y + 14.0, 8.0, 8.0);
                [
                    stroke(&[[x + 10.0, y + 16.5], [x + 20.0, y + 16.5]], 3.0),
                    round_rect_fill(area, GREEN, 0.0, None),
                    round_rect_fill(area, Color(0.8, 0.1, 0.1, 0.4), 3.0, None),
                ]
            })
            .collect()
    });
}

// Each of the nested boxes covers the stroke of the one before, so no fill
// joins another and the search rests. The cards after them still draw their
// fills in one draw and their strokes in another.
#[test]
fn cards_after_nested_boxes_draw_kind_by_kind() {
    let crossed = |area: Rect| {
        let middle = area.y + area.height / 2.0;
        [
            round_rect_fill(area, GREEN, 4.0, None),
            stroke(&[[area.x, middle], [area.x + area.width, middle]], 2.0),
        ]
    };
    let frames = draw(|| {
        let nested = (0..20).map(|level| {
            let inset = 4.0 * level as f32;
            rect(
                10.0 + inset,
                10.0 + inset,
                170.0 - 2.0 * inset,
                170.0 - 2.0 * inset,
            )
        });
        let cards = (0..32).map(|index| {
            rect(
                20.0 + (index % 8) as f32 * 18.0,
                20.0 + (index / 8) as f32 * 18.0,
                12.0,
                12.0,
            )
        });
        nested.chain(cards).flat_map(crossed).collect()
    });
    for pair in &frames {
        assert!(
            pair.whole.stats.draw_calls + 40 < pair.without.stats.draw_calls,
            "the cards take few draws: {} of {}",
            pair.whole.stats.draw_calls,
            pair.without.stats.draw_calls
        );
    }
}

// The badge of a card lies over its stroke, so the badges take a draw after
// the strokes. The fill of the next card, which comes right after a badge,
// joins the fills all the same: its stroke could not leave it behind.
#[test]
fn cards_with_a_badge_over_their_stroke_draw_in_three_draws() {
    let frames = draw(|| {
        (0..16)
            .map(|index| {
                RenderNode::Layer(Box::new(crate::shared_test_support::layer_node(
                    rect(0.0, 0.0, 36.0, 36.0),
                    ProjectiveTransform::translation(
                        10.0 + (index % 4) as f32 * 45.0,
                        10.0 + (index / 4) as f32 * 45.0,
                    ),
                    GraphicsLayer::default(),
                    vec![
                        fill(rect(0.0, 0.0, 36.0, 36.0), RED),
                        stroke(&[[0.0, 18.0], [36.0, 18.0]], 4.0),
                        fill(rect(12.0, 12.0, 12.0, 12.0), GREEN),
                    ],
                )))
            })
            .collect()
    });
    for pair in &frames {
        assert!(
            pair.whole.stats.draw_calls + 28 < pair.without.stats.draw_calls,
            "the cards take few draws: {} of {}",
            pair.whole.stats.draw_calls,
            pair.without.stats.draw_calls
        );
    }
    for color in colors(&frames, 28, 28) {
        assert_eq!(color, GREEN_RGB, "the badge covers the stroke");
    }
}
