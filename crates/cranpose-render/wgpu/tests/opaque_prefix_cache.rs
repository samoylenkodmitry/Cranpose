use cranpose_core::NodeId;
use cranpose_render_common::{
    Renderer,
    graph::{
        DrawCommandId, DrawRunNode, LayerNode, PrimitivePhase, ProjectiveTransform, RenderNode,
    },
};
use cranpose_render_wgpu::{FrameDamage, RenderStatsSnapshot, WgpuRenderer};
use cranpose_ui_graphics::{
    Brush, Color, CornerRadii, DrawPlacement, DrawScope, DrawScopeDefault, GraphicsLayer, Point,
    Rect, RenderEffect, Size, Stroke, TileMode,
};

use crate::{shared_test_support, support};

const FRAME_WIDTH: u32 = 240;
const FRAME_HEIGHT: u32 = 160;
const LAYER: Rect = Rect {
    x: 8.0,
    y: 6.0,
    width: 224.0,
    height: 148.0,
};
const PREFIX_KIND: usize = 3;
const NO_FILL_CACHE: &str = "CRANPOSE_NO_FILL_CACHE";
const GPU_STATS: &str = "CRANPOSE_GPU_STATS";

#[derive(Clone, Copy, PartialEq)]
enum First {
    Radial,
    RadialFiveStops,
    Solid,
    OtherRadial,
    TranslucentStop,
    RepeatedTile,
    Stroked,
    Rounded,
    FractionalEdge,
    Circle,
    StackedGradients { overlay_blue: u8 },
    SolidWithGradientOverlay,
    GradientWithPartialOverlay,
    GradientWithSolidOverlay,
}

#[derive(Clone, Copy)]
struct Spec {
    first: First,
    alpha: f32,
    effect_beneath: bool,
    covers_page: bool,
    stars: u32,
}

impl Spec {
    const fn of(first: First) -> Self {
        Self {
            first,
            alpha: 1.0,
            effect_beneath: false,
            covers_page: false,
            stars: 40,
        }
    }

    const fn covering_page(self) -> Self {
        Self {
            covers_page: true,
            ..self
        }
    }

    fn layer_rect(self) -> Rect {
        if self.covers_page {
            Rect {
                x: 0.0,
                y: 0.0,
                width: FRAME_WIDTH as f32,
                height: FRAME_HEIGHT as f32,
            }
        } else {
            LAYER
        }
    }
}

fn stops(last: Color) -> Vec<(f32, Color)> {
    vec![
        (0.0, Color::from_rgb_u8(24, 20, 46)),
        (0.55, Color::from_rgb_u8(11, 10, 26)),
        (1.0, last),
    ]
}

fn radial(stops: Vec<(f32, Color)>, tile_mode: TileMode) -> Brush {
    Brush::radial_gradient_stops(
        stops,
        Point::new(LAYER.width * 0.5, LAYER.height * 0.1),
        LAYER.width.max(LAYER.height) * 0.95,
        tile_mode,
    )
}

