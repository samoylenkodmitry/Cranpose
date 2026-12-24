// #1947's instant tier: while their own pipelines compile, images, text,
// turned text, elevation shadows and composited layers draw through the
// pipelines a renderer builds as it starts, and none is left out. The frame
// once their own pipelines landed shows what the instant draws showed,
// within the tier's approximations.

use cranpose_render_common::{
    graph::{DrawRunNode, LayerNode, PrimitivePhase, ProjectiveTransform, RenderNode},
    layer_transform::layer_transform_to_parent,
};
use cranpose_render_wgpu::{CompileHoldGuard, RenderStatsSnapshot};
use cranpose_ui_graphics::{
    BlendMode, Color, DrawPrimitive, GraphicsLayer, ImageBitmap, ImageSampling, Point, Rect, Size,
};

use crate::{shared_test_support, support};

const WIDTH: u32 = 160;
const HEIGHT: u32 = 96;

// Levels a pixel of an instant draw may differ by from its own pipeline's:
// the instant pipeline blends premultiplied colours, which a draw blending
// straight ones rounds differently.
const ROUNDING: u8 = 2;

// Levels a pixel of an instant shadow may differ by: its falloff runs
// straight from its edge to its umbra, where the shadow pipeline's curves.
const FALLOFF: u8 = 4;

// Where the lifted card's elevation shadow reaches.
const LIFT_SHADOW: Rect = Rect {
    x: 96.0,
    y: 0.0,
    width: 64.0,
    height: 44.0,
};

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

// An opaque page holding `children`. The pass clears to its fill, which
// covers the page; a panel of the fill's color a pixel inside the page
// gives the pass interiors to lay down first.
fn page(children: Vec<RenderNode>) -> LayerNode {
    let frame = Rect::from_size(Size::new(WIDTH as f32, HEIGHT as f32));
    let fill = Color(0.1, 0.12, 0.2, 1.0);
    let panel = rect(1.0, 1.0, WIDTH as f32 - 2.0, HEIGHT as f32 - 2.0);
    let mut nodes = vec![
        support::solid_rect(frame, fill),
        support::solid_rect(panel, fill),
    ];
    nodes.extend(children);
    shared_test_support::layer_node(
        frame,
        ProjectiveTransform::identity(),
        GraphicsLayer::default(),
        nodes,
    )
}

// A colour image and an alpha mask, side by side, scaled up three times.
pub(crate) fn images() -> RenderNode {
    blended_images(BlendMode::SrcOver)
}

fn blended_images(blend_mode: BlendMode) -> RenderNode {
    let checker = (0..64u32)
        .flat_map(|texel| match (texel % 8 + texel / 8) % 2 {
            0 => [230, 80, 40, 255],
            _ => [40, 160, 220, 200],
        })
        .collect();
    let mask = (0..64u8).map(|texel| texel * 4).collect();
    let image = |rect, image| {
        let primitive = DrawPrimitive::Image {
            rect,
            image,
            alpha: 1.0,
            color_filter: None,
            sampling: ImageSampling::Nearest,
            src_rect: None,
        };
        if blend_mode == BlendMode::SrcOver {
            primitive
        } else {
            DrawPrimitive::Blend {
                primitive: Box::new(primitive),
                blend_mode,
            }
        }
    };
    RenderNode::DrawRun(DrawRunNode::new(
        PrimitivePhase::BeforeChildren,
        vec![
            image(
                rect(4.0, 4.0, 24.0, 24.0),
                ImageBitmap::from_rgba8(8, 8, checker).expect("checker"),
            ),
            image(
                rect(32.0, 4.0, 24.0, 24.0),
                ImageBitmap::from_alpha8(8, 8, [250, 240, 120], mask).expect("mask"),
            ),
        ],
    ))
}

// A layer at `bounds` drawn with `layer`, holding `children`, which its
// own space places.
pub(crate) fn layer(bounds: Rect, layer: GraphicsLayer, children: Vec<RenderNode>) -> RenderNode {
    let local = Rect::from_size(Size::new(bounds.width, bounds.height));
    let placement = Point::new(bounds.x, bounds.y);
    RenderNode::Layer(Box::new(shared_test_support::layer_node(
        local,
        layer_transform_to_parent(local, placement, &layer),
        layer,
        children,
    )))
}

