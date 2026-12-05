// Public regression tests for retained flat-subtree isolation:
// 1. An isolated overlay prepared after a root retained miss must never stay
//    cached blank on the retry.
// 2. A ready retainable span beside a pending sibling must promote on its own
//    readiness instead of allocating and discarding its buffers.

use cranpose_core::{MutableState, NodeId, mutableStateOf};
use cranpose_render_common::{
    Renderer,
    graph::{CachePolicy, LayerNode, ProjectiveTransform, RenderNode},
};
use cranpose_ui::{
    Color, Column, ColumnSpec, Modifier, Row, RowSpec, Size,
    widgets::{Box, BoxSpec},
};
use cranpose_ui_graphics::{Brush, Rect};

use crate::{
    retained_full_repaint_cases::{
        CaseHarness, FORMAT, Mode, cold_pixels, cold_renderer, solid_tile_block,
    },
    support,
};

fn isolated_overlay((width, height): (u32, u32)) -> LayerNode {
    let mut card = support::layer_node(
        Some(NodeId(9001)),
        140.0,
        90.0,
        vec![
            support::solid_rect(
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 140.0,
                    height: 90.0,
                },
                Color(0.95, 0.85, 0.15, 1.0),
            ),
            support::solid_rect(
                Rect {
                    x: 20.0,
                    y: 16.0,
                    width: 100.0,
                    height: 58.0,
                },
                Color(0.10, 0.90, 0.30, 1.0),
            ),
        ],
    );
    card.transform_to_parent = ProjectiveTransform::translation(48.0, 40.0);
    card.graphics_layer.alpha = 0.85;
    card.cache_policy = CachePolicy::Offscreen;
    support::layer_node(
        None,
        width as f32,
        height as f32,
        vec![RenderNode::Layer(Box::new(card))],
    )
}