fn primitives(spec: Spec, phase: u32) -> Vec<cranpose_ui_graphics::DrawPrimitive> {
    let layer = spec.layer_rect();
    let mut recording = cranpose_ui_graphics::CommandRecording::default();
    let mut scope = DrawScopeDefault::new(Size::new(layer.width, layer.height), &mut recording);
    let dark = Color::from_rgb_u8(4, 4, 10);
    match spec.first {
        First::Radial => scope.draw_rect(radial(stops(dark), TileMode::Clamp)),
        First::OtherRadial => {
            scope.draw_rect(radial(stops(Color::from_rgb_u8(4, 12, 4)), TileMode::Clamp));
        }
        First::RadialFiveStops => scope.draw_rect(radial(
            vec![
                (0.0, Color::from_rgb_u8(40, 20, 60)),
                (0.2, Color::from_rgb_u8(30, 30, 70)),
                (0.5, Color::from_rgb_u8(20, 20, 40)),
                (0.8, Color::from_rgb_u8(10, 12, 24)),
                (1.0, dark),
            ],
            TileMode::Clamp,
        )),
        First::Solid => scope.draw_rect(Brush::solid(Color::from_rgb_u8(11, 10, 26))),
        First::TranslucentStop => scope.draw_rect(radial(
            vec![
                (0.0, Color::from_rgb_u8(24, 20, 46)),
                (1.0, Color::from_rgba_u8(4, 4, 10, 200)),
            ],
            TileMode::Clamp,
        )),
        First::RepeatedTile => scope.draw_rect(radial(stops(dark), TileMode::Repeated)),
        First::Stroked => scope.draw_rect_stroked(
            radial(stops(dark), TileMode::Clamp),
            Stroke {
                width: 6.0,
                ..Stroke::default()
            },
        ),
        First::Rounded => scope.draw_round_rect(
            radial(stops(dark), TileMode::Clamp),
            CornerRadii {
                top_left: 12.0,
                top_right: 12.0,
                bottom_right: 12.0,
                bottom_left: 12.0,
            },
        ),
        First::FractionalEdge => scope.draw_rect_at(
            Rect {
                x: 0.5,
                y: 0.0,
                width: LAYER.width - 0.5,
                height: LAYER.height,
            },
            radial(stops(dark), TileMode::Clamp),
        ),
        First::Circle => {
            scope.draw_circle(
                Brush::solid(Color::from_rgb_u8(200, 200, 220)),
                Point::new(20.0, 20.0),
                9.0,
            );
            scope.draw_rect(radial(stops(dark), TileMode::Clamp));
        }
        First::StackedGradients { .. }
        | First::SolidWithGradientOverlay
        | First::GradientWithPartialOverlay
        | First::GradientWithSolidOverlay => {
            draw_stacked_prefix(&mut scope, layer, spec.first, phase);
        }
    }
    for star in 0..spec.stars {
        let drift = (phase * 7 + star * 3) as f32;
        let x = (star as f32 * 41.3 + drift) % layer.width;
        let y = (star as f32 * 23.7 + drift * 0.5) % layer.height;
        scope.draw_circle(
            Brush::solid(Color::from_rgba_u8(
                255,
                240,
                200,
                150 + (star % 4) as u8 * 25,
            )),
            Point::new(x, y),
            1.0 + (star % 4) as f32,
        );
    }
    scope.into_primitives()
}

fn graph(spec: Spec, phase: u32) -> LayerNode {
    let run = DrawRunNode::for_command(
        PrimitivePhase::BeforeChildren,
        Some(DrawCommandId {
            node_id: NodeId(7),
            command_index: 0,
            placement: DrawPlacement::Behind,
        }),
        primitives(spec, phase),
    );
    let placed = spec.layer_rect();
    let layer = RenderNode::Layer(Box::new(shared_test_support::layer_node(
        Rect {
            x: 0.0,
            y: 0.0,
            width: placed.width,
            height: placed.height,
        },
        ProjectiveTransform::translation(placed.x, placed.y),
        GraphicsLayer {
            alpha: spec.alpha,
            ..GraphicsLayer::default()
        },
        vec![RenderNode::DrawRun(run)],
    )));
    let mut children = Vec::new();
    if spec.effect_beneath {
        children.push(RenderNode::Layer(Box::new(
            shared_test_support::layer_node(
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 60.0,
                    height: 40.0,
                },
                ProjectiveTransform::translation(20.0, 16.0),
                GraphicsLayer {
                    render_effect: Some(RenderEffect::blur(4.0)),
                    ..GraphicsLayer::default()
                },
                vec![support::solid_rect(
                    Rect {
                        x: 8.0,
                        y: 8.0,
                        width: 44.0,
                        height: 24.0,
                    },
                    Color::from_rgb_u8(240, 120, 60),
                )],
            ),
        )));
    }
    children.push(layer);
    support::page_graph(FRAME_WIDTH, FRAME_HEIGHT, children)
}

struct Pair {
    cached: support::LockedRenderer,
    reference: WgpuRenderer,
}

