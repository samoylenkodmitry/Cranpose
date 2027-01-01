use cranpose_render_common::{
    Renderer,
    graph::{
        DrawPrimitiveNode, LayerNode, PrimitiveEntry, PrimitiveNode, PrimitivePhase,
        ProjectiveTransform, RenderNode,
    },
};
use cranpose_render_wgpu::{GpuMemoryBudget, RenderStatsSnapshot};
use cranpose_ui_graphics::{
    BlendMode, Brush, Color, DrawPrimitive, GraphicsLayer, LayerShape, Rect, RenderEffect,
    RoundedCornerShape, ShadowPrimitive,
};
use support::{
    glass_page::{
        BLUR_RADIUS, FRAME_HEIGHT, FRAME_WIDTH, GLASS_HEIGHT, GLASS_LEFT, GLASS_PITCH,
        GLASS_RADIUS, GLASS_TOP, GLASS_WIDTH, glass_shader,
    },
    solid_rect,
};

use crate::{shared_test_support, support};

const STALE_SHADOWS: usize = 9;
const BAND: Color = Color(0.85, 0.15, 0.10, 1.0);

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn glass_layer(index: usize) -> RenderNode {
    glass_layer_at(index, GLASS_TOP)
}

fn glass_layer_at(index: usize, top: f32) -> RenderNode {
    RenderNode::Layer(Box::new(shared_test_support::layer_node(
        rect(0.0, 0.0, GLASS_WIDTH, GLASS_HEIGHT),
        ProjectiveTransform::translation(GLASS_LEFT + index as f32 * GLASS_PITCH, top),
        GraphicsLayer {
            backdrop_effect: Some(RenderEffect::blur(BLUR_RADIUS).then(glass_shader())),
            clip: true,
            shape: LayerShape::Rounded(RoundedCornerShape::uniform(GLASS_RADIUS)),
            ..GraphicsLayer::default()
        },
        vec![solid_rect(
            rect(14.0, 14.0, GLASS_WIDTH - 28.0, GLASS_HEIGHT - 28.0),
            Color::from_rgba_u8(255, 255, 255, 40),
        )],
    )))
}

fn drop_shadow(caster: Rect, blur_radius: f32) -> RenderNode {
    RenderNode::Primitive(PrimitiveEntry {
        phase: PrimitivePhase::BeforeChildren,
        node: PrimitiveNode::Draw(Box::new(DrawPrimitiveNode {
            primitive: DrawPrimitive::Shadow(ShadowPrimitive::Drop {
                shape: Box::new(DrawPrimitive::Rect {
                    rect: caster,
                    brush: Brush::solid(Color::BLACK),
                    stroke: None,
                }),
                cutout: None,
                blur_radius,
                blend_mode: BlendMode::SrcOver,
            }),
            clip: None,
        })),
    })
}

fn stale_page() -> LayerNode {
    let mut children = support::striped_page(FRAME_WIDTH, FRAME_HEIGHT);
    for index in 0..STALE_SHADOWS {
        let width = 10.0 + index as f32 * 7.0;
        let height = 8.0 + index as f32 * 5.0;
        children.push(drop_shadow(
            rect(4.0 + index as f32 * 20.0, 20.0, width, height),
            4.0 + index as f32,
        ));
    }
    support::page_graph(FRAME_WIDTH, FRAME_HEIGHT, children)
}

fn glass_page_over(band: Option<Color>) -> LayerNode {
    let mut children = support::striped_page(FRAME_WIDTH, FRAME_HEIGHT);
    if let Some(color) = band {
        children.push(solid_rect(
            rect(
                0.0,
                GLASS_TOP - 8.0,
                FRAME_WIDTH as f32,
                GLASS_HEIGHT + 16.0,
            ),
            color,
        ));
    }
    for index in 0..3 {
        children.push(glass_layer(index));
    }
    support::page_graph(FRAME_WIDTH, FRAME_HEIGHT, children)
}

fn glass_page() -> LayerNode {
    glass_page_over(None)
}

