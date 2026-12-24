use cranpose_core::NodeId;
use cranpose_render_common::{
    graph::{
        LayerNode, PrimitiveEntry, PrimitiveNode, PrimitivePhase, ProjectiveTransform, RenderNode,
        TextPrimitiveNode,
    },
    image_compare::image_difference_stats,
};
use cranpose_render_wgpu::CapturedFrame;
use cranpose_ui::{
    TextLayoutOptions,
    text::{SpanStyle, TextStyle, TextUnit},
};
use cranpose_ui_graphics::{
    BlendMode, Brush, Color, CompositingStrategy, DrawPrimitive, GraphicsLayer, ImageBitmap,
    ImageSampling, RUNTIME_SHADER_PRELUDE_WGSL, Rect, RenderEffect, RuntimeShader, ShadowPrimitive,
};
use support::{distinct_colors, region_pixels, solid_rect};

use crate::{
    shared_test_support, support,
    support::glass_scene::{FRAME_HEIGHT, FRAME_WIDTH, GLASS},
};

const ICON_SIZE: u32 = 32;

fn passthrough_wgsl() -> String {
    format!(
        "{}\n{}",
        RUNTIME_SHADER_PRELUDE_WGSL,
        r"@fragment
fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {
    let texel = vec2<i32>(input.uv * vec2<f32>(textureDimensions(input_texture)));
    return textureLoad(input_texture, texel, 0);
}
"
    )
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn checker_icon() -> ImageBitmap {
    let mut pixels = vec![0u8; (ICON_SIZE * ICON_SIZE * 4) as usize];
    for y in 0..ICON_SIZE {
        for x in 0..ICON_SIZE {
            let light = (x / 4 + y / 4) % 2 == 0;
            let rgba = if light {
                [240, 220, 90, 255]
            } else {
                [40, 90, 160, 255]
            };
            let index = ((y * ICON_SIZE + x) * 4) as usize;
            pixels[index..index + 4].copy_from_slice(&rgba);
        }
    }
    ImageBitmap::from_rgba8(ICON_SIZE, ICON_SIZE, pixels).expect("valid icon")
}

/// A text across the glass's left edge, an image across its top edge and an
/// isolated child across its right edge: each is drawn partly inside the
/// capture and would be dropped by a cull that judges by the wrong rect.
fn straddling_page() -> Vec<RenderNode> {
    let text_style = TextStyle::from_span_style(SpanStyle {
        color: Some(Color::WHITE),
        font_size: TextUnit::Sp(18.0),
        ..Default::default()
    });
    vec![
        solid_rect(
            rect(0.0, 0.0, FRAME_WIDTH as f32, FRAME_HEIGHT as f32),
            Color::from_rgb_u8(24, 28, 40),
        ),
        RenderNode::Primitive(PrimitiveEntry {
            phase: PrimitivePhase::BeforeChildren,
            node: PrimitiveNode::Text(Box::new(support::with_layout(TextPrimitiveNode::new(
                cranpose_render_common::graph::TextPrimitiveSpec {
                    node_id: NodeId(7),
                    rect: rect(GLASS.x - 40.0, GLASS.y + 20.0, 90.0, 24.0),
                    render_text: cranpose_ui::text::shared_plain_render_string("Straddle"),
                    text_style: cranpose_ui::text::SharedTextStyle::new(text_style),
                    font_size: 18.0,
                    overflow: TextLayoutOptions::default().overflow,
                    clip: None,
                    paint: Default::default(),
                    layout: Default::default(),
                },
            )))),
        }),
        support::draw_node(
            DrawPrimitive::Image {
                rect: rect(
                    GLASS.x + 20.0,
                    GLASS.y - 16.0,
                    ICON_SIZE as f32,
                    ICON_SIZE as f32,
                ),
                image: checker_icon(),
                alpha: 1.0,
                color_filter: None,
                sampling: ImageSampling::Nearest,
                src_rect: None,
            },
            None,
        ),
        RenderNode::Layer(Box::new(shared_test_support::layer_node(
            rect(0.0, 0.0, 40.0, 40.0),
            ProjectiveTransform::translation(GLASS.x + GLASS.width - 20.0, GLASS.y + 12.0),
            GraphicsLayer {
                alpha: 0.8,
                ..GraphicsLayer::default()
            },
            vec![solid_rect(
                rect(0.0, 0.0, 40.0, 40.0),
                Color::from_rgb_u8(250, 120, 40),
            )],
        ))),
    ]
}

fn passthrough_glass() -> RenderNode {
    passthrough_glass_at(GLASS)
}

fn page(with_glass: bool) -> LayerNode {
    let mut children = straddling_page();
    if with_glass {
        children.push(passthrough_glass());
    }
    support::page_graph(FRAME_WIDTH, FRAME_HEIGHT, children)
}

fn capture(renderer: &mut support::LockedRenderer, graph: &LayerNode) -> CapturedFrame {
    support::capture_graph(renderer, graph, FRAME_WIDTH, FRAME_HEIGHT)
}

#[test]
fn draw_batches_keep_images_blend_changes_and_composites_in_order() {
    let mut renderer = support::headless_renderer().expect("headless WGPU init failed");
    for color in [[0, 255, 0, 255], [255, 0, 255, 255], [0, 255, 0, 255]] {
        let image = |x, width, rgba: [u8; 4], blend_mode| {
            support::draw_node(
                DrawPrimitive::Blend {
                    primitive: Box::new(DrawPrimitive::Image {
                        rect: rect(x, 0.0, width, FRAME_HEIGHT as f32),
                        image: ImageBitmap::from_rgba8(1, 1, rgba.to_vec()).unwrap(),
                        alpha: 1.0,
                        color_filter: None,
                        sampling: ImageSampling::Nearest,
                        src_rect: None,
                    }),
                    blend_mode,
                },
                None,
            )
        };
        let children = vec![
            solid_rect(rect(0.0, 0.0, 240.0, 120.0), Color::RED),
            image(40.0, 200.0, color, BlendMode::SrcOver),
            image(80.0, 160.0, [0, 0, 255, 255], BlendMode::SrcOver),
            image(120.0, 120.0, [255; 4], BlendMode::DstOut),
            solid_rect(rect(160.0, 0.0, 80.0, 120.0), Color(1.0, 1.0, 0.0, 1.0)),
            RenderNode::Layer(Box::new(shared_test_support::layer_node(
                rect(0.0, 0.0, 20.0, 120.0),
                ProjectiveTransform::identity(),
                GraphicsLayer {
                    compositing_strategy: CompositingStrategy::Offscreen,
                    ..GraphicsLayer::default()
                },
                vec![solid_rect(
                    rect(0.0, 0.0, 20.0, 120.0),
                    Color(0.0, 1.0, 1.0, 1.0),
                )],
            ))),
            image(0.0, 10.0, [255, 255, 255, 255], BlendMode::SrcOver),
        ];
        let frame = capture(
            &mut renderer,
            &support::page_graph(FRAME_WIDTH, FRAME_HEIGHT, children),
        );
        for (x, expected) in [
            (5, [255; 4]),
            (15, [0, 255, 255, 255]),
            (30, [255, 0, 0, 255]),
            (60, color),
            (100, [0, 0, 255, 255]),
            (140, [0, 0, 0, 0]),
            (200, [255, 255, 0, 255]),
        ] {
            let offset = ((60 * FRAME_WIDTH + x) * 4) as usize;
            assert_eq!(
                &frame.pixels[offset..offset + 4],
                &expected,
                "draw order at x={x}"
            );
        }
    }
}

#[test]
fn a_capture_holds_every_text_image_and_composite_that_reaches_into_it() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let without = capture(&mut renderer, &page(false));
    let with = capture(&mut renderer, &page(true));
    let inside = rect(
        GLASS.x + 2.0,
        GLASS.y + 2.0,
        GLASS.width - 4.0,
        GLASS.height - 4.0,
    );
    let expected = region_pixels(&without, inside);
    assert!(
        distinct_colors(&expected) > 8,
        "the page under the glass must carry the text, the icon and the child"
    );
    let stats = image_difference_stats(
        &expected,
        &region_pixels(&with, inside),
        inside.width as u32,
        inside.height as u32,
        1,
    );
    assert_eq!(
        stats.differing_pixels, 0,
        "a pass-through glass must show exactly the page beneath it: differing_pixels={} \
         max_diff={} first={:?}",
        stats.differing_pixels, stats.max_difference, stats.first_difference
    );
}