impl Pair {
    fn new() -> Option<Self> {
        let cached = match support::headless_renderer() {
            Ok(renderer) => renderer,
            Err(err) => {
                eprintln!("skipping (headless WGPU init failed): {err}");
                return None;
            }
        };
        let reference = support::headless_renderer_beside_locked().expect("second renderer");
        cranpose_core::debug_toggles::set_debug_toggle(GPU_STATS, Some("1"));
        Some(Self { cached, reference })
    }

    fn frame(
        &mut self,
        label: &str,
        spec: Spec,
        phase: u32,
        scale: f32,
    ) -> (RenderStatsSnapshot, RenderStatsSnapshot) {
        self.frame_within(label, spec, phase, scale, 0)
    }

    fn frame_within(
        &mut self,
        label: &str,
        spec: Spec,
        phase: u32,
        scale: f32,
        tolerance: u8,
    ) -> (RenderStatsSnapshot, RenderStatsSnapshot) {
        let cached = support::capture_graph_with_scale(
            &mut self.cached,
            &graph(spec, phase),
            FRAME_WIDTH,
            FRAME_HEIGHT,
            scale,
        );
        let cached_stats = self.cached.last_frame_stats().expect("stats");
        cranpose_core::debug_toggles::set_debug_toggle(NO_FILL_CACHE, Some("1"));
        self.reference.scene_mut().describe(&graph(spec, phase));
        let reference = self
            .reference
            .capture_frame_with_scale(FRAME_WIDTH, FRAME_HEIGHT, scale)
            .expect("reference capture");
        cranpose_core::debug_toggles::set_debug_toggle(NO_FILL_CACHE, None);
        let reference_stats = self.reference.last_frame_stats().expect("stats");
        support::assert_bytes_within(
            &format!("{label}, frame {phase}"),
            FRAME_WIDTH,
            &cached.pixels,
            &reference.pixels,
            tolerance,
        );
        (cached_stats, reference_stats)
    }
}

impl Drop for Pair {
    fn drop(&mut self) {
        cranpose_core::debug_toggles::set_debug_toggle(GPU_STATS, None);
        cranpose_core::debug_toggles::set_debug_toggle(NO_FILL_CACHE, None);
    }
}

fn prefix_hits(stats: &RenderStatsSnapshot) -> u32 {
    stats.layer_cache_hits_by_kind[PREFIX_KIND]
}

fn assert_cold_then_warm(pair: &mut Pair, label: &str, spec: Spec, scale: f32) {
    let (first, _) = pair.frame(label, spec, 0, scale);
    assert_eq!(
        first.prefix_admissions, 0,
        "{label}: the first frame is watched, not admitted"
    );
    assert_eq!(
        prefix_hits(&first),
        0,
        "{label}: nothing is cached on the first frame"
    );
    let (second, reference) = pair.frame(label, spec, 1, scale);
    assert!(
        second
            .shape_fill_pixels
            .abs_diff(reference.shape_fill_pixels)
            <= 1,
        "{label}: admission must count both the prefix and remaining shapes",
    );
    assert_eq!(
        second.prefix_admissions, 1,
        "{label}: the second same frame admits the prefix"
    );
    assert_eq!(
        prefix_hits(&second),
        0,
        "{label}: the admitting frame draws the prefix itself"
    );
    for phase in 2..5 {
        let (warm, reference) = pair.frame(label, spec, phase, scale);
        assert_eq!(
            prefix_hits(&warm),
            1,
            "{label}: frame {phase} serves the prefix from the cache"
        );
        assert_eq!(
            warm.prefix_admissions, 0,
            "{label}: frame {phase} admits nothing"
        );
        assert!(
            warm.shape_fill_pixels + 1000 < reference.shape_fill_pixels,
            "{label}: the warm frame must fill less than the reference that draws the prefix: \
             {} against {}",
            warm.shape_fill_pixels,
            reference.shape_fill_pixels
        );
        assert_eq!(
            (warm.copy_count, warm.copy_pixels),
            (reference.copy_count, reference.copy_pixels),
            "{label}: frame {phase} draws every cached prefix in painter order"
        );
    }
}

