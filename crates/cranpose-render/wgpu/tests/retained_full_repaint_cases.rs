// Public picture and metadata regression tests for retained flat-subtree
// chunks: depth-mode changes, cancelled-upload retries, bounded replacement
// metadata, pending-pipeline readiness, subtree moves, and clip/image edits.

use std::{cell::Cell, rc::Rc, time::Duration};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, mutableStateOf, remember, with_key};
use cranpose_render_wgpu::{FrameDamage, RenderStatsSnapshot, WgpuRenderer};
use cranpose_ui::{
    Color, Column, ColumnSpec, GraphicsLayer, Modifier, Row, RowSpec, Size, Text, TextStyle,
    composable,
    widgets::{Box, BoxSpec},
};
use cranpose_ui_graphics::{Brush, ImageBitmap, Rect};

use crate::support;

pub(super) const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const FRAME: Duration = Duration::from_nanos(16_666_667);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Full,
    SwapchainSeed,
    SwapchainKept,
}

pub(super) struct CaseHarness<S: Copy + 'static> {
    pub(super) shell: AppShell<WgpuRenderer>,
    pub(super) state: S,
    device: wgpu::Device,
    queue: wgpu::Queue,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
}

impl<S: Copy + 'static> CaseHarness<S> {
    pub(super) fn new(
        renderer: WgpuRenderer,
        (width, height): (u32, u32),
        init: impl Fn() -> S + 'static,
        body: impl Fn(S) + 'static,
    ) -> Self {
        let device = renderer.try_device().expect("device").clone();
        let queue = renderer.try_queue_for_tests().expect("queue").clone();
        let (texture, view) = support::render_target(
            &device,
            width,
            height,
            FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let slot = Rc::new(Cell::new(None::<S>));
        let capture = Rc::clone(&slot);
        let shell = AppShell::new_with_size_and_density(
            renderer,
            location_key(file!(), line!(), column!()),
            move || {
                let state = remember(&init).with(|s| *s);
                capture.set(Some(state));
                body(state);
            },
            (width, height),
            (width as f32, height as f32),
            1.0,
        );
        let state = slot.get().expect("case state initialized");
        Self {
            shell,
            state,
            device,
            queue,
            texture,
            view,
            width,
            height,
        }
    }

    pub(super) fn try_step(
        &mut self,
        mode: Mode,
    ) -> Result<(Vec<u8>, RenderStatsSnapshot), String> {
        self.shell.update_after_exact_interval(FRAME);
        match mode {
            Mode::Full => {
                support::render_drawn(self.shell.renderer(), &self.texture, &self.view)?;
            }
            Mode::SwapchainSeed | Mode::SwapchainKept => {
                self.shell
                    .renderer()
                    .render_swapchain_image_for_tests(
                        &self.texture,
                        &self.view,
                        0,
                        1,
                        mode == Mode::SwapchainKept,
                    )
                    .map_err(|error| format!("{error:?}"))?;
            }
        }
        let stats = self
            .shell
            .renderer()
            .last_frame_stats()
            .expect("frame stats");
        let pixels = support::read_texture(&self.device, &self.queue, &self.texture);
        Ok((pixels, stats))
    }

    pub(super) fn step(&mut self, mode: Mode) -> (Vec<u8>, RenderStatsSnapshot) {
        self.try_step(mode).expect("frame renders")
    }

    pub(super) fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub(super) fn try_render_to(
        &mut self,
        texture: &wgpu::Texture,
        view: &wgpu::TextureView,
    ) -> Result<(), String> {
        self.shell.update_after_exact_interval(FRAME);
        match self
            .shell
            .renderer()
            .render(texture, view, self.width, self.height)
        {
            Ok(cranpose_render_wgpu::PresentOutcome::Presented) => Ok(()),
            other => Err(format!("the frame ended {other:?}")),
        }
    }
}