const SECOND_GLASS: Rect = Rect {
    x: 8.0,
    y: 60.0,
    width: 60.0,
    height: 50.0,
};

fn passthrough_glass_at(bounds: Rect) -> RenderNode {
    RenderNode::Layer(Box::new(shared_test_support::layer_node(
        rect(0.0, 0.0, bounds.width, bounds.height),
        ProjectiveTransform::translation(bounds.x, bounds.y),
        GraphicsLayer {
            backdrop_effect: Some(RenderEffect::runtime_shader(RuntimeShader::new(
                &passthrough_wgsl(),
            ))),
            clip: true,
            ..GraphicsLayer::default()
        },
        Vec::new(),
    )))
}

/// Two glasses that do not overlap share one stage; a stripe drawn between
/// them in z reaches under the later one and must show through it.
fn staged_page(with_glasses: bool) -> LayerNode {
    let mut children = vec![solid_rect(
        rect(0.0, 0.0, FRAME_WIDTH as f32, FRAME_HEIGHT as f32),
        Color::from_rgb_u8(24, 28, 40),
    )];
    if with_glasses {
        children.push(passthrough_glass_at(SECOND_GLASS));
    }
    children.push(solid_rect(
        rect(0.0, SECOND_GLASS.y + 10.0, FRAME_WIDTH as f32, 12.0),
        Color::from_rgb_u8(250, 200, 40),
    ));
    if with_glasses {
        children.push(passthrough_glass_at(GLASS));
    }
    children.push(solid_rect(
        rect(0.0, GLASS.y + 30.0, FRAME_WIDTH as f32, 8.0),
        Color::from_rgb_u8(40, 220, 120),
    ));
    support::page_graph(FRAME_WIDTH, FRAME_HEIGHT, children)
}