fn assert_never_admitted(pair: &mut Pair, label: &str, spec: Spec, scale: f32) {
    for phase in 0..4 {
        let (stats, _) = pair.frame(label, spec, phase, scale);
        assert_eq!(
            stats.prefix_admissions, 0,
            "{label}: frame {phase} must not admit"
        );
        assert_eq!(
            prefix_hits(&stats),
            0,
            "{label}: frame {phase} must not hit"
        );
    }
}

#[test]
fn an_opaque_gradient_ahead_of_moving_stars_is_drawn_once_and_reused_byte_for_byte() {
    let Some(mut pair) = Pair::new() else {
        return;
    };
    assert_cold_then_warm(&mut pair, "three-stop radial", Spec::of(First::Radial), 1.0);
}

#[test]
fn stored_run_fill_counts_only_the_uncached_draw_window() {
    let Some(mut pair) = Pair::new() else {
        return;
    };
    let spec = Spec {
        stars: 128,
        ..Spec::of(First::Radial)
    };
    assert_cold_then_warm(&mut pair, "stored radial prefix", spec, 1.0);
}

#[test]
fn the_reuse_holds_at_fractional_and_integer_scales_and_past_the_page_edge() {
    let Some(mut pair) = Pair::new() else {
        return;
    };
    assert_cold_then_warm(&mut pair, "radial at 1.5x", Spec::of(First::Radial), 1.5);
    assert_cold_then_warm(&mut pair, "radial at 3x", Spec::of(First::Radial), 3.0);
}

#[test]
fn a_prefix_covering_the_page_is_composited_at_every_scale() {
    let Some(mut pair) = Pair::new() else {
        return;
    };
    let spec = Spec::of(First::Radial).covering_page();
    assert_cold_then_warm(&mut pair, "covering at 1x", spec, 1.0);
    assert_cold_then_warm(&mut pair, "covering at 1.5x", spec, 1.5);
    assert_cold_then_warm(&mut pair, "covering at 3x", spec, 3.0);
}

#[test]
fn five_stop_fills_are_reused_too() {
    let Some(mut pair) = Pair::new() else {
        return;
    };
    assert_cold_then_warm(
        &mut pair,
        "five stops",
        Spec::of(First::RadialFiveStops),
        1.0,
    );
}

#[test]
fn a_solid_fill_is_drawn_rather_than_cached() {
    let Some(mut pair) = Pair::new() else {
        return;
    };
    assert_never_admitted(&mut pair, "solid", Spec::of(First::Solid), 1.0);
}

#[test]
fn a_solid_fill_over_the_whole_page_is_cleared_to_instead_of_drawn() {
    let Some(mut pair) = Pair::new() else {
        return;
    };
    let page = u64::from(FRAME_WIDTH) * u64::from(FRAME_HEIGHT);
    let spec = Spec::of(First::Solid).covering_page();
    for scale in [1.0, 1.5] {
        for phase in 0..2 {
            // The shapes after the fill batch without it, which can pick
            // another shader specialization: a unit apart in the half-float
            // composition, byte for byte in the 8-bit one Android uses.
            let (cleared, reference) = pair.frame_within("page fill", spec, phase, scale, 1);
            assert!(
                cleared.shape_fill_pixels + page / 2 < reference.shape_fill_pixels,
                "at {scale}x the page fill must not be shaded: {} against {}",
                cleared.shape_fill_pixels,
                reference.shape_fill_pixels
            );
            assert_eq!(cleared.prefix_admissions, 0, "a clear caches nothing");
        }
    }
}