// A layer holding a card and a label.
pub(crate) fn card(bounds: Rect, graphics: GraphicsLayer, label: &str) -> RenderNode {
    let local = Rect::from_size(Size::new(bounds.width, bounds.height));
    let card = support::solid_rect(local, Color(0.85, 0.85, 0.8, 1.0));
    layer(
        bounds,
        graphics,
        vec![card, support::text_node(label.len(), label, local, 12.0)],
    )
}

// What a launch's later screens bring: images, a label turned in place, a
// card casting an elevation shadow, a translucent card and a tilted one.
fn new_content() -> LayerNode {
    page(vec![
        images(),
        layer(
            rect(64.0, 6.0, 40.0, 18.0),
            GraphicsLayer {
                rotation_z: 10.0,
                ..GraphicsLayer::default()
            },
            vec![support::text_node(
                4,
                "Turn",
                rect(0.0, 0.0, 40.0, 18.0),
                12.0,
            )],
        ),
        card(
            rect(112.0, 8.0, 36.0, 20.0),
            GraphicsLayer {
                shadow_elevation: 8.0,
                ..GraphicsLayer::default()
            },
            "Lift",
        ),
        card(
            rect(8.0, 48.0, 56.0, 36.0),
            GraphicsLayer {
                alpha: 0.7,
                ..GraphicsLayer::default()
            },
            "Fade",
        ),
        card(
            rect(84.0, 46.0, 56.0, 36.0),
            GraphicsLayer {
                alpha: 0.7,
                rotation_z: 12.0,
                ..GraphicsLayer::default()
            },
            "Tilt",
        ),
    ])
}

fn capture(
    renderer: &mut support::LockedRenderer,
    graph: &LayerNode,
) -> (Vec<u8>, RenderStatsSnapshot) {
    let frame = support::capture_graph(renderer, graph, WIDTH, HEIGHT);
    let stats = renderer.last_frame_stats().expect("frame statistics");
    (frame.pixels, stats)
}

// The first frame of `graph`, with no background build landing while it
// draws: a build its prefetch queued may land before the draw that waits for
// it, which then draws with its own pipeline instead of the instant one.
fn capture_before_landings(
    renderer: &mut support::LockedRenderer,
    graph: &LayerNode,
) -> (Vec<u8>, RenderStatsSnapshot) {
    let _hold = CompileHoldGuard::install();
    capture(renderer, graph)
}

// Asserts `first` drew every draw, some through the instant pipelines, and
// shows within ROUNDING of `landed`, the frame once their own landed, and
// within FALLOFF where `shadows` reach.
fn assert_stood_in(first: (&[u8], RenderStatsSnapshot), landed: &[u8], shadows: Option<Rect>) {
    let (pixels, stats) = first;
    assert!(
        stats.instant_draws > 0,
        "the frame stands in for draws whose pipelines compile: {stats:?}"
    );
    assert_eq!(stats.placeholder_draws, 0, "no draw is left out: {stats:?}");
    let shadowed = |x: usize, y: usize| {
        shadows.is_some_and(|reach| {
            let (x, y) = (x as f32, y as f32);
            x >= reach.x && x < reach.x + reach.width && y >= reach.y && y < reach.y + reach.height
        })
    };
    let mut apart = support::pixels_differing_beyond(WIDTH, pixels, landed, ROUNDING);
    apart.retain(|&(x, y, _, _)| !shadowed(x, y));
    let shadow_apart = support::pixels_differing_beyond(WIDTH, pixels, landed, FALLOFF);
    for apart in [apart, shadow_apart] {
        assert!(
            apart.is_empty(),
            "the instant draws differ from their own pipelines': {}",
            support::describe_differing(&apart)
        );
    }
}

// The first frame of `graph` on a renderer `before` prepared, once its
// compiler is idle, with its statistics, and the frame once the graph's
// pipelines landed. The caller holds the GPU lock.
fn first_and_landed_beside_locked(
    before: impl FnOnce(&mut support::LockedRenderer),
    graph: &LayerNode,
) -> ((Vec<u8>, RenderStatsSnapshot), Vec<u8>) {
    let mut renderer =
        support::LockedRenderer::beside_locked_compiling_in_background().expect("GPU required");
    before(&mut renderer);
    support::wait_for_background_compiler_idle();
    let first = capture_before_landings(&mut renderer, graph);
    let landed = support::capture_graph_settled(&mut renderer, graph, WIDTH, HEIGHT);
    drop(renderer);
    (first, landed.pixels)
}