#[test]
fn batched_shader_fragment_positions_match_the_parent_target() {
    let mut renderer = support::headless_renderer().expect("headless WGPU init failed");
    let mut shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}\n\
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{\n\
             return vec4<f32>(input.position.x / {FRAME_WIDTH}.0, input.position.y / {FRAME_HEIGHT}.0, 0.0, 1.0);\n\
         }}",
    ));
    shader.set_batched_source(true);
    let layer = shared_test_support::layer_node(
        rect(0.0, 0.0, GLASS.width, GLASS.height),
        ProjectiveTransform::translation(GLASS.x, GLASS.y),
        GraphicsLayer {
            backdrop_effect: Some(RenderEffect::runtime_shader(shader)),
            ..GraphicsLayer::default()
        },
        Vec::new(),
    );
    let frame = capture(
        &mut renderer,
        &support::page_graph(
            FRAME_WIDTH,
            FRAME_HEIGHT,
            vec![
                solid_rect(
                    rect(0.0, 0.0, FRAME_WIDTH as f32, FRAME_HEIGHT as f32),
                    Color::BLACK,
                ),
                RenderNode::Layer(Box::new(layer)),
            ],
        ),
    );
    for (x, y) in [(90, 40), (120, 60), (160, 80)] {
        let expected = [
            (((x as f32 + 0.5) / FRAME_WIDTH as f32) * 255.0).round() as u8,
            (((y as f32 + 0.5) / FRAME_HEIGHT as f32) * 255.0).round() as u8,
            0,
            255,
        ];
        let actual = region_pixels(&frame, rect(x as f32, y as f32, 1.0, 1.0));
        assert!(
            actual
                .iter()
                .zip(expected)
                .all(|(actual, expected)| actual.abs_diff(expected) <= 1),
            "fragment position at ({x}, {y}) must remain relative to the parent target: expected {expected:?}, actual {actual:?}",
        );
    }
}