#[test]
fn retained_texture_stats_count_the_offscreen_pool_once() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    support::capture_graph(&mut renderer, &glass_page(), FRAME_WIDTH, FRAME_HEIGHT);
    let stats = renderer.last_frame_stats().expect("frame stats");

    assert!(
        stats.offscreen_pool_bytes > 0,
        "the glass frame uses pooled textures"
    );
    assert_eq!(
        stats.retained_texture_bytes,
        stats.offscreen_pool_bytes + stats.layer_cache_bytes,
        "retained texture totals include pooled textures and retained layer entries once"
    );
}

/// The glasses scrolled up by `offset`, so the frame's top edge clips their
/// captures more the further they go.
fn scrolled_glass_page(offset: f32) -> LayerNode {
    let mut children = support::striped_page(FRAME_WIDTH, FRAME_HEIGHT);
    for index in 0..3 {
        children.push(glass_layer_at(index, GLASS_TOP - offset));
    }
    support::page_graph(FRAME_WIDTH, FRAME_HEIGHT, children)
}

const SCROLL_OFFSETS: [f32; 8] = [0.0, 7.0, 14.0, 21.0, 28.0, 35.0, 42.0, 49.0];

#[test]
fn a_repeated_frame_of_glasses_creates_no_transient_textures() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    renderer.scene_mut().describe(&stale_page());
    renderer
        .render_current_scene_to_texture(FRAME_WIDTH, FRAME_HEIGHT)
        .expect("render should succeed");
    renderer.scene_mut().describe(&glass_page());
    let first = renderer
        .render_current_scene_to_texture(FRAME_WIDTH, FRAME_HEIGHT)
        .expect("render should succeed");
    assert_eq!(
        first.offscreen_news, 2,
        "three in-bounds blurred glasses of one stage resolve from the layer page through one \
         scratch and one result on their first frame: {} textures were created",
        first.offscreen_news
    );
    let second = renderer
        .render_current_scene_to_texture(FRAME_WIDTH, FRAME_HEIGHT)
        .expect("render should succeed");
    assert_eq!(
        second.offscreen_news, 0,
        "the same page of glasses created {} transient textures on its second frame \
         (acquired {}), instead of reusing the first frame's",
        second.offscreen_news, second.offscreen_acquires
    );
}

#[test]
fn a_frame_through_reused_transients_matches_a_renderer_that_never_pooled() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    renderer.scene_mut().describe(&stale_page());
    renderer
        .render_current_scene_to_texture(FRAME_WIDTH, FRAME_HEIGHT)
        .expect("render should succeed");
    support::capture_graph(&mut renderer, &glass_page(), FRAME_WIDTH, FRAME_HEIGHT);
    let reused = support::capture_graph(
        &mut renderer,
        &glass_page_over(Some(BAND)),
        FRAME_WIDTH,
        FRAME_HEIGHT,
    );
    let stats = renderer.last_frame_stats().expect("stats");
    assert_eq!(
        stats.offscreen_news, 0,
        "the band frame must resolve through reused transients for this to test reuse: {stats:?}"
    );
    let mut fresh = support::headless_renderer_beside_locked().expect("second headless renderer");
    fresh.scene_mut().describe(&glass_page_over(Some(BAND)));
    let reference = fresh
        .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
        .expect("capture should succeed");
    support::assert_same_bytes(
        "glasses resolved through reused transients",
        FRAME_WIDTH,
        &reused.pixels,
        &reference.pixels,
    );
}