pub(super) fn cold_renderer(pipelines: support::device::Pipelines) -> WgpuRenderer {
    let device = support::device::HeadlessDevice::request(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        "Retained Cases Reference Device",
    )
    .expect("reference device");
    let mut renderer = WgpuRenderer::new(&[support::TEST_FONT]);
    device.attach(&mut renderer, FORMAT, pipelines);
    renderer
}

pub(super) fn cold_pixels<S: Copy + 'static>(
    size: (u32, u32),
    init: impl Fn() -> S + 'static,
    body: impl Fn(S) + 'static,
    mutate: impl FnOnce(S),
) -> (Vec<u8>, RenderStatsSnapshot) {
    let mut harness = CaseHarness::new(
        cold_renderer(support::device::Pipelines::Inline),
        size,
        init,
        body,
    );
    mutate(harness.state);
    harness.step(Mode::Full)
}

#[composable]
pub(super) fn solid_tile_block(
    rows: usize,
    cols: usize,
    tile: (f32, f32),
    color: Color,
    label_prefix: char,
) {
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        for r in 0..rows {
            Row(Modifier::empty(), RowSpec::default(), move || {
                for c in 0..cols {
                    let shade = ((r + c) % 4) as f32 * 0.04;
                    let fill = Color(
                        (color.0 + shade).min(1.0),
                        (color.1 + shade * 0.5).min(1.0),
                        color.2,
                        color.3,
                    );
                    Box(
                        Modifier::empty()
                            .size(Size::new(tile.0, tile.1))
                            .background(fill),
                        BoxSpec::default(),
                        move || {
                            if label_prefix != '\0' && c == 0 {
                                Text(
                                    format!("{label_prefix}{r}"),
                                    Modifier::empty(),
                                    TextStyle::default(),
                                );
                            }
                        },
                    );
                }
            });
        }
    });
}

#[composable]
fn gradient_tile_block(rows: usize, cols: usize, tile: (f32, f32), alpha: f32, with_text: bool) {
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        for r in 0..rows {
            Row(Modifier::empty(), RowSpec::default(), move || {
                for c in 0..cols {
                    let t = (r * cols + c) as f32 / (rows * cols) as f32;
                    let c0 = Color(0.2 + 0.6 * t, 0.3, 0.85 - 0.5 * t, alpha);
                    let c1 = Color(0.15, 0.7 - 0.3 * t, 0.4 + 0.4 * t, alpha);
                    Box(
                        Modifier::empty()
                            .size(Size::new(tile.0, tile.1))
                            .rounded_corners(3.0)
                            .draw_behind(move |scope| {
                                scope.draw_rect(Brush::linear_gradient(vec![c0, c1]));
                            }),
                        BoxSpec::default(),
                        move || {
                            if with_text && c == 0 {
                                Text(format!("G{r}"), Modifier::empty(), TextStyle::default());
                            }
                        },
                    );
                }
            });
        }
    });
}