#[test]
fn overlapping_capture_stages_preserve_translucent_draw_order() {
    let mut renderer = support::headless_renderer().expect("headless WGPU init failed");
    let bounds = [GLASS, SECOND_GLASS, rect(40.0, 35.0, 150.0, 65.0)];
    for (order, isolated) in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ]
    .into_iter()
    .flat_map(|order| [false, true].map(|isolated| (order, isolated)))
    {
        let scene = |with_glasses| {
            let mut children = straddling_page();
            for (position, index) in order.into_iter().enumerate() {
                if with_glasses {
                    children.push(tint_glass_at(bounds[index]));
                } else {
                    children.push(solid_rect(bounds[index], Color(1.0, 0.0, 0.0, 0.5)));
                }
                let bounds = rect(35.0 + position as f32 * 20.0, 15.0, 135.0, 90.0);
                let color = [
                    Color(1.0, 0.0, 0.0, 0.4),
                    Color(0.0, 1.0, 0.0, 0.5),
                    Color(0.0, 0.0, 1.0, 0.6),
                ][index];
                children.push(if isolated {
                    RenderNode::Layer(Box::new(shared_test_support::layer_node(
                        rect(0.0, 0.0, bounds.width, bounds.height),
                        ProjectiveTransform::translation(bounds.x, bounds.y),
                        GraphicsLayer {
                            compositing_strategy: CompositingStrategy::Offscreen,
                            ..GraphicsLayer::default()
                        },
                        vec![solid_rect(
                            rect(0.0, 0.0, bounds.width, bounds.height),
                            color,
                        )],
                    )))
                } else {
                    solid_rect(bounds, color)
                });
            }
            support::page_graph(FRAME_WIDTH, FRAME_HEIGHT, children)
        };
        let expected = capture(&mut renderer, &scene(false));
        let actual = capture(&mut renderer, &scene(true));
        assert!(renderer.last_frame_stats().unwrap().stages >= 2);
        assert_eq!(renderer.device_error_count_for_tests(), 0);
        // Hardware alpha blending vs fragment-shader tint can round each RGB
        // channel by 1 LSB on 8-bit UNORM targets (e.g. [191, 95, 31] vs
        // [191, 96, 32]); check every channel independently within 1 LSB.
        support::assert_bytes_within(
            &format!(
                "tinted captures must match direct alpha blending for every translucent draw in \
                 order {order:?}, isolated={isolated}"
            ),
            FRAME_WIDTH,
            &expected.pixels,
            &actual.pixels,
            1,
        );
    }
}

#[test]
fn a_later_glass_of_a_stage_shows_what_was_drawn_after_the_earlier_glass() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let without = capture(&mut renderer, &staged_page(false));
    let with = capture(&mut renderer, &staged_page(true));
    for (label, glass) in [("first", SECOND_GLASS), ("second", GLASS)] {
        let inside = rect(
            glass.x + 2.0,
            glass.y + 2.0,
            glass.width - 4.0,
            glass.height - 4.0,
        );
        let expected = region_pixels(&without, inside);
        let stats = image_difference_stats(
            &expected,
            &region_pixels(&with, inside),
            inside.width as u32,
            inside.height as u32,
            1,
        );
        assert_eq!(
            stats.differing_pixels, 0,
            "the {label} glass must show the page beneath it, stripe included: \
             differing_pixels={} first={:?}",
            stats.differing_pixels, stats.first_difference
        );
    }
}

/// The stripes of `staged_page` drawn before any glass, so every capture
/// finds them on the page, plus a vertical stripe through each glass so a
/// capture shifted along either axis reads differently.
fn glazed_page(with_glasses: bool) -> LayerNode {
    let mut children = vec![
        solid_rect(
            rect(0.0, 0.0, FRAME_WIDTH as f32, FRAME_HEIGHT as f32),
            Color::from_rgb_u8(24, 28, 40),
        ),
        solid_rect(
            rect(0.0, SECOND_GLASS.y + 10.0, FRAME_WIDTH as f32, 12.0),
            Color::from_rgb_u8(250, 200, 40),
        ),
        solid_rect(
            rect(0.0, GLASS.y + 30.0, FRAME_WIDTH as f32, 8.0),
            Color::from_rgb_u8(40, 220, 120),
        ),
        solid_rect(
            rect(SECOND_GLASS.x + 12.0, 0.0, 6.0, FRAME_HEIGHT as f32),
            Color::from_rgb_u8(230, 60, 90),
        ),
        solid_rect(
            rect(GLASS.x + 40.0, 0.0, 6.0, FRAME_HEIGHT as f32),
            Color::from_rgb_u8(90, 140, 240),
        ),
    ];
    if with_glasses {
        children.push(passthrough_glass_at(SECOND_GLASS));
        children.push(passthrough_glass_at(GLASS));
    }
    support::page_graph(FRAME_WIDTH, FRAME_HEIGHT, children)
}