fn point_three_page_with_spot(spot_x: f32) -> LayerNode {
    let page = Rect {
        x: 0.0,
        y: 0.0,
        width: FRAME_WIDTH as f32,
        height: FRAME_HEIGHT as f32,
    };
    let mut recording = cranpose_ui_graphics::CommandRecording::default();
    let mut scope = DrawScopeDefault::new(Size::new(page.width, page.height), &mut recording);
    scope.draw_rect(Brush::solid(Color(0.3, 0.3, 0.3, 1.0)));
    let background = RenderNode::Layer(Box::new(shared_test_support::layer_node(
        page,
        ProjectiveTransform::identity(),
        GraphicsLayer::default(),
        vec![RenderNode::DrawRun(DrawRunNode::for_command(
            PrimitivePhase::BeforeChildren,
            Some(DrawCommandId {
                node_id: NodeId(7),
                command_index: 0,
                placement: DrawPlacement::Behind,
            }),
            scope.into_primitives(),
        ))],
    )));
    let mut spot_recording = cranpose_ui_graphics::CommandRecording::default();
    let mut spot_scope = DrawScopeDefault::new(Size::new(24.0, 24.0), &mut spot_recording);
    spot_scope.draw_rect(Brush::solid(Color::from_rgb_u8(200, 80, 60)));
    let spot = RenderNode::Layer(Box::new(shared_test_support::layer_node(
        Rect {
            x: 0.0,
            y: 0.0,
            width: 24.0,
            height: 24.0,
        },
        ProjectiveTransform::translation(spot_x, 50.0),
        GraphicsLayer::default(),
        vec![RenderNode::DrawRun(DrawRunNode::for_command(
            PrimitivePhase::BeforeChildren,
            Some(DrawCommandId {
                node_id: NodeId(8),
                command_index: 0,
                placement: DrawPlacement::Behind,
            }),
            spot_scope.into_primitives(),
        ))],
    )));
    support::page_graph(FRAME_WIDTH, FRAME_HEIGHT, vec![background, spot])
}

#[test]
fn a_point_three_page_fill_matches_between_full_and_partial_frames() {
    let (_lock, mut renderer) =
        match support::headless_renderer_parts_with_display_format(wgpu::TextureFormat::Rgba8Unorm)
        {
            Ok(parts) => parts,
            Err(err) => {
                eprintln!("skipping (headless WGPU init failed): {err}");
                return;
            }
        };
    struct StatsGuard;
    impl Drop for StatsGuard {
        fn drop(&mut self) {
            cranpose_core::debug_toggles::set_debug_toggle(GPU_STATS, None);
        }
    }
    cranpose_core::debug_toggles::set_debug_toggle(GPU_STATS, Some("1"));
    let _guard = StatsGuard;

    let mut reference = support::headless_renderer_beside_locked().expect("second renderer");
    let device = renderer.try_device().expect("device").clone();
    let queue = renderer.try_queue_for_tests().expect("queue").clone();
    let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC;
    let (swapchain_tex, swapchain_view) = support::render_target(
        &device,
        FRAME_WIDTH,
        FRAME_HEIGHT,
        wgpu::TextureFormat::Rgba8Unorm,
        usage,
    );
    let page = u64::from(FRAME_WIDTH) * u64::from(FRAME_HEIGHT);

    // Frame 0 draws whole and clears the 0.3 page fill to round-half-up byte 77.
    renderer
        .scene_mut()
        .describe(&point_three_page_with_spot(60.0));
    support::draw_settled(&mut renderer, |renderer| {
        renderer.render_swapchain_image_for_tests(&swapchain_tex, &swapchain_view, 0, 2, false)
    })
    .expect("frame 0 renders");
    let frame0_stats = renderer.last_frame_stats().expect("frame 0 stats");
    assert_eq!(frame0_stats.repainted_pixels, page);
    assert!(
        frame0_stats.shape_fill_pixels > 0 && frame0_stats.shape_fill_pixels < page / 2,
        "0.3 page fill must clear instead of shading: {} pixels shaded on {page}-pixel page",
        frame0_stats.shape_fill_pixels
    );
    assert_eq!(frame0_stats.prefix_admissions, 0, "a clear caches nothing");

    // Frame 1 moves the spot so partial damage must repaint the vacated 0.3 background.
    let frame1 = point_three_page_with_spot(120.0);
    renderer.scene_mut().describe(&frame1);
    support::draw_settled(&mut renderer, |renderer| {
        renderer.render_swapchain_image_for_tests(&swapchain_tex, &swapchain_view, 0, 2, true)
    })
    .expect("partial frame 1 renders");
    let partial_stats = renderer.last_frame_stats().expect("partial frame 1 stats");
    drop(renderer);
    assert!(
        matches!(partial_stats.damage, FrameDamage::Part(rects) if !rects.rects().is_empty())
            && partial_stats.repainted_pixels > 0
            && partial_stats.repainted_pixels < page,
        "moving the spot must repaint a non-empty partial window: {partial_stats:?}"
    );
    let partial_pixels = support::read_texture(&device, &queue, &swapchain_tex);

    // Full frame of the exact same frame 1 scene on a fresh renderer clears the page.
    reference.scene_mut().describe(&frame1);
    let full = reference
        .capture_frame_with_scale(FRAME_WIDTH, FRAME_HEIGHT, 1.0)
        .expect("full frame 1 captures");
    let full_stats = reference.last_frame_stats().expect("full frame 1 stats");
    assert_eq!(
        full_stats.repainted_pixels, page,
        "full frame 1 must repaint the whole page: {full_stats:?}"
    );
    assert!(
        full_stats.shape_fill_pixels > 0 && full_stats.shape_fill_pixels < page / 2,
        "full frame 1 must clear the 0.3 page fill: {} pixels shaded",
        full_stats.shape_fill_pixels
    );

    support::assert_bytes_within(
        "0.3 page fill full vs partial frame",
        FRAME_WIDTH,
        &partial_pixels,
        &full.pixels,
        0,
    );
    let vacated = ((60 * FRAME_WIDTH + 70) * 4) as usize;
    assert_eq!(
        &partial_pixels[vacated..vacated + 4],
        &[77, 77, 77, 255],
        "vacated 0.3 background in partial frame must match the round-half-up clear byte 77"
    );
}

