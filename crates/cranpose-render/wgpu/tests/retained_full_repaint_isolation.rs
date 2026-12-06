// Public regression tests for retained flat-subtree isolation:
// 1. An isolated overlay prepared after a root retained miss must never stay
//    cached blank on the retry.
// 2. A ready retainable span beside a pending sibling must promote on its own
//    readiness instead of allocating and discarding its buffers.

use std::sync::Arc;

use cranpose_core::{MutableState, NodeId, mutableStateOf};
use cranpose_render_common::{
    Renderer,
    graph::{CachePolicy, LayerNode, ProjectiveTransform, RenderNode},
};
use cranpose_render_wgpu::WgpuRenderer;
use cranpose_ui::{
    Color, Column, ColumnSpec, GraphicsLayer, Modifier, Row, RowSpec, Size, Text, TextStyle,
    composable,
    text::{SpanStyle, TextUnit},
    widgets::{Box, BoxSpec},
};
use cranpose_ui_graphics::{
    Brush, CompositingStrategy, Rect, RenderEffect, RuntimeShader, SubstrateSpec,
};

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
    harness.step(Mode::Full);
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
    harness.step(Mode::Full);
    support::wait_for_background_compiler_idle();
    for _ in 0..3 {
        harness.step(Mode::Full);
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

fn broken_chained_substrate_effect() -> RenderEffect {
    let mut shader = RuntimeShader::new("this is intentionally invalid wgsl");
    shader.set_substrates(&[SubstrateSpec::Mean]);
    RenderEffect::Chain {
        first: Arc::new(RenderEffect::offset(0.0, 0.0)),
        second: Arc::new(RenderEffect::runtime_shader(shader)),
    }
}

#[composable]
fn root_miss_tiles(tick: MutableState<u32>, show_opaque: MutableState<bool>) {
    let tick = tick.get();
    let opaque = show_opaque.get();
    // Translucent flat chunk cached at PassDepth::Off during warmup.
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
}

#[composable]
fn isolated_card_slot(show_card: MutableState<bool>) {
    // Isolated offscreen foreground layer resolved before the trailing
    // backdrop flush; its own composable scope stays un-recomposed when the
    // sibling backdrop toggles on the recovery frame.
    if show_card.get() {
        Box(
            Modifier::empty()
                .size(Size::new(140.0, 90.0))
                .graphics_layer(|| GraphicsLayer {
                    alpha: 0.85,
                    compositing_strategy: CompositingStrategy::Offscreen,
                    ..GraphicsLayer::default()
                })
                .background(Color(0.95, 0.85, 0.15, 1.0))
                .padding(14.0),
            BoxSpec::default(),
            || {
                Box(
                    Modifier::empty()
                        .size(Size::new(96.0, 52.0))
                        .background(Color(0.10, 0.90, 0.30, 1.0)),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    }
}

#[composable]
fn failing_backdrop_slot(broken_backdrop: MutableState<bool>) {
    // Trailing backdrop forces a root flush (triggering the retained miss on
    // PassDepth::Off -> On) and fails with a chained-substrate shader compile
    // error via `?`.
    if broken_backdrop.get() {
        Box(
            Modifier::empty()
                .size(Size::new(80.0, 40.0))
                .backdrop_effect(broken_chained_substrate_effect()),
            BoxSpec::default(),
            || {},
        );
    }
}

// P1 (#2762): A later layer error after a retained miss aborts the frame
// before submission. Any isolated offscreen surface prepared earlier in that
// frame must never remain cached blank for the next frame.
#[test]
fn layer_error_after_retained_miss_keeps_isolated_layer_uncached_for_retry() {
    let (_lock, renderer) = match support::headless_renderer_parts_with_display_format(FORMAT) {
        Ok(parts) => parts,
        Err(error) => {
            eprintln!("skipping layer-error-after-miss retained test: {error}");
            return;
        }
    };
    let size = (280, 220);
    #[derive(Clone, Copy)]
    struct State {
        tick: MutableState<u32>,
        show_opaque: MutableState<bool>,
        show_card: MutableState<bool>,
        broken_backdrop: MutableState<bool>,
    }
    let init = || State {
        tick: mutableStateOf(0u32),
        show_opaque: mutableStateOf(false),
        show_card: mutableStateOf(false),
        broken_backdrop: mutableStateOf(false),
    };
    let body = |state: State| {
        Box(
            Modifier::empty().fill_max_size().padding(8.0),
            BoxSpec::default(),
            move || {
                root_miss_tiles(state.tick, state.show_opaque);
                isolated_card_slot(state.show_card);
                failing_backdrop_slot(state.broken_backdrop);
            },
        );
    };

    let mut harness = CaseHarness::new(renderer, size, init, body);
    let (_, frame0_stats) = harness.step(Mode::Full);
    harness.state.tick.set(1);
    harness.step(Mode::Full);
    harness.state.tick.set(2);
    let (_, cached_stats) = harness.step(Mode::Full);
    assert!(
        cached_stats.upload_bytes * 4 < frame0_stats.upload_bytes,
        "root solid chunk must be cached before miss + layer error: frame0={} cached={}",
        frame0_stats.upload_bytes,
        cached_stats.upload_bytes,
    );

    // Fault frame: isolated card enters staging, root flush misses on depth
    // transition, and the trailing backdrop returns an error before submit.
    harness.state.show_opaque.set(true);
    harness.state.show_card.set(true);
    harness.state.broken_backdrop.set(true);
    let fault = harness.try_step(Mode::Full);
    assert!(
        fault.is_err(),
        "failing chained substrate shader must return an error instead of being masked"
    );

    // Recovery frame: drop the failing backdrop while keeping the isolated card
    // untouched. The card must render fresh with exact pixels, never reusing a
    // blank entry from the unsubmitted fault frame.
    harness.state.broken_backdrop.set(false);
    let (recovered_px, _) = harness.step(Mode::Full);
    let (cold_px, _) = cold_pixels(size, init, body, |s| {
        s.tick.set(2);
        s.show_opaque.set(true);
        s.show_card.set(true);
        s.broken_backdrop.set(false);
    });
    support::assert_same_bytes(
        "isolated layer after retained miss + layer error vs cold",
        size.0,
        &recovered_px,
        &cold_px,
    );
}

fn uniform_renderer(pipelines: support::device::Pipelines) -> Result<WgpuRenderer, String> {
    let device = support::device::HeadlessDevice::request(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        "Retained Uniform Subchunk Device",
    )?
    .without(wgpu::DownlevelFlags::VERTEX_STORAGE);
    let mut renderer = WgpuRenderer::new(&[support::TEST_FONT]);
    device.attach(&mut renderer, FORMAT, pipelines);
    Ok(renderer)
}

fn multi_subchunk_body(show_multi: MutableState<bool>) {
    let multi = show_multi.get();
    Column(
        Modifier::empty()
            .fill_max_size()
            .background(Color(0.08, 0.09, 0.12, 1.0))
            .padding(4.0),
        ColumnSpec::default(),
        move || {
            if !multi {
                solid_tile_block(9, 16, (14.0, 12.0), Color(0.25, 0.45, 0.75, 1.0), '\0');
            } else {
                // Single flat retainable span: 16 rows of 32 tiles each
                // (block_stride(32) == 16 so collect groups all 16 rows into
                // ONE RetainedSpan of 512 shapes). Rows 0..15 hold 480 ready
                // solid shapes (closing Subchunk 0 at 256 shapes and opening
                // Subchunk 1); row 15 ends with 8 cold rounded linear-gradient
                // shapes inside that same span.
                Column(Modifier::empty(), ColumnSpec::default(), || {
                    for r in 0..16usize {
                        Row(Modifier::empty(), RowSpec::default(), move || {
                            for c in 0..32usize {
                                if r == 15 && c >= 24 {
                                    let t = (c - 24) as f32 / 8.0;
                                    let c0 = Color(0.9 - 0.5 * t, 0.25 + 0.4 * t, 0.2, 1.0);
                                    let c1 = Color(0.2, 0.4, 0.85 - 0.3 * t, 1.0);
                                    Box(
                                        Modifier::empty()
                                            .size(Size::new(10.0, 10.0))
                                            .rounded_corners(3.0)
                                            .draw_behind(move |scope| {
                                                scope.draw_rect(Brush::linear_gradient(vec![
                                                    c0, c1,
                                                ]));
                                            }),
                                        BoxSpec::default(),
                                        || {},
                                    );
                                } else {
                                    let shade = ((r + c) % 4) as f32 * 0.04;
                                    let fill = Color(
                                        (0.20 + shade).min(1.0),
                                        (0.60 + shade * 0.5).min(1.0),
                                        0.35,
                                        1.0,
                                    );
                                    Box(
                                        Modifier::empty()
                                            .size(Size::new(10.0, 10.0))
                                            .background(fill),
                                        BoxSpec::default(),
                                        || {},
                                    );
                                }
                            }
                        });
                    }
                });
            }
        },
    );
}

// P2 (#2762): In a multi-subchunk span (uniform-buffer chunks hold 256 shapes
// each), a cold pipeline in a later subchunk must not discard GPU buffers
// uploaded for earlier ready subchunks or re-upload their geometry.
#[test]
fn cold_pipeline_after_staged_subchunk_allocates_no_discarded_retained_buffers() {
    let _lock = support::gpu_test_lock();
    let renderer = match uniform_renderer(support::device::Pipelines::Background) {
        Ok(renderer) => renderer,
        Err(error) => {
            eprintln!("skipping cold-pipeline-after-subchunk retained test: {error}");
            return;
        }
    };
    let cold_bg_renderer = match uniform_renderer(support::device::Pipelines::Background) {
        Ok(renderer) => renderer,
        Err(error) => {
            eprintln!("skipping cold-pipeline-after-subchunk baseline device: {error}");
            return;
        }
    };
    let cold_inline_renderer = match uniform_renderer(support::device::Pipelines::Inline) {
        Ok(renderer) => renderer,
        Err(error) => {
            eprintln!("skipping cold-pipeline-after-subchunk inline device: {error}");
            return;
        }
    };
    let size = (380, 380);
    let init = || mutableStateOf(false);

    // Baseline: cold background renderer (retained_ready == false on frame 0),
    // which never attempts retained compilation and uploads the span once.
    let mut cold_bg = CaseHarness::new(cold_bg_renderer, size, init, multi_subchunk_body);
    cold_bg.state.set(true);
    let (_, cold_bg_stats) = cold_bg.step(Mode::Full);
    support::wait_for_background_compiler_idle();
    drop(cold_bg);

    // Phase 1: settle solid pipelines so `retained_ready == true` and the
    // first subchunk of the revealed span has exact-ready pipelines.
    let mut harness = CaseHarness::new(renderer, size, init, multi_subchunk_body);
    harness.step(Mode::Full);
    support::wait_for_background_compiler_idle();
    for _ in 0..3 {
        harness.step(Mode::Full);
    }

    // Phase 2: reveal the multi-subchunk span while the gradient pipeline is
    // cold. Earlier subchunks must stay staged CPU-side and demote into the
    // ordinary arena without uploading and discarding retained subchunk buffers.
    harness.state.set(true);
    let (_, transition_stats) = harness.step(Mode::Full);
    assert!(
        transition_stats.upload_writes <= cold_bg_stats.upload_writes + 2,
        "cold pipeline in a later subchunk uploaded and discarded earlier retained subchunks: \
         transition_writes={} cold_bg_writes={}",
        transition_stats.upload_writes,
        cold_bg_stats.upload_writes,
    );
    assert!(
        transition_stats.upload_bytes <= cold_bg_stats.upload_bytes + 4096,
        "cold pipeline in a later subchunk duplicated upload bytes: \
         transition_bytes={} cold_bg_bytes={}",
        transition_stats.upload_bytes,
        cold_bg_stats.upload_bytes,
    );

    // Phase 3: once the gradient pipeline lands, the span compiles cleanly,
    // matches a cold inline uniform reference, and replays from cache.
    support::wait_for_background_compiler_idle();
    for _ in 0..3 {
        harness.step(Mode::Full);
    }
    let (settled_px, settled_stats) = harness.step(Mode::Full);
    let mut cold_inline = CaseHarness::new(cold_inline_renderer, size, init, multi_subchunk_body);
    cold_inline.state.set(true);
    let (cold_px, cold_stats) = cold_inline.step(Mode::Full);
    support::assert_same_bytes(
        "multi-subchunk span after gradient pipeline lands vs cold",
        size.0,
        &settled_px,
        &cold_px,
    );
    assert!(
        settled_stats.upload_bytes * 4 < cold_stats.upload_bytes,
        "settled multi-subchunk span should replay from cache: settled={} cold={}",
        settled_stats.upload_bytes,
        cold_stats.upload_bytes,
    );
}

fn long_text_rows(alt_bg: bool) {
    // 72 non-overlapping rows x (Box + 96-glyph Text) = 144 items >=
    // MIN_CHUNK_ITEMS, every Text above RETAINED_TEXT_GLYPH_RUN_MIN_QUADS (64).
    // Flipping `alt_bg` on Frame 1 changes row 0's box color so the span must
    // recompile while `glyph_run_cache` already holds all 72 long-text entries.
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        for row in 0..72u32 {
            let shade = (row % 4) as f32 * 0.03;
            let bg = if row == 0 && alt_bg {
                Color(0.22, 0.24, 0.34, 1.0)
            } else {
                Color(0.14 + shade, 0.18 + shade, 0.25, 1.0)
            };
            Box(
                Modifier::empty()
                    .size(Size::new(580.0, 10.0))
                    .background(bg),
                BoxSpec::default(),
                move || {
                    Text(
                        format!(
                            "Row{row:02}:ABCDEFGHIJKLMNOPQRSTUVWX0123456789abcdefghij\
                             klmnopqrstuvwxyz0123456789RetainedLongText"
                        ),
                        Modifier::empty(),
                        TextStyle {
                            span_style: SpanStyle {
                                font_size: TextUnit::Sp(6.0),
                                color: Some(Color(0.92, 0.94, 0.98, 1.0)),
                                ..Default::default()
                            },
                            ..TextStyle::default()
                        },
                    );
                },
            );
        }
    });
}

// P2 (#2762): Text runs with 64 or more glyphs inside a retained span must
// compile into the retained chunk instead of emitting an external retained
// glyph run that rejects the span on every full repaint.
#[test]
fn long_text_runs_inside_retained_span_cache_and_replay_exact_pixels() {
    let (_lock, renderer) = match support::headless_renderer_parts_with_display_format(FORMAT) {
        Ok(parts) => parts,
        Err(error) => {
            eprintln!("skipping long-text retained test: {error}");
            return;
        }
    };
    let size = (600, 760);
    #[derive(Clone, Copy)]
    struct State {
        tick: MutableState<u32>,
        alt_bg: MutableState<bool>,
    }
    let init = || State {
        tick: mutableStateOf(0u32),
        alt_bg: mutableStateOf(false),
    };
    let body = |state: State| {
        let badge_tick = state.tick.get();
        let alt_bg = state.alt_bg.get();
        Column(
            Modifier::empty()
                .fill_max_size()
                .background(Color(0.08, 0.09, 0.12, 1.0))
                .padding(4.0),
            ColumnSpec::default(),
            move || {
                let badge = Color(0.25 + 0.05 * (badge_tick % 5) as f32, 0.55, 0.85, 1.0);
                Box(
                    Modifier::empty()
                        .size(Size::new(64.0, 10.0))
                        .background(badge),
                    BoxSpec::default(),
                    || {},
                );
                long_text_rows(alt_bg);
            },
        );
    };

    let mut harness = CaseHarness::new(renderer, size, init, body);
    let (_, frame0_stats) = harness.step(Mode::Full);
    harness.state.alt_bg.set(true);
    harness.step(Mode::Full);
    harness.state.tick.set(1);
    harness.step(Mode::Full);
    harness.state.tick.set(2);
    let (cached_px, cached_stats) = harness.step(Mode::Full);
    let (cold_px, _) = cold_pixels(size, init, body, |s| {
        s.alt_bg.set(true);
        s.tick.set(2);
    });
    support::assert_same_bytes(
        "long-text retained full repaint vs cold",
        size.0,
        &cached_px,
        &cold_px,
    );
    assert!(
        cached_stats.upload_bytes <= 4096
            && cached_stats.upload_bytes * 4 < frame0_stats.upload_bytes,
        "long-text retained span must cache and replay instead of re-preparing every full repaint: \
         frame0={} cached={}",
        frame0_stats.upload_bytes,
        cached_stats.upload_bytes,
    );
    assert!(
        cached_stats.draw_calls <= 8,
        "long-text retained span should coalesce glyphs into few draw calls: draws={}",
        cached_stats.draw_calls,
    );
}

#[composable]
fn second_isolated_card_slot(show_card: MutableState<bool>) {
    if show_card.get() {
        Box(
            Modifier::empty()
                .offset(0.0, 104.0)
                .size(Size::new(140.0, 90.0))
                .graphics_layer(|| GraphicsLayer {
                    alpha: 0.78,
                    compositing_strategy: CompositingStrategy::Offscreen,
                    ..GraphicsLayer::default()
                })
                .background(Color(0.20, 0.45, 0.95, 1.0))
                .padding(14.0),
            BoxSpec::default(),
            || {
                Box(
                    Modifier::empty()
                        .size(Size::new(96.0, 52.0))
                        .background(Color(0.95, 0.30, 0.55, 1.0)),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    }
}

// P1 (#2763): A destroyed output texture makes `queue.submit` fail after
// isolated offscreen layers were staged. Those unwritten layers must roll back
// instead of committing blank entries, and an immediate retry through a valid
// output texture must match a cold render byte-for-byte.
#[test]
fn destroyed_output_texture_keeps_isolated_layer_uncached_for_retry() {
    let (_lock, renderer) = match support::headless_renderer_parts_with_display_format(FORMAT) {
        Ok(parts) => parts,
        Err(error) => {
            eprintln!("skipping destroyed-output-texture test: {error}");
            return;
        }
    };
    let size = (280, 220);
    #[derive(Clone, Copy)]
    struct State {
        show_first_card: MutableState<bool>,
        show_second_card: MutableState<bool>,
    }
    let init = || State {
        show_first_card: mutableStateOf(false),
        show_second_card: mutableStateOf(false),
    };
    let body = |state: State| {
        Box(
            Modifier::empty()
                .fill_max_size()
                .background(Color(0.08, 0.10, 0.14, 1.0))
                .padding(8.0),
            BoxSpec::default(),
            move || {
                solid_tile_block(9, 16, (14.0, 12.0), Color(0.25, 0.40, 0.65, 1.0), '\0');
                isolated_card_slot(state.show_first_card);
                second_isolated_card_slot(state.show_second_card);
            },
        );
    };

    let mut harness = CaseHarness::new(renderer, size, init, body);
    harness.step(Mode::Full);

    // Direct-root destroyed output texture: reveal an isolated offscreen card
    // and submit to a destroyed texture.
    harness.state.show_first_card.set(true);
    let (direct_destroyed, direct_view) = support::render_target(
        harness.device(),
        size.0,
        size.1,
        FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    direct_destroyed.destroy();
    let direct_err = harness.try_render_to(&direct_destroyed, &direct_view);
    assert!(
        direct_err.is_err(),
        "rendering through a destroyed direct output texture must report an error"
    );
    let errors_after_direct = harness.shell.renderer().device_error_count_for_tests();
    assert!(
        errors_after_direct >= 1,
        "destroyed direct output submission must record a device error"
    );

    // Immediate retry through a valid texture must draw the isolated card fresh
    // and match a cold render byte-for-byte.
    let (direct_retry_px, _) = harness.step(Mode::Full);
    let (cold_first_px, _) = cold_pixels(size, init, body, |s| {
        s.show_first_card.set(true);
    });
    support::assert_same_bytes(
        "retry after destroyed direct output texture vs cold",
        size.0,
        &direct_retry_px,
        &cold_first_px,
    );

    // Composition-root destroyed output texture (no COPY_DST, forcing
    // OutputStep::Convert into the destroyed texture after layer preparation).
    harness.state.show_second_card.set(true);
    let (comp_destroyed, comp_view) = support::render_target(
        harness.device(),
        size.0,
        size.1,
        FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    comp_destroyed.destroy();
    let comp_err = harness.try_render_to(&comp_destroyed, &comp_view);
    assert!(
        comp_err.is_err(),
        "rendering through a destroyed composition output texture must report an error"
    );
    assert!(
        harness.shell.renderer().device_error_count_for_tests() > errors_after_direct,
        "destroyed composition output submission must record a device error"
    );

    let (comp_retry_px, _) = harness.step(Mode::Full);
    let (cold_both_px, _) = cold_pixels(size, init, body, |s| {
        s.show_first_card.set(true);
        s.show_second_card.set(true);
    });
    support::assert_same_bytes(
        "retry after destroyed composition output texture vs cold",
        size.0,
        &comp_retry_px,
        &cold_both_px,
    );
}

// Two `WgpuRenderer` instances sharing one `Arc<wgpu::Device>` must keep
// isolated cache transactions, validation state, and error recovery.
#[test]
fn two_renderers_sharing_device_keep_isolated_caches_and_error_recovery() {
    let (_lock, renderer_a, renderer_b) =
        match support::headless_renderer_pair_on_shared_device(FORMAT) {
            Ok(parts) => parts,
            Err(error) => {
                eprintln!("skipping shared-device dual-renderer test: {error}");
                return;
            }
        };
    assert!(
        std::ptr::eq(
            renderer_a.try_device().expect("renderer A device"),
            renderer_b.try_device().expect("renderer B device"),
        ),
        "both renderers must share one wgpu::Device instance"
    );

    let size = (260, 210);
    let init_a = || mutableStateOf(false);
    let body_a = |show_card: MutableState<bool>| {
        Box(
            Modifier::empty()
                .fill_max_size()
                .background(Color(0.08, 0.11, 0.16, 1.0))
                .padding(8.0),
            BoxSpec::default(),
            move || {
                solid_tile_block(8, 12, (14.0, 12.0), Color(0.20, 0.45, 0.78, 1.0), '\0');
                isolated_card_slot(show_card);
            },
        );
    };
    let init_b = || mutableStateOf(false);
    let body_b = |show_card: MutableState<bool>| {
        Box(
            Modifier::empty()
                .fill_max_size()
                .background(Color(0.14, 0.10, 0.08, 1.0))
                .padding(8.0),
            BoxSpec::default(),
            move || {
                solid_tile_block(8, 12, (14.0, 12.0), Color(0.78, 0.42, 0.18, 1.0), '\0');
                second_isolated_card_slot(show_card);
            },
        );
    };

    let mut harness_a = CaseHarness::new(renderer_a, size, init_a, body_a);
    let mut harness_b = CaseHarness::new(renderer_b, size, init_b, body_b);
    harness_a.step(Mode::Full);
    harness_b.step(Mode::Full);

    // Trigger a destroyed-output submit failure on renderer A while staging its
    // isolated offscreen card.
    harness_a.state.set(true);
    let (destroyed, destroyed_view) = support::render_target(
        harness_a.device(),
        size.0,
        size.1,
        FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    destroyed.destroy();
    assert!(
        harness_a
            .try_render_to(&destroyed, &destroyed_view)
            .is_err(),
        "destroyed output texture on renderer A must fail submission"
    );

    // Renderer B on the same device stages and renders its own isolated card
    // cleanly while renderer A still has to retry.
    harness_b.state.set(true);
    let (pixels_b, _) = harness_b.step(Mode::Full);
    let (cold_b, _) = cold_pixels(size, init_b, body_b, |s| s.set(true));
    support::assert_same_bytes(
        "shared-device renderer B after renderer A failure vs cold",
        size.0,
        &pixels_b,
        &cold_b,
    );

    // Renderer A retries on a valid output texture and renders pixel-exact
    // without cached-blank corruption from its failed submit.
    let (pixels_a, _) = harness_a.step(Mode::Full);
    let (cold_a, _) = cold_pixels(size, init_a, body_a, |s| s.set(true));
    support::assert_same_bytes(
        "shared-device renderer A retry vs cold",
        size.0,
        &pixels_a,
        &cold_a,
    );
}