#[test]
fn glasses_scrolling_back_and_forth_under_the_top_edge_create_no_textures() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    renderer.scene_mut().describe(&stale_page());
    renderer
        .render_current_scene_to_texture(FRAME_WIDTH, FRAME_HEIGHT)
        .expect("render should succeed");
    let mut render = |offset: f32| {
        renderer.scene_mut().describe(&scrolled_glass_page(offset));
        renderer
            .render_current_scene_to_texture(FRAME_WIDTH, FRAME_HEIGHT)
            .expect("render should succeed")
    };
    let first_sweep: u32 = SCROLL_OFFSETS
        .iter()
        .map(|offset| render(*offset).offscreen_news)
        .sum();
    // Seven for the captures, and the pixel of the clear colour the first
    // frame drawing only the glasses' rows fills them with, which the
    // renderer keeps.
    assert!(
        first_sweep <= 8,
        "the first sweep created {first_sweep} textures, exceeding its allocation budget"
    );
    for offset in SCROLL_OFFSETS.iter().rev().chain(SCROLL_OFFSETS.iter()) {
        let stats = render(*offset);
        assert_eq!(
            stats.offscreen_news, 0,
            "scrolled {offset} px after a sweep, the captures created {} textures (acquired {}) \
             instead of reusing the sweep's",
            stats.offscreen_news, stats.offscreen_acquires
        );
    }
}

fn render_scrolled(renderer: &mut support::LockedRenderer, offset: f32) -> RenderStatsSnapshot {
    renderer.scene_mut().describe(&scrolled_glass_page(offset));
    renderer
        .render_current_scene_to_texture(FRAME_WIDTH, FRAME_HEIGHT)
        .expect("render should succeed")
}

// A scene that flips between two packings uses more textures over two frames
// than in one. Under a budget whose eighth, the pool's floor, holds one
// frame's textures, the pool dropped the other packing's textures at every
// flip and made them again at the next.
#[test]
fn glasses_flipping_between_two_packings_under_a_tight_budget_stop_creating_textures() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let (near, far) = (SCROLL_OFFSETS[0], SCROLL_OFFSETS[SCROLL_OFFSETS.len() - 1]);
    let near_bytes = render_scrolled(&mut renderer, near).transient_texture_bytes;
    let far_frame = render_scrolled(&mut renderer, far);
    assert!(
        far_frame.offscreen_news > 0,
        "the far scroll must pack its captures into other sizes: {far_frame:?}"
    );
    let frame_bytes = near_bytes.max(far_frame.transient_texture_bytes);
    renderer.set_memory_budget(GpuMemoryBudget::new(frame_bytes * 8));
    for _ in 0..3 {
        render_scrolled(&mut renderer, near);
        render_scrolled(&mut renderer, far);
    }
    for flip in 0..4 {
        for offset in [near, far] {
            let stats = render_scrolled(&mut renderer, offset);
            assert_eq!(
                stats.offscreen_news, 0,
                "flip {flip} to {offset} px created {} textures (acquired {}) after three \
                 flips: the pool keeps dropping the textures of the other packing",
                stats.offscreen_news, stats.offscreen_acquires
            );
        }
    }
}

// 32 blurred cards over a dark background, card `card` blurred by
// `radius(card)`.
fn blurred_cards(radius: impl Fn(u32) -> f32) -> LayerNode {
    use crate::foreground_pass_batching::{BlurSpec, HEIGHT, WIDTH, blur_card};

    let mut nodes = vec![solid_rect(
        rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32),
        Color(0.04, 0.05, 0.07, 1.0),
    )];
    nodes.extend((0..32).map(|card| {
        let spec = BlurSpec {
            radius: radius(card),
            edge: Default::default(),
        };
        blur_card(card, spec)
    }));
    support::page_graph(WIDTH, HEIGHT, nodes)
}

// Blurred cards whose radii move, each in a phase of its own, pack their
// scratch atlas into another size nearly every frame. Under a budget whose
// eighth, the pool's floor, holds one frame's textures, the pool dropped the
// sizes of the other frames and made them again. After two periods of the
// radii, a third makes no texture.
#[test]
fn blurs_whose_radii_move_stop_creating_textures() {
    use crate::foreground_pass_batching::{HEIGHT, WIDTH};

    const PERIOD: u32 = 24;
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let render = |renderer: &mut support::LockedRenderer, frame: u32| {
        let phase = frame as f32 * std::f32::consts::TAU / PERIOD as f32;
        renderer.scene_mut().describe(&blurred_cards(|card| {
            6.0 + 2.0 * (phase + card as f32 * 0.7).sin()
        }));
        renderer
            .render_current_scene_to_texture(WIDTH, HEIGHT)
            .expect("render should succeed")
    };
    let frame_bytes = (0..PERIOD)
        .map(|frame| render(&mut renderer, frame).transient_texture_bytes)
        .max()
        .unwrap_or_default();
    renderer.set_memory_budget(GpuMemoryBudget::new(frame_bytes * 8));
    for frame in PERIOD..2 * PERIOD {
        render(&mut renderer, frame);
    }
    for frame in 2 * PERIOD..3 * PERIOD {
        let stats = render(&mut renderer, frame);
        assert_eq!(
            stats.offscreen_news, 0,
            "frame {frame} of the third period created {} textures (acquired {}): the \
             scratch atlas follows the radii",
            stats.offscreen_news, stats.offscreen_acquires
        );
    }
}