#[test]
fn a_first_frame_draws_images_through_the_instant_pipeline() {
    let _lock = support::gpu_test_lock();
    // Prime the depth-off instant stand-in via an unrelated shadow draw so the
    // image pipelines stay uncompiled while verifying empty setup stayed lazy.
    let shadow_prime = page(vec![card(
        rect(112.0, 8.0, 36.0, 20.0),
        GraphicsLayer {
            shadow_elevation: 8.0,
            ..GraphicsLayer::default()
        },
        "Prime",
    )]);
    let ((first, stats), landed) = first_and_landed_beside_locked(
        |renderer| {
            support::capture_graph_settled(renderer, &shadow_prime, WIDTH, HEIGHT);
        },
        &page(vec![images()]),
    );
    assert_stood_in((&first, stats), &landed, None);
}

#[test]
fn a_pass_laying_interiors_first_draws_new_content_through_the_instant_pipeline() {
    let _lock = support::gpu_test_lock();
    // An opaque page opens the depth pre-pass with the first frame that
    // ends after its pipelines landed; no pipeline the new content draws
    // with in that pass is built then.
    let opening = page(Vec::new());
    let open = |renderer: &mut support::LockedRenderer| {
        support::capture_graph_settled(renderer, &opening, WIDTH, HEIGHT);
        support::wait_for_background_compiler_idle();
        capture(renderer, &opening);
    };
    let ((first, stats), landed) = first_and_landed_beside_locked(open, &new_content());
    assert!(
        stats.depth_passes > 0,
        "the new content draws in a pass laying interiors first: {stats:?}"
    );
    assert_stood_in((&first, stats), &landed, Some(LIFT_SHADOW));
}

fn flat_page(children: Vec<RenderNode>) -> LayerNode {
    let frame = Rect::from_size(Size::new(WIDTH as f32, HEIGHT as f32));
    let fill = Color(0.1, 0.12, 0.2, 1.0);
    let mut nodes = vec![support::solid_rect(frame, fill)];
    nodes.extend(children);
    shared_test_support::layer_node(
        frame,
        ProjectiveTransform::identity(),
        GraphicsLayer::default(),
        nodes,
    )
}

fn plain_text_nodes() -> Vec<RenderNode> {
    let long_line = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    vec![
        support::text_node(10, "Plain", rect(6.0, 8.0, 96.0, 18.0), 12.0),
        layer(
            rect(6.0, 30.0, 26.0, 10.0),
            GraphicsLayer {
                clip: true,
                translation_x: 0.4,
                translation_y: 0.3,
                ..GraphicsLayer::default()
            },
            vec![support::text_node(
                11,
                "Clipped label",
                rect(0.0, 0.0, 96.0, 18.0),
                12.0,
            )],
        ),
        support::text_node(12, long_line, rect(4.0, 52.0, 150.0, 32.0), 9.0),
    ]
}

fn composite_patch(bounds: Rect, graphics: GraphicsLayer) -> RenderNode {
    let local = Rect::from_size(Size::new(bounds.width, bounds.height));
    let inset = rect(4.0, 4.0, bounds.width - 8.0, bounds.height - 8.0);
    layer(
        bounds,
        graphics,
        vec![
            support::solid_rect(local, Color(0.9, 0.4, 0.2, 0.8)),
            support::solid_rect(inset, Color(0.2, 0.8, 0.5, 0.6)),
        ],
    )
}

fn pixel_at(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    let start = ((y * WIDTH + x) * 4) as usize;
    [
        pixels[start],
        pixels[start + 1],
        pixels[start + 2],
        pixels[start + 3],
    ]
}