#[test]
fn a_capture_adds_no_shape_fill_of_its_own() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let fill = |renderer: &mut support::LockedRenderer, graph: LayerNode| {
        capture(renderer, &graph);
        renderer
            .last_frame_stats()
            .expect("frame stats")
            .shape_fill_pixels
    };
    let plain = fill(&mut renderer, glazed_page(false));
    let glazed = fill(&mut renderer, glazed_page(true));
    assert_eq!(
        glazed, plain,
        "a capture reads the page's pixels; it never draws the page's shapes again"
    );
}

#[test]
fn a_glass_is_shaded_once_over_its_visible_pixels() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    capture(&mut renderer, &staged_page(true));
    let shaded = renderer
        .last_frame_stats()
        .expect("frame stats")
        .shader_pixels;
    let visible = (GLASS.width * GLASS.height + SECOND_GLASS.width * SECOND_GLASS.height) as u64;
    assert_eq!(
        shaded, visible,
        "two pass-through glasses shade exactly their visible pixels once"
    );
}

fn passes_and_copies(renderer: &mut support::LockedRenderer, graph: LayerNode) -> (u32, u32) {
    capture(renderer, &graph);
    let stats = renderer.last_frame_stats().expect("frame stats");
    (stats.pass_count, stats.copy_count)
}

#[test]
fn a_capture_of_the_page_is_a_copy_that_records_no_pass() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let plain = capture(&mut renderer, &glazed_page(false));
    let (plain_passes, plain_copies) = passes_and_copies(&mut renderer, glazed_page(false));
    let glazed = capture(&mut renderer, &glazed_page(true));
    let (glazed_passes, glazed_copies) = passes_and_copies(&mut renderer, glazed_page(true));
    assert_eq!(plain_copies, 0, "a page without captures copies nothing");
    assert_eq!(
        glazed_copies, 2,
        "each glass over the finished page reads it through one copy"
    );
    assert_eq!(
        glazed_passes,
        plain_passes + 1,
        "captures with nothing to fix up add only the stratum that draws the glasses"
    );
    for glass in [SECOND_GLASS, GLASS] {
        support::assert_same_bytes(
            "a copied capture shows the page's texels",
            glass.width as u32,
            &region_pixels(&plain, glass),
            &region_pixels(&glazed, glass),
        );
    }
}

#[test]
fn a_fix_up_draws_with_its_page_region_in_one_pass() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let (plain_passes, _) = passes_and_copies(&mut renderer, staged_page(false));
    let (staged_passes, staged_copies) = passes_and_copies(&mut renderer, staged_page(true));
    assert_eq!(
        staged_copies, 1,
        "the glass with nothing to fix up copies the page; the other reads it in its fix-up pass"
    );
    assert_eq!(
        staged_passes,
        plain_passes + 2,
        "the stripe under the later glass is drawn with its page region in one pass, \
         and the glasses draw in one more stratum"
    );
}

fn tint_wgsl() -> String {
    format!(
        "{}\n{}",
        RUNTIME_SHADER_PRELUDE_WGSL,
        r"@fragment
fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {
    let source = textureSample(input_texture, input_sampler, input.uv);
    return vec4<f32>(source.rgb * 0.5 + vec3<f32>(0.5, 0.0, 0.0), 1.0);
}
"
    )
}

/// A glass at `bounds` that halves what it reads and adds red, so what is
/// drawn over it and what it reads are told apart by the red channel.
fn tint_glass_at(bounds: Rect) -> RenderNode {
    RenderNode::Layer(Box::new(shared_test_support::layer_node(
        rect(0.0, 0.0, bounds.width, bounds.height),
        ProjectiveTransform::translation(bounds.x, bounds.y),
        GraphicsLayer {
            backdrop_effect: Some(RenderEffect::runtime_shader(RuntimeShader::new(
                &tint_wgsl(),
            ))),
            ..GraphicsLayer::default()
        },
        Vec::new(),
    )))
}

fn drop_shadow(shape: Rect, alpha: f32, blur_radius: f32) -> RenderNode {
    support::draw_node(
        DrawPrimitive::Shadow(ShadowPrimitive::Drop {
            shape: Box::new(DrawPrimitive::Rect {
                rect: shape,
                brush: Brush::solid(Color(0.0, 0.0, 0.0, alpha)),
                stroke: None,
            }),
            cutout: None,
            blur_radius,
            blend_mode: BlendMode::SrcOver,
        }),
        None,
    )
}