#[test]
fn a_changed_stop_colour_misses_and_is_readmitted_with_the_new_bytes() {
    let Some(mut pair) = Pair::new() else {
        return;
    };
    assert_cold_then_warm(&mut pair, "before the change", Spec::of(First::Radial), 1.0);
    let changed = Spec::of(First::OtherRadial);
    let (miss, _) = pair.frame("changed colour", changed, 5, 1.0);
    assert_eq!(
        prefix_hits(&miss),
        0,
        "a changed stop colour must not hit the old entry"
    );
    assert!(
        miss.layer_cache_misses_by_kind[PREFIX_KIND] >= 1,
        "the changed prefix is a miss"
    );
    assert_eq!(
        miss.prefix_admissions, 0,
        "a key seen once is watched, not admitted"
    );
    let (readmit, _) = pair.frame("changed colour", changed, 6, 1.0);
    assert_eq!(
        readmit.prefix_admissions, 1,
        "the new key admits on its second frame"
    );
    let (warm, _) = pair.frame("changed colour", changed, 7, 1.0);
    assert_eq!(prefix_hits(&warm), 1, "the new bytes are served afterwards");
}

#[test]
fn fills_that_are_not_provably_opaque_plain_rects_on_whole_pixels_are_never_cached() {
    let Some(mut pair) = Pair::new() else {
        return;
    };
    assert_never_admitted(
        &mut pair,
        "translucent stop",
        Spec::of(First::TranslucentStop),
        1.0,
    );
    assert_never_admitted(
        &mut pair,
        "repeated tile",
        Spec::of(First::RepeatedTile),
        1.0,
    );
    assert_never_admitted(&mut pair, "stroked", Spec::of(First::Stroked), 1.0);
    assert_never_admitted(&mut pair, "rounded", Spec::of(First::Rounded), 1.0);
    assert_never_admitted(
        &mut pair,
        "fractional edge",
        Spec::of(First::FractionalEdge),
        1.0,
    );
    assert_never_admitted(
        &mut pair,
        "not the first record",
        Spec::of(First::Circle),
        1.0,
    );
    assert_never_admitted(
        &mut pair,
        "translucent layer",
        Spec {
            alpha: 0.9,
            ..Spec::of(First::Radial)
        },
        1.0,
    );
    assert_never_admitted(
        &mut pair,
        "an effect composited beneath the prefix",
        Spec {
            effect_beneath: true,
            ..Spec::of(First::Radial)
        },
        1.0,
    );
}