fn single_blended_image(blend_mode: BlendMode) -> RenderNode {
    let checker = (0..64u32)
        .flat_map(|texel| match (texel % 8 + texel / 8) % 2 {
            0 => [230, 80, 40, 255],
            _ => [40, 160, 220, 200],
        })
        .collect();
    let primitive = DrawPrimitive::Image {
        rect: rect(108.0, 8.0, 24.0, 24.0),
        image: ImageBitmap::from_rgba8(8, 8, checker).expect("checker"),
        alpha: 1.0,
        color_filter: None,
        sampling: ImageSampling::Nearest,
        src_rect: None,
    };
    RenderNode::DrawRun(DrawRunNode::new(
        PrimitivePhase::BeforeChildren,
        vec![DrawPrimitive::Blend {
            primitive: Box::new(primitive),
            blend_mode,
        }],
    ))
}

fn blended_nodes(blend_mode: BlendMode) -> Vec<RenderNode> {
    vec![
        blended_images(blend_mode),
        composite_patch(
            rect(8.5, 48.5, 48.0, 28.0),
            GraphicsLayer {
                alpha: 0.7,
                blend_mode,
                ..GraphicsLayer::default()
            },
        ),
        composite_patch(
            rect(84.0, 44.0, 52.0, 32.0),
            GraphicsLayer {
                alpha: 0.7,
                rotation_z: 12.0,
                blend_mode,
                ..GraphicsLayer::default()
            },
        ),
    ]
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PassMode {
    Flat,
    Depth,
}

fn assert_blend_stand_in(blend_mode: BlendMode, mode: PassMode) -> Vec<u8> {
    let _lock = support::gpu_test_lock();
    let wrap = |children| match mode {
        PassMode::Depth => page(children),
        PassMode::Flat => flat_page(children),
    };
    let prime = wrap(vec![
        support::solid_rect(rect(1.0, 1.0, 2.0, 2.0), Color(0.2, 0.2, 0.3, 1.0)),
        single_blended_image(blend_mode),
    ]);
    let subject = wrap(blended_nodes(blend_mode));
    let ((first, stats), landed) = first_and_landed_beside_locked(
        |renderer| {
            // A prime frame that finds its own pipelines built queues no
            // instant stand-in for the subject to draw with.
            capture_before_landings(renderer, &prime);
            support::capture_graph_settled(renderer, &prime, WIDTH, HEIGHT);
            if mode == PassMode::Depth {
                support::wait_for_background_compiler_idle();
                capture_before_landings(renderer, &prime);
            }
        },
        &subject,
    );
    assert_eq!(stats.depth_passes > 0, mode == PassMode::Depth, "{stats:?}");
    assert!(
        stats.instant_draws >= 3,
        "expected instant stand-ins for {blend_mode:?} mask image and composites: {stats:?}"
    );
    assert_stood_in((&first, stats), &landed, None);
    landed
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
// Leaves the record of a launch whose first screen drew one flat rect: a later
// launch finds its text, shadow and composite pipelines cold, where a launch
// with no record builds them as it starts.
pub(crate) fn seed_first_screen_of_a_rect(mut seed: support::LockedRenderer) {
    let rect_page = flat_page(vec![support::solid_rect(
        rect(1.0, 1.0, 2.0, 2.0),
        Color(0.2, 0.2, 0.3, 1.0),
    )]);
    support::capture_graph_settled(&mut seed, &rect_page, WIDTH, HEIGHT);
    drop(seed);
    support::wait_for_background_compiler_idle();
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn shared_plain_glyphs_use_the_instant_pipeline_before_atlas_lands() {
    let _lock = support::gpu_test_lock();
    let _cache = support::TempCacheToggle::new("shared-plain-glyphs.bin");
    seed_first_screen_of_a_rect(
        support::LockedRenderer::beside_locked_compiling_in_background().expect("GPU required"),
    );
    let shadow_prime = flat_page(vec![composite_patch(
        rect(112.0, 8.0, 36.0, 20.0),
        GraphicsLayer {
            shadow_elevation: 8.0,
            ..GraphicsLayer::default()
        },
    )]);
    let ((first, stats), landed) = first_and_landed_beside_locked(
        |renderer| {
            support::capture_graph_settled(renderer, &shadow_prime, WIDTH, HEIGHT);
        },
        &flat_page(plain_text_nodes()),
    );
    assert_eq!(stats.depth_passes, 0, "{stats:?}");
    assert_stood_in((&first, stats), &landed, None);
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn unaligned_plain_glyphs_use_the_instant_pipeline_when_aligned_is_built() {
    let _lock = support::gpu_test_lock();
    let _cache = support::TempCacheToggle::new("unaligned-plain-glyphs.bin");
    seed_first_screen_of_a_rect(
        support::LockedRenderer::beside_locked_compiling_in_background().expect("GPU required"),
    );
    let aligned_prime = flat_page(vec![
        support::solid_rect(rect(1.0, 1.0, 2.0, 2.0), Color(0.2, 0.2, 0.3, 1.0)),
        card(
            rect(100.0, 48.0, 32.0, 16.0),
            GraphicsLayer {
                alpha: 0.7,
                scale_x: 1.5,
                scale_y: 1.5,
                ..GraphicsLayer::default()
            },
            "Prime",
        ),
    ]);
    let long_line = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut outer = shared_test_support::layer_node(
        Rect::from_size(Size::new(WIDTH as f32, HEIGHT as f32)),
        ProjectiveTransform::translation(1.0, 0.0),
        GraphicsLayer {
            translation_x: 1.0,
            ..GraphicsLayer::default()
        },
        vec![layer(
            rect(30.4, 16.3, 80.0, 24.0),
            GraphicsLayer {
                alpha: 0.7,
                scale_x: 1.5,
                scale_y: 1.5,
                ..GraphicsLayer::default()
            },
            vec![
                support::solid_rect(rect(0.0, 0.0, 80.0, 24.0), Color(0.2, 0.22, 0.3, 1.0)),
                support::text_node(13, "Subpixel plain", rect(2.0, 2.0, 76.0, 11.0), 9.0),
                support::text_node(14, long_line, rect(2.0, 12.0, 76.0, 10.0), 6.0),
            ],
        )],
    );
    outer.translated_content_context = true;
    let unaligned = flat_page(vec![RenderNode::Layer(Box::new(outer))]);
    let ((first, stats), landed) = first_and_landed_beside_locked(
        |renderer| {
            support::capture_graph_settled(renderer, &aligned_prime, WIDTH, HEIGHT);
        },
        &unaligned,
    );
    assert_eq!(
        stats.composite_passes, 1,
        "composite uses its own pipeline: {stats:?}"
    );
    assert_stood_in((&first, stats), &landed, None);
}

#[test]
fn src_blend_images_and_composites_use_the_instant_pipeline() {
    for mode in [PassMode::Flat, PassMode::Depth] {
        let landed = assert_blend_stand_in(BlendMode::Src, mode);
        let replaced = pixel_at(&landed, 8, 5);
        assert!(
            replaced[3].abs_diff(200) <= ROUNDING,
            "Src image should replace destination alpha: got {replaced:?}"
        );
    }
}

#[test]
fn dst_out_blend_images_and_composites_use_the_instant_pipeline() {
    for mode in [PassMode::Flat, PassMode::Depth] {
        let landed = assert_blend_stand_in(BlendMode::DstOut, mode);
        let erased = pixel_at(&landed, 5, 5);
        assert_eq!(
            erased[3], 0,
            "opaque DstOut image texel should clear destination alpha: got {erased:?}"
        );
    }
}

#[test]
fn browser_background_compile_uses_instant_stand_in_and_matches_reference() {
    let shadow_prime = page(vec![card(
        rect(112.0, 8.0, 36.0, 20.0),
        GraphicsLayer {
            shadow_elevation: 8.0,
            ..GraphicsLayer::default()
        },
        "Prime",
    )]);
    let target = page(vec![images()]);
    let mut renderer = support::browser_renderer_compiling_in_background().expect("GPU required");
    support::capture_graph_settled(&mut renderer, &shadow_prime, WIDTH, HEIGHT);
    renderer.compile_pipelines_in_background();
    support::wait_for_background_compiler_idle();
    let first = capture(&mut renderer, &target);
    let landed = support::capture_graph_settled(&mut renderer, &target, WIDTH, HEIGHT);
    drop(renderer);
    assert_stood_in((&first.0, first.1), &landed.pixels, None);

    let mut reference = support::headless_renderer().expect("GPU required");
    let expected = support::capture_graph_settled(&mut reference, &target, WIDTH, HEIGHT);
    drop(reference);
    support::assert_same_bytes(
        "settled browser image specialization",
        WIDTH,
        &landed.pixels,
        &expected.pixels,
    );
}