// P1: A root retained miss before any pass still lets overlay preparation run
// when unguarded; any isolated overlay that enters `layer_cache` undrawn must
// never be reused blank on the retry.
#[test]
fn isolated_overlay_after_root_miss_renders_exact_pixels() {
    let (_lock, renderer) = match support::headless_renderer_parts_with_display_format(FORMAT) {
        Ok(parts) => parts,
        Err(error) => {
            eprintln!("skipping isolated-overlay root-miss test: {error}");
            return;
        }
    };
    let size = (280, 200);
    #[derive(Clone, Copy)]
    struct State {
        tick: MutableState<u32>,
        show_opaque: MutableState<bool>,
    }
    let init = || State {
        tick: mutableStateOf(0u32),
        show_opaque: mutableStateOf(false),
    };
    let body = |state: State| {
        let tick = state.tick.get();
        let opaque = state.show_opaque.get();
        Box(
            Modifier::empty().fill_max_size().padding(8.0),
            BoxSpec::default(),
            move || {
                Box(Modifier::empty(), BoxSpec::default(), || {
                    solid_tile_block(9, 16, (14.0, 14.0), Color(0.85, 0.12, 0.12, 0.72), '\0');
                });
                let cover = if opaque {
                    Color(0.12, 0.30, 0.90, 1.0)
                } else {
                    Color(0.12, 0.30, 0.90, 0.05 + 0.01 * (tick % 3) as f32)
                };
                Box(
                    Modifier::empty()
                        .size(Size::new(200.0, 110.0))
                        .background(cover),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    };

    let mut harness = CaseHarness::new(renderer, size, init, body);
    let (_, frame0_stats) = harness.step(Mode::Full);
    harness.state.tick.set(1);
    let _ = harness.step(Mode::Full);
    harness.state.tick.set(2);
    let (_, cached_stats) = harness.step(Mode::Full);
    assert!(
        cached_stats.upload_bytes * 4 < frame0_stats.upload_bytes,
        "root solid chunk must be cached before miss: frame0={} cached={}",
        frame0_stats.upload_bytes,
        cached_stats.upload_bytes,
    );

    // Trigger a root PassDepth::Off -> PassDepth::On miss before any pass
    // records while introducing an isolated cached overlay in the same frame.
    harness
        .shell
        .renderer()
        .set_overlay_tree(Some(isolated_overlay(size)));
    harness.state.show_opaque.set(true);
    let (retried_px, _) = harness.step(Mode::Full);

    let mut cold = CaseHarness::new(
        cold_renderer(support::device::Pipelines::Inline),
        size,
        init,
        body,
    );
    cold.shell
        .renderer()
        .set_overlay_tree(Some(isolated_overlay(size)));
    cold.state.tick.set(2);
    cold.state.show_opaque.set(true);
    let (cold_px, _) = cold.step(Mode::Full);

    support::assert_same_bytes(
        "isolated overlay after root retained miss vs cold",
        size.0,
        &retried_px,
        &cold_px,
    );
}

// P2: A ready retainable span beside an unrelated pending sibling in the same
// pass must promote into the retained cache on its own readiness instead of
// allocating buffers and throwing them away.
#[test]
fn ready_span_beside_pending_sibling_promotes_without_recompilation() {
    let (_lock, renderer) =
        match support::headless_renderer_parts_compiling_in_background_for(FORMAT) {
            Ok(parts) => parts,
            Err(error) => {
                eprintln!("skipping ready-span beside pending-sibling test: {error}");
                return;
            }
        };
    let size = (320, 260);
    let init = || mutableStateOf(false);
    let body = |show_mixed: MutableState<bool>| {
        let mixed = show_mixed.get();
        Column(
            Modifier::empty()
                .fill_max_size()
                .background(Color(0.08, 0.09, 0.12, 1.0))
                .padding(6.0),
            ColumnSpec::default(),
            move || {
                if !mixed {
                    solid_tile_block(9, 16, (14.0, 12.0), Color(0.75, 0.25, 0.20, 1.0), '\0');
                } else {
                    // Ready span: uses only the already-compiled solid shape
                    // paint and interior pipelines.
                    Box(Modifier::empty(), BoxSpec::default(), || {
                        solid_tile_block(9, 16, (14.0, 12.0), Color(0.20, 0.65, 0.35, 1.0), '\0');
                    });
                    // Pending siblings in the same pass: gradient pipelines
                    // that have never been requested yet.
                    Row(Modifier::empty(), RowSpec::default(), || {
                        Box(
                            Modifier::empty()
                                .size(Size::new(64.0, 32.0))
                                .rounded_corners(6.0)
                                .draw_behind(|scope| {
                                    scope.draw_rect(Brush::linear_gradient(vec![
                                        Color(0.9, 0.3, 0.2, 1.0),
                                        Color(0.2, 0.4, 0.9, 1.0),
                                    ]));
                                }),
                            BoxSpec::default(),
                            || {},
                        );
                        Box(
                            Modifier::empty()
                                .size(Size::new(64.0, 32.0))
                                .rounded_corners(8.0)
                                .draw_behind(|scope| {
                                    scope.draw_rect(Brush::radial_gradient(
                                        vec![
                                            Color(0.2, 0.85, 0.4, 1.0),
                                            Color(0.85, 0.7, 0.1, 1.0),
                                        ],
                                        cranpose_ui_graphics::Point { x: 32.0, y: 16.0 },
                                        32.0,
                                    ));
                                }),
                            BoxSpec::default(),
                            || {},
                        );
                    });
                }
            },
        );
    };

    // Phase 1: settle on opaque solid tiles so solid paint + interior
    // pipelines are exact-ready and depth is open.
    let mut harness = CaseHarness::new(renderer, size, init, body);
    let _ = harness.step(Mode::Full);
    support::wait_for_background_compiler_idle();
    for _ in 0..3 {
        let _ = harness.step(Mode::Full);
    }

    // Phase 2 (Frame N): reveal the ready solid span beside pending gradient
    // siblings in the same pass.
    harness.state.set(true);
    let (_, transition_stats) = harness.step(Mode::Full);
    assert!(
        transition_stats.shape_pipeline_fallback_draws > 0
            || transition_stats.placeholder_draws > 0,
        "pending gradient siblings must draw stand-ins on the transition frame: \
         fallback={} placeholder={}",
        transition_stats.shape_pipeline_fallback_draws,
        transition_stats.placeholder_draws,
    );

    // Phase 3 (Frame N+1): once the sibling pipelines land, the ready span
    // promoted on Frame N must replay immediately from cache instead of
    // re-uploading its geometry.
    support::wait_for_background_compiler_idle();
    let (next_px, next_stats) = harness.step(Mode::Full);
    let (cold_px, _) = cold_pixels(size, init, body, |s| s.set(true));
    support::assert_same_bytes(
        "ready span beside pending sibling on frame N+1 vs cold",
        size.0,
        &next_px,
        &cold_px,
    );
    assert!(
        next_stats.upload_bytes * 4 < transition_stats.upload_bytes,
        "ready span should stay promoted from frame N and replay on frame N+1: \
         transition={} next={}",
        transition_stats.upload_bytes,
        next_stats.upload_bytes,
    );
}