// P1 #1: A solid-colour chunk cached while depth is off records a zero depth
// span. When a later opaque sibling turns depth on, the chunk must recompile
// for depth instead of drawing its earlier translucent fills over the sibling.
#[test]
fn depth_mode_change_recompiles_cached_solid_chunk_behind_opaque_sibling() {
    let (_lock, renderer) = match support::headless_renderer_parts_with_display_format(FORMAT) {
        Ok(parts) => parts,
        Err(error) => {
            eprintln!("skipping depth-mode change retained test: {error}");
            return;
        }
    };
    let size = (260, 180);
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
                // Separate wrapper so changing `show_opaque` does not mutate
                // the solid chunk's parent. All fills start translucent so
                // Frame 0..1 run with PassDepth::Off.
                Box(Modifier::empty(), BoxSpec::default(), || {
                    solid_tile_block(9, 16, (14.0, 14.0), Color(0.85, 0.12, 0.12, 0.72), '\0');
                });
                let overlay_color = if opaque {
                    Color(0.12, 0.30, 0.90, 1.0)
                } else {
                    Color(0.12, 0.30, 0.90, 0.05 + 0.01 * (tick % 3) as f32)
                };
                // Later sibling covering the cached translucent chunk. Once
                // opaque, it switches the pass from PassDepth::Off to On.
                Box(
                    Modifier::empty()
                        .size(Size::new(200.0, 110.0))
                        .background(overlay_color),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    };

    let mut harness = CaseHarness::new(renderer, size, init, body);
    let (frame0, frame0_stats) = harness.step(Mode::Full);
    let (cold0, _) = cold_pixels(size, init, body, |_| {});
    support::assert_same_bytes("depth off frame 0 vs cold", size.0, &frame0, &cold0);

    // Advance one update without mutating the translucent chunk so it compiles
    // into the retained cache, then confirm replay skips its uploads.
    harness.state.tick.set(1);
    harness.step(Mode::Full);
    harness.state.tick.set(2);
    let (_, cached_stats) = harness.step(Mode::Full);
    assert!(
        cached_stats.upload_bytes * 4 < frame0_stats.upload_bytes,
        "translucent solid chunk must be cached before depth transition: \
         frame0={} cached={}",
        frame0_stats.upload_bytes,
        cached_stats.upload_bytes,
    );

    harness.state.show_opaque.set(true);
    let (frame1, _) = harness.step(Mode::Full);
    let (cold1, _) = cold_pixels(size, init, body, |s| {
        s.tick.set(2);
        s.show_opaque.set(true);
    });
    support::assert_same_bytes(
        "depth on after cached solid chunk vs cold",
        size.0,
        &frame1,
        &cold1,
    );
}

#[composable]
fn stored_run_box(color: Color) {
    Box(
        Modifier::empty()
            .size(Size::new(240.0, 48.0))
            .draw_behind(move |scope| {
                for i in 0..72u32 {
                    let x = (i % 12) as f32 * 20.0;
                    let y = (i / 12) as f32 * 8.0;
                    scope.draw_rect_at(
                        Rect {
                            x,
                            y,
                            width: 18.0,
                            height: 6.0,
                        },
                        Brush::solid(color),
                    );
                }
            }),
        BoxSpec::default(),
        || {},
    );
}