fn overlay_radial(blue: u8, alpha: u8) -> Brush {
    radial(
        vec![
            (0.0, Color::from_rgba_u8(40, 120, blue, alpha)),
            (1.0, Color::from_rgba_u8(40, 120, blue, 0)),
        ],
        TileMode::Clamp,
    )
}

fn draw_stacked_prefix(scope: &mut DrawScopeDefault<'_>, layer: Rect, first: First, phase: u32) {
    let dark = Color::from_rgb_u8(4, 4, 10);
    match first {
        First::StackedGradients { overlay_blue } => {
            scope.draw_rect(Brush::vertical_gradient(
                vec![
                    Color::from_rgb_u8(24, 28, 48),
                    Color::from_rgb_u8(14, 18, 36),
                ],
                0.0,
                layer.height,
            ));
            scope.draw_rect(overlay_radial(overlay_blue, 70));
        }
        First::SolidWithGradientOverlay => {
            scope.draw_rect(Brush::solid(Color::from_rgb_u8(16, 18, 28)));
            scope.draw_rect(overlay_radial(255, 80));
        }
        First::GradientWithPartialOverlay => {
            scope.draw_rect(radial(stops(dark), TileMode::Clamp));
            let half = Rect {
                x: 10.0,
                y: 10.0,
                width: layer.width * 0.5,
                height: layer.height * 0.5,
            };
            scope.draw_rect_at(half, overlay_radial(255, 90));
        }
        First::GradientWithSolidOverlay => {
            scope.draw_rect(radial(stops(dark), TileMode::Clamp));
            let alpha = 20 + (phase % 5) as u8 * 10;
            scope.draw_rect(Brush::solid(Color::from_rgba_u8(255, 255, 255, alpha)));
        }
        _ => {}
    }
}

fn warm_stacked(pair: &mut Pair, label: &str, first: First) -> RenderStatsSnapshot {
    let spec = Spec {
        stars: 0,
        ..Spec::of(first).covering_page()
    };
    let (first_stats, _) = pair.frame(label, spec, 0, 1.0);
    assert_eq!(
        first_stats.prefix_admissions, 0,
        "{label}: frame 0 observes"
    );
    let (second_stats, _) = pair.frame(label, spec, 1, 1.0);
    assert_eq!(second_stats.prefix_admissions, 1, "{label}: frame 1 admits");
    pair.frame(label, spec, 2, 1.0).0
}

#[test]
fn stacked_full_extent_gradients_are_cached_together_byte_for_byte() {
    let Some(mut pair) = Pair::new() else {
        return;
    };
    let warm = warm_stacked(
        &mut pair,
        "stacked gradients",
        First::StackedGradients { overlay_blue: 255 },
    );
    assert_eq!(
        prefix_hits(&warm),
        1,
        "stacked full-extent gradients should reuse one cached prefix",
    );
    assert_eq!(
        warm.shape_passes, 0,
        "overlay radial gradient should be folded into the cached prefix",
    );
    let changed_spec = Spec {
        stars: 0,
        ..Spec::of(First::StackedGradients { overlay_blue: 120 }).covering_page()
    };
    let (changed, _) = pair.frame("stacked gradients changed", changed_spec, 3, 1.0);
    assert_eq!(
        prefix_hits(&changed),
        0,
        "changing an overlay stop color must miss the cached prefix",
    );
}

#[test]
fn stacked_prefix_caches_solid_base_with_gradient_and_leaves_partial_or_solid_overlays_out() {
    let cases = [
        ("solid plus gradient", First::SolidWithGradientOverlay, 0),
        (
            "gradient plus partial overlay",
            First::GradientWithPartialOverlay,
            1,
        ),
        (
            "gradient plus animated solid overlay",
            First::GradientWithSolidOverlay,
            1,
        ),
    ];
    for (label, first, expected_shapes) in cases {
        let Some(mut pair) = Pair::new() else {
            return;
        };
        let warm = warm_stacked(&mut pair, label, first);
        assert_eq!(
            prefix_hits(&warm),
            1,
            "{label}: should reuse the cached prefix on the third frame",
        );
        assert_eq!(
            warm.shape_passes, expected_shapes,
            "{label}: unexpected remaining shape passes",
        );
    }
}