/// A blurred shadow drawn in z between two glasses of one stage, lying under
/// the later glass and clear of the earlier one.
fn shadowed_stage_page(with_glasses: bool) -> LayerNode {
    let mut children = vec![solid_rect(
        rect(0.0, 0.0, FRAME_WIDTH as f32, FRAME_HEIGHT as f32),
        Color::from_rgb_u8(200, 200, 210),
    )];
    if with_glasses {
        children.push(passthrough_glass_at(SECOND_GLASS));
    }
    children.push(drop_shadow(
        rect(GLASS.x + 20.0, GLASS.y + 10.0, 50.0, 30.0),
        0.8,
        5.0,
    ));
    if with_glasses {
        children.push(passthrough_glass_at(GLASS));
    }
    support::page_graph(FRAME_WIDTH, FRAME_HEIGHT, children)
}

#[test]
fn a_shadow_below_a_later_glass_of_the_stage_is_on_the_page_before_that_glass_copies() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let plain = capture(&mut renderer, &shadowed_stage_page(false));
    let glazed = capture(&mut renderer, &shadowed_stage_page(true));
    let stats = renderer.last_frame_stats().expect("frame stats");
    assert_eq!(stats.copy_count, 2, "both glasses copy the page");
    assert_eq!(
        stats.capture_fixup_passes, 0,
        "the shadow under the later glass is drawn into the page before that glass copies, \
         never replayed into its capture"
    );
    let inside = rect(
        GLASS.x + 2.0,
        GLASS.y + 2.0,
        GLASS.width - 4.0,
        GLASS.height - 4.0,
    );
    assert!(
        distinct_colors(&region_pixels(&plain, inside)) > 4,
        "the shadow must fall inside the later glass"
    );
    support::assert_same_bytes(
        "a pass-through glass over its shadow shows the page beneath it",
        inside.width as u32,
        &region_pixels(&plain, inside),
        &region_pixels(&glazed, inside),
    );
}

const CONTENT: Rect = Rect {
    x: 20.0,
    y: 72.0,
    width: 30.0,
    height: 20.0,
};

/// A tinting glass, content drawn over it, a shadow drawn over it, a stripe
/// under a second glass of the same stage, then that glass: the stripe makes
/// the page settle under the second glass, and the content and shadow over
/// the first must wait for its composite.
fn covered_glass_page() -> LayerNode {
    support::page_graph(
        FRAME_WIDTH,
        FRAME_HEIGHT,
        vec![
            solid_rect(
                rect(0.0, 0.0, FRAME_WIDTH as f32, FRAME_HEIGHT as f32),
                Color::from_rgb_u8(20, 40, 60),
            ),
            tint_glass_at(SECOND_GLASS),
            solid_rect(CONTENT, Color::from_rgb_u8(30, 220, 30)),
            drop_shadow(
                rect(SECOND_GLASS.x - 10.0, SECOND_GLASS.y + 20.0, 40.0, 60.0),
                1.0,
                4.0,
            ),
            solid_rect(
                rect(GLASS.x - 10.0, GLASS.y + 20.0, GLASS.width + 20.0, 10.0),
                Color::from_rgb_u8(240, 200, 60),
            ),
            passthrough_glass_at(GLASS),
        ],
    )
}

#[test]
fn content_drawn_over_a_glass_stays_over_it_when_a_later_glass_copies_the_page() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let frame = capture(&mut renderer, &covered_glass_page());
    let pixel = |x: f32, y: f32| {
        let index = ((y as u32 * frame.width + x as u32) * 4) as usize;
        [
            frame.pixels[index],
            frame.pixels[index + 1],
            frame.pixels[index + 2],
        ]
    };
    let content = pixel(CONTENT.x + 26.0, CONTENT.y + 4.0);
    assert!(
        content[1] > 200 && content[0] < 60,
        "content drawn after the glass keeps its own color over the tint: {content:?}"
    );
    let shadowed = pixel(SECOND_GLASS.x + 8.0, SECOND_GLASS.y + 40.0);
    assert!(
        shadowed[0] < 40,
        "a shadow drawn after the glass darkens the tinted result rather than being tinted: \
         {shadowed:?}"
    );
    let tinted = pixel(SECOND_GLASS.x + 50.0, SECOND_GLASS.y + 8.0);
    assert!(
        tinted[0] > 120,
        "the glass itself shows its red tint where nothing covers it: {tinted:?}"
    );
}