// P1 #2: A retained miss aborts the pass before submission. A stored-run update
// staged earlier in that same pass had its copies discarded and must re-upload
// on the retry instead of drawing stale buffers.
#[test]
fn cancelled_upload_retry_after_retained_miss_redraws_updated_stored_run() {
    let (_lock, renderer) = match support::headless_renderer_parts_with_display_format(FORMAT) {
        Ok(parts) => parts,
        Err(error) => {
            eprintln!("skipping cancelled-upload retry test: {error}");
            return;
        }
    };
    let size = (280, 240);
    #[derive(Clone, Copy)]
    struct State {
        tick: MutableState<u32>,
        green: MutableState<bool>,
        show_opaque: MutableState<bool>,
    }
    let init = || State {
        tick: mutableStateOf(0u32),
        green: mutableStateOf(false),
        show_opaque: mutableStateOf(false),
    };
    let body = |state: State| {
        let tick = state.tick.get();
        let green = state.green.get();
        let show_opaque = state.show_opaque.get();
        let run_color = if green {
            Color(0.10, 0.85, 0.25, 0.80)
        } else {
            Color(0.90, 0.15, 0.15, 0.80)
        };
        Column(
            Modifier::empty().fill_max_size().padding(6.0),
            ColumnSpec::default(),
            move || {
                // Stored run (>= 64 records in one DrawCommand) drawn BEFORE
                // the retained gradient chunk in the same render pass.
                stored_run_box(run_color);
                // Gradient retained chunk inside its own stable wrapper so
                // changing siblings keeps its parent unmutated (PassDepth::Off).
                Box(Modifier::empty(), BoxSpec::default(), || {
                    gradient_tile_block(9, 16, (14.0, 12.0), 0.75, false);
                });
                let bottom_color = if show_opaque {
                    Color(0.20, 0.35, 0.85, 1.0)
                } else {
                    Color(0.20, 0.35, 0.85, 0.05 + 0.01 * (tick % 3) as f32)
                };
                // Flips PassDepth::Off -> PassDepth::On when opaque so the
                // cached gradient chunk misses after the stored run staged its
                // update.
                Box(
                    Modifier::empty()
                        .size(Size::new(120.0, 40.0))
                        .background(bottom_color),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    };

    let mut harness = CaseHarness::new(renderer, size, init, body);
    // Warm and cache both the stored run (red) and the gradient chunk (depth off).
    let (frame0, frame0_stats) = harness.step(Mode::Full);
    let (cold0, _) = cold_pixels(size, init, body, |_| {});
    support::assert_same_bytes(
        "initial stored run + chunk vs cold",
        size.0,
        &frame0,
        &cold0,
    );
    harness.state.tick.set(1);
    harness.step(Mode::Full);
    harness.state.tick.set(2);
    let (_, cached_stats) = harness.step(Mode::Full);
    assert!(
        cached_stats.upload_bytes * 4 < frame0_stats.upload_bytes,
        "gradient chunk must be cached before miss: frame0={} cached={}",
        frame0_stats.upload_bytes,
        cached_stats.upload_bytes,
    );

    // Mutate the stored run from red -> green AND trigger a retained miss on
    // the gradient chunk in the exact same frame.
    harness.state.green.set(true);
    harness.state.show_opaque.set(true);
    let (retried, _) = harness.step(Mode::Full);
    let (cold1, _) = cold_pixels(size, init, body, |s| {
        s.tick.set(2);
        s.green.set(true);
        s.show_opaque.set(true);
    });
    support::assert_same_bytes(
        "retried frame after cancelled stored-run upload vs cold",
        size.0,
        &retried,
        &cold1,
    );
}

#[composable]
fn replacement_metadata_scene(epoch: u32, badge: u32) {
    Column(
        Modifier::empty()
            .fill_max_size()
            .background(Color(0.08, 0.09, 0.12, 1.0))
            .padding(6.0),
        ColumnSpec::default(),
        move || {
            // Flat row whose first child is replaced on every epoch via
            // `with_key`, followed by 127 static siblings and a trailing
            // mutating badge. Because the trailing badge mutates on Frame B,
            // the outer Column always descends into this Row and groups
            // children 0..128 with `first_record` = the epoch-keyed Box.
            // Only 1 child is removed and reinserted per epoch (well under
            // the journal's 256-entry limit), while `first_record` gets a
            // new RecordRef generation every epoch.
            Row(Modifier::empty(), RowSpec::default(), move || {
                with_key(&epoch, move || {
                    let tint = Color(0.2 + 0.05 * (epoch % 10) as f32, 0.45, 0.7, 1.0);
                    Box(
                        Modifier::empty().size(Size::new(2.0, 8.0)).background(tint),
                        BoxSpec::default(),
                        || {},
                    );
                });
                for c in 0..127u32 {
                    let shade = (c % 4) as f32 * 0.04;
                    Box(
                        Modifier::empty()
                            .size(Size::new(2.0, 8.0))
                            .background(Color(0.25 + shade, 0.42, 0.68, 1.0)),
                        BoxSpec::default(),
                        || {},
                    );
                }
                let bcol = Color(0.2 + 0.1 * (badge % 5) as f32, 0.6, 0.8, 1.0);
                Box(
                    Modifier::empty()
                        .size(Size::new(16.0, 12.0))
                        .background(bcol),
                    BoxSpec::default(),
                    || {},
                );
            });
            // Stable sibling chunk stays resident across replacements.
            solid_tile_block(9, 16, (10.0, 8.0), Color(0.22, 0.38, 0.55, 1.0), '\0');
        },
    );
}

// P2 #3: Repeatedly replacing a flat retainable subtree deletes removed
// `RecordRef` entries from `ShownChunks` instead of growing metadata without
// bound.
#[test]
fn repeated_subtree_replacements_keep_retained_metadata_bounded() {
    let (_lock, renderer) = match support::headless_renderer_parts_with_display_format(FORMAT) {
        Ok(parts) => parts,
        Err(error) => {
            eprintln!("skipping bounded metadata retained test: {error}");
            return;
        }
    };
    let size = (440, 340);
    #[derive(Clone, Copy)]
    struct State {
        epoch: MutableState<u32>,
        badge: MutableState<u32>,
    }
    let init = || State {
        epoch: mutableStateOf(0u32),
        badge: mutableStateOf(0u32),
    };
    let body = |state: State| {
        replacement_metadata_scene(state.epoch.get(), state.badge.get());
    };

    let mut harness = CaseHarness::new(renderer, size, init, body);
    harness.step(Mode::SwapchainSeed);

    let step_epochs = |harness: &mut CaseHarness<State>, range: std::ops::RangeInclusive<u32>| {
        for epoch in range {
            // Frame A: replace the keyed subtree (old RecordRef removed, new
            // RecordRef created). Follow with a small partial frame so
            // TargetState never sees two consecutive Full frames and never
            // enters skip/stale reset mode.
            harness.state.epoch.set(epoch);
            harness.step(Mode::Full);
            harness.state.badge.set(epoch * 3);
            let (_, kept_a) = harness.step(Mode::SwapchainKept);
            assert!(
                matches!(kept_a.damage, FrameDamage::Part(_)),
                "badge tick A should stay partial damage: {:?}",
                kept_a.damage
            );
            // Frame B: keep the keyed subtree intact while ticking only the
            // tiny badge so the keyed subtree promotes into RetainedSpan and
            // inserts its first_record into ShownChunks.
            harness.state.badge.set(epoch * 3 + 1);
            harness.step(Mode::Full);
            harness.state.badge.set(epoch * 3 + 2);
            let (_, kept_b) = harness.step(Mode::SwapchainKept);
            assert!(
                matches!(kept_b.damage, FrameDamage::Part(_)),
                "badge tick B should stay partial damage: {:?}",
                kept_b.damage
            );
        }
    };

    step_epochs(&mut harness, 1..=10);
    let after_10 = harness
        .shell
        .renderer()
        .debug_cpu_allocation_stats()
        .retained_metadata_bytes;
    assert!(
        after_10 > 0,
        "retained metadata should be active after 10 epochs"
    );

    step_epochs(&mut harness, 11..=160);
    let after_160 = harness
        .shell
        .renderer()
        .debug_cpu_allocation_stats()
        .retained_metadata_bytes;

    let (final_px, _) = harness.step(Mode::Full);
    let (cold_px, _) = cold_pixels(size, init, body, |s| {
        s.epoch.set(160);
        s.badge.set(160 * 3 + 2);
    });
    support::assert_same_bytes(
        "after 160 subtree replacements vs cold",
        size.0,
        &final_px,
        &cold_px,
    );
    assert!(
        after_160 <= after_10 + 1024,
        "retained metadata grew across subtree replacements: after_10={after_10} after_160={after_160}"
    );
}

// P2 #4: After an earlier screen settles (`retained_ready == true`), revealing
// a new subtree whose pipelines are not compiled yet must not allocate and
// discard retained GPU buffers while those pipelines are pending.
#[test]
fn new_subtree_with_pending_pipelines_allocates_no_discarded_retained_buffers() {
    let (_lock, renderer) =
        match support::headless_renderer_parts_compiling_in_background_for(FORMAT) {
            Ok(parts) => parts,
            Err(error) => {
                eprintln!("skipping pending-pipeline retained readiness test: {error}");
                return;
            }
        };
    let size = (360, 320);
    let init = || mutableStateOf(false);
    let body = |show_new: MutableState<bool>| {
        let show = show_new.get();
        Column(
            Modifier::empty()
                .fill_max_size()
                .background(Color(0.08, 0.09, 0.12, 1.0))
                .padding(4.0),
            ColumnSpec::default(),
            move || {
                if !show {
                    solid_tile_block(9, 16, (14.0, 12.0), Color(0.25, 0.45, 0.75, 1.0), '\0');
                } else {
                    // Four separate gradient + text retained spans separated by
                    // alpha layers so cold retained compilation would allocate
                    // 4x per-chunk retained vertex/table/glyph buffers and
                    // immediately discard them.
                    for band in 0..4 {
                        gradient_tile_block(9, 16, (14.0, 6.0), 1.0, true);
                        if band < 3 {
                            Box(
                                Modifier::empty()
                                    .size(Size::new(100.0, 2.0))
                                    .graphics_layer(|| GraphicsLayer {
                                        alpha: 0.9,
                                        ..GraphicsLayer::default()
                                    })
                                    .background(Color(0.3, 0.3, 0.4, 1.0)),
                                BoxSpec::default(),
                                || {},
                            );
                        }
                    }
                }
            },
        );
    };

    // Measure a cold background renderer on the same new subtree as the
    // non-allocating baseline (retained_ready == false on frame 0).
    let mut cold_bg = CaseHarness::new(
        cold_renderer(support::device::Pipelines::Background),
        size,
        init,
        body,
    );
    cold_bg.state.set(true);
    let (_, cold_bg_stats) = cold_bg.step(Mode::Full);
    support::wait_for_background_compiler_idle();
    drop(cold_bg);

    // Phase 1: settle on a plain solid-rect screen so `retained_ready` becomes
    // true before any gradient pipeline has ever been requested.
    let mut harness = CaseHarness::new(renderer, size, init, body);
    harness.step(Mode::Full);
    support::wait_for_background_compiler_idle();
    for _ in 0..3 {
        harness.step(Mode::Full);
    }

    // Phase 2: reveal the 4 new gradient + text spans before their pipelines
    // have compiled. Must fall back to the plain frame arena without compiling
    // and discarding 4 sets of retained chunk buffers.
    harness.state.set(true);
    let (_, transition_stats) = harness.step(Mode::Full);
    assert!(
        transition_stats.upload_writes <= cold_bg_stats.upload_writes + 4,
        "new subtree with pending pipelines allocated discarded retained buffers: \
         transition_writes={} cold_bg_writes={}",
        transition_stats.upload_writes,
        cold_bg_stats.upload_writes,
    );

    // Once the new pipelines finish compiling, the subtree compiles, caches,
    // and matches a cold reference byte-for-byte.
    support::wait_for_background_compiler_idle();
    for _ in 0..3 {
        harness.step(Mode::Full);
    }
    let (settled_px, settled_stats) = harness.step(Mode::Full);
    let (cold_px, cold_stats) = cold_pixels(size, init, body, |s| s.set(true));
    support::assert_same_bytes(
        "new subtree after pipelines settle vs cold",
        size.0,
        &settled_px,
        &cold_px,
    );
    assert!(
        settled_stats.upload_bytes * 4 < cold_stats.upload_bytes,
        "settled new subtree should replay cached retained chunks: settled={} cold={}",
        settled_stats.upload_bytes,
        cold_stats.upload_bytes,
    );
}

// Public picture test: moving and reordering cached flat retainable subtrees
// produces identical pixels on both full and kept partial repaints.
#[test]
fn subtree_moves_preserve_exact_pixels_across_full_and_partial_repaints() {
    let (_lock, renderer) = match support::headless_renderer_parts_with_display_format(FORMAT) {
        Ok(parts) => parts,
        Err(error) => {
            eprintln!("skipping subtree move retained test: {error}");
            return;
        }
    };
    let size = (320, 320);
    #[derive(Clone, Copy)]
    struct State {
        tick: MutableState<u32>,
        header_h: MutableState<f32>,
        swapped: MutableState<bool>,
    }
    let init = || State {
        tick: mutableStateOf(0u32),
        header_h: mutableStateOf(16.0f32),
        swapped: mutableStateOf(false),
    };
    let body = |state: State| {
        let tick = state.tick.get();
        let header_h = state.header_h.get();
        let swapped = state.swapped.get();
        Column(
            Modifier::empty()
                .fill_max_size()
                .background(Color(0.08, 0.09, 0.12, 1.0))
                .padding(6.0),
            ColumnSpec::default(),
            move || {
                let header_tint = Color(0.35 + 0.02 * (tick % 3) as f32, 0.25, 0.45, 1.0);
                Box(
                    Modifier::empty()
                        .size(Size::new(200.0, header_h))
                        .background(header_tint),
                    BoxSpec::default(),
                    || {},
                );
                Column(Modifier::empty(), ColumnSpec::default(), move || {
                    let order = if swapped { [1u32, 0u32] } else { [0u32, 1u32] };
                    for id in order {
                        with_key(&id, move || {
                            if id == 0 {
                                solid_tile_block(
                                    9,
                                    16,
                                    (14.0, 10.0),
                                    Color(0.75, 0.25, 0.20, 1.0),
                                    'A',
                                );
                            } else {
                                solid_tile_block(
                                    9,
                                    16,
                                    (14.0, 10.0),
                                    Color(0.20, 0.65, 0.35, 1.0),
                                    'B',
                                );
                            }
                        });
                    }
                });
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
        cached_stats.upload_bytes * 2 < frame0_stats.upload_bytes,
        "chunks must be cached before mutations: frame0={} cached={}",
        frame0_stats.upload_bytes,
        cached_stats.upload_bytes,
    );
    harness.step(Mode::SwapchainSeed);

    for &(h, swapped, mode, label) in &[
        (48.0, false, Mode::Full, "shift down full"),
        (48.0, false, Mode::SwapchainSeed, "shift down seed"),
        (20.0, false, Mode::SwapchainKept, "shift up kept"),
        (20.0, true, Mode::SwapchainKept, "swap order kept"),
        (36.0, true, Mode::Full, "swap + shift full"),
    ] {
        harness.state.header_h.set(h);
        harness.state.swapped.set(swapped);
        let (px, _) = harness.step(mode);
        let (cold, _) = cold_pixels(size, init, body, |s| {
            s.tick.set(2);
            s.header_h.set(h);
            s.swapped.set(swapped);
        });
        support::assert_same_bytes(label, size.0, &px, &cold);
    }
}

fn checker_bitmap(color_a: [u8; 4], color_b: [u8; 4]) -> ImageBitmap {
    let mut pixels = Vec::with_capacity(8 * 8 * 4);
    for y in 0..8 {
        for x in 0..8 {
            pixels.extend_from_slice(if (x + y) % 2 == 0 { &color_a } else { &color_b });
        }
    }
    ImageBitmap::from_rgba8(8, 8, pixels).expect("checker bitmap")
}

fn variant_checker(variant: u32) -> ImageBitmap {
    if variant.is_multiple_of(2) {
        checker_bitmap([230, 60, 40, 255], [40, 80, 220, 255])
    } else {
        checker_bitmap([40, 210, 90, 255], [240, 200, 40, 255])
    }
}

#[composable]
fn clip_image_scene(clip_size: (f32, f32), variant: u32, inline_image: bool) {
    Column(
        Modifier::empty()
            .fill_max_size()
            .background(Color(0.08, 0.09, 0.12, 1.0))
            .padding(6.0),
        ColumnSpec::default(),
        move || {
            Box(
                Modifier::empty()
                    .size(Size::new(clip_size.0, clip_size.1))
                    .clip_to_bounds(),
                BoxSpec::default(),
                move || {
                    solid_tile_block(9, 16, (14.0, 12.0), Color(0.25, 0.55, 0.80, 1.0), 'C');
                },
            );
            Row(
                Modifier::empty().padding(4.0),
                RowSpec::default(),
                move || {
                    Box(
                        Modifier::empty()
                            .size(Size::new(48.0, 48.0))
                            .draw_behind(move |scope| {
                                scope.draw_image(variant_checker(variant));
                            }),
                        BoxSpec::default(),
                        || {},
                    );
                    if inline_image {
                        Box(
                            Modifier::empty().size(Size::new(64.0, 48.0)).draw_behind(
                                move |scope| {
                                    scope.draw_image(variant_checker(variant));
                                },
                            ),
                            BoxSpec::default(),
                            || {},
                        );
                    } else {
                        solid_tile_block(9, 16, (8.0, 5.0), Color(0.70, 0.35, 0.25, 1.0), '\0');
                    }
                },
            );
        },
    );
}

// Public picture test: mutating a container clip around a cached retainable
// subtree and mutating an image beside or inside a subtree produce identical
// pixels on both full and kept partial repaints.
#[test]
fn clip_and_image_mutations_preserve_exact_pixels() {
    let (_lock, renderer) = match support::headless_renderer_parts_with_display_format(FORMAT) {
        Ok(parts) => parts,
        Err(error) => {
            eprintln!("skipping clip and image retained test: {error}");
            return;
        }
    };
    let size = (320, 260);
    #[derive(Clone, Copy)]
    struct State {
        clip_w: MutableState<f32>,
        clip_h: MutableState<f32>,
        img_variant: MutableState<u32>,
        inline_image: MutableState<bool>,
    }
    let init = || State {
        clip_w: mutableStateOf(240.0f32),
        clip_h: mutableStateOf(110.0f32),
        img_variant: mutableStateOf(0u32),
        inline_image: mutableStateOf(false),
    };
    let body = |state: State| {
        clip_image_scene(
            (state.clip_w.get(), state.clip_h.get()),
            state.img_variant.get(),
            state.inline_image.get(),
        );
    };

    let mut harness = CaseHarness::new(renderer, size, init, body);
    let (_, frame0_stats) = harness.step(Mode::Full);
    harness.state.img_variant.set(1);
    harness.step(Mode::Full);
    harness.state.img_variant.set(0);
    let (_, cached_stats) = harness.step(Mode::Full);
    assert!(
        cached_stats.upload_bytes * 4 < frame0_stats.upload_bytes,
        "chunks must be cached before mutations: frame0={} cached={}",
        frame0_stats.upload_bytes,
        cached_stats.upload_bytes,
    );
    harness.step(Mode::SwapchainSeed);

    for &(cw, ch, img, inline, mode, label) in &[
        (110.0, 62.0, 0, false, Mode::Full, "shrink clip full"),
        (
            110.0,
            62.0,
            0,
            false,
            Mode::SwapchainSeed,
            "shrink clip seed",
        ),
        (200.0, 96.0, 0, false, Mode::SwapchainKept, "grow clip kept"),
        (
            200.0,
            96.0,
            1,
            false,
            Mode::SwapchainKept,
            "mutate sibling image kept",
        ),
        (
            200.0,
            96.0,
            1,
            true,
            Mode::Full,
            "swap flat chunk for image full",
        ),
        (
            200.0,
            96.0,
            2,
            true,
            Mode::SwapchainKept,
            "mutate inline image kept",
        ),
        (
            140.0,
            80.0,
            2,
            false,
            Mode::Full,
            "restore flat chunk + clip full",
        ),
    ] {
        harness.state.clip_w.set(cw);
        harness.state.clip_h.set(ch);
        harness.state.img_variant.set(img);
        harness.state.inline_image.set(inline);
        let (px, _) = harness.step(mode);
        let (cold, _) = cold_pixels(size, init, body, |s| {
            s.clip_w.set(cw);
            s.clip_h.set(ch);
            s.img_variant.set(img);
            s.inline_image.set(inline);
        });
        support::assert_same_bytes(label, size.0, &px, &cold);
    }
}