// A blur drawn after a larger one draws into the larger one's scratch
// textures, and its picture matches a renderer that never drew the larger
// one.
#[test]
fn a_blur_after_a_larger_one_matches_a_fresh_renderer() {
    use crate::foreground_pass_batching::{HEIGHT, WIDTH};

    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let small = blurred_cards(|_| 4.0);
    support::capture_graph(&mut renderer, &blurred_cards(|_| 9.0), WIDTH, HEIGHT);
    let after_larger = support::capture_graph(&mut renderer, &small, WIDTH, HEIGHT);
    let mut fresh = support::headless_renderer_beside_locked().expect("second headless renderer");
    fresh.scene_mut().describe(&small);
    let reference = fresh
        .capture_frame(WIDTH, HEIGHT)
        .expect("capture should succeed");
    support::assert_same_bytes(
        "a blur after a larger one versus a fresh renderer",
        WIDTH,
        &after_larger.pixels,
        &reference.pixels,
    );
}

#[test]
fn a_new_scrolled_size_matches_fresh_then_reuses_its_exact_textures() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    support::capture_graph(
        &mut renderer,
        &scrolled_glass_page(0.0),
        FRAME_WIDTH,
        FRAME_HEIGHT,
    );
    let offset = SCROLL_OFFSETS[5];
    let reused = support::capture_graph(
        &mut renderer,
        &scrolled_glass_page(offset),
        FRAME_WIDTH,
        FRAME_HEIGHT,
    );
    let stats = renderer.last_frame_stats().expect("stats");
    assert!(
        stats.offscreen_news <= 1,
        "the first clipped frame exceeded its allocation budget: {stats:?}"
    );
    let mut fresh = support::headless_renderer_beside_locked().expect("second headless renderer");
    fresh.scene_mut().describe(&scrolled_glass_page(offset));
    let reference = fresh
        .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
        .expect("capture should succeed");
    support::assert_same_bytes(
        "first clipped frame versus a fresh renderer",
        FRAME_WIDTH,
        &reused.pixels,
        &reference.pixels,
    );

    let repeated = support::capture_graph(
        &mut renderer,
        &scrolled_glass_page(offset),
        FRAME_WIDTH,
        FRAME_HEIGHT,
    );
    let repeated_stats = renderer.last_frame_stats().expect("repeated frame stats");
    assert_eq!(
        repeated_stats.offscreen_news, 0,
        "the repeated clipped frame should reuse exact-size textures: {repeated_stats:?}"
    );
    support::assert_same_bytes(
        "repeated clipped frame versus the fresh renderer",
        FRAME_WIDTH,
        &repeated.pixels,
        &reference.pixels,
    );
}

fn animated_shadow_grid(
    cols: usize,
    rows: usize,
    width: u32,
    height: u32,
    frame: f32,
) -> LayerNode {
    let mut children = support::striped_page(width, height);
    let cell_w = 56.0;
    let cell_h = 36.0;
    for row in 0..rows {
        for col in 0..cols {
            let index = row * cols + col;
            let x = 16.0 + col as f32 * (cell_w + 20.0);
            let y = 16.0 + row as f32 * (cell_h + 20.0);
            let mut card = shared_test_support::layer_node(
                rect(0.0, 0.0, cell_w, cell_h),
                ProjectiveTransform::translation(x, y),
                GraphicsLayer::default(),
                vec![RenderNode::Primitive(PrimitiveEntry {
                    phase: PrimitivePhase::BeforeChildren,
                    node: PrimitiveNode::Draw(Box::new(DrawPrimitiveNode {
                        primitive: DrawPrimitive::Shadow(ShadowPrimitive::Drop {
                            shape: Box::new(DrawPrimitive::Rect {
                                rect: rect(0.0, 0.0, cell_w, cell_h),
                                brush: Brush::solid(Color(
                                    frame,
                                    0.0,
                                    (index as f32 + 1.0) / 65.0,
                                    0.5,
                                )),
                                stroke: None,
                            }),
                            cutout: None,
                            blur_radius: 10.0,
                            blend_mode: BlendMode::SrcOver,
                        }),
                        clip: None,
                    })),
                })],
            );
            card.node_id = Some(cranpose_core::NodeId(100 + index));
            children.push(RenderNode::Layer(Box::new(card)));
        }
    }
    support::page_graph(width, height, children)
}

#[test]
fn many_animated_blurred_shadows_reuse_pass_local_scratch_without_allocating_textures() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let (width, height) = (640, 480);
    let warm = animated_shadow_grid(8, 8, width, height, 0.2);
    support::capture_graph(&mut renderer, &warm, width, height);

    let next = animated_shadow_grid(8, 8, width, height, 0.6);
    let pooled = support::capture_graph(&mut renderer, &next, width, height);
    let stats = renderer.last_frame_stats().expect("frame stats");
    assert_eq!(
        stats.shadow_shape_cache_misses, 64,
        "all 64 animated shadows should re-blur on the colour change: {stats:?}"
    );
    assert!(
        stats.offscreen_acquires >= 256,
        "64 blurred shadows should acquire retained and pass-local scratch surfaces: {stats:?}"
    );
    assert!(
        stats.offscreen_news <= 64,
        "pass-local blur scratch across 64 shadows must be reused without allocating new transient textures: {stats:?}"
    );
    assert!(
        stats.offscreen_pool_size <= 8,
        "reused pass-local blur scratch must stay bounded instead of pooling 64 copies: {stats:?}"
    );

    let mut fresh = support::headless_renderer_beside_locked().expect("second headless renderer");
    fresh.scene_mut().describe(&next);
    let reference = fresh
        .capture_frame(width, height)
        .expect("fresh capture should succeed");
    support::assert_same_bytes(
        "64 animated blurred shadows with intra-frame scratch reuse versus fresh renderer",
        width,
        &pooled.pixels,
        &reference.pixels,
    );
}

// Glass reads the page beneath it, so such a page draws into a texture of its
// own where no shader can sample the presented image, as a WebGL canvas. That
// texture goes once plain pages drew straight into their images for a while.
#[test]
fn plain_pages_let_go_of_the_texture_that_glass_read() {
    let Ok(mut renderer) = support::headless_renderer_unencoded() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let device = renderer.try_device().expect("a device").clone();
    let (texture, view) = support::render_target(
        &device,
        FRAME_WIDTH,
        FRAME_HEIGHT,
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
    );
    let mut pooled = |page: &LayerNode| {
        renderer.scene_mut().describe(page);
        support::render_drawn(&mut renderer, &texture, &view).expect("a frame");
        let stats = renderer.last_frame_stats().expect("frame stats");
        stats.offscreen_pool_bytes
    };
    let page = u64::from(FRAME_WIDTH) * u64::from(FRAME_HEIGHT) * 4;
    assert!(pooled(&glass_page()) >= page, "the page beneath the glass");
    let plain = |blue: u8| {
        let mut children = support::striped_page(FRAME_WIDTH, FRAME_HEIGHT);
        let band = rect(0.0, 0.0, 40.0, 40.0);
        children.push(solid_rect(band, Color::from_rgba_u8(20, 20, blue, 255)));
        support::page_graph(FRAME_WIDTH, FRAME_HEIGHT, children)
    };
    let left = (0..=130).map(|blue| pooled(&plain(blue))).last();
    assert_eq!(left, Some(0), "no texture is left for the plain pages");
}
