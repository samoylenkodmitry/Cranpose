// Full repaints and resizes reuse unchanged retained GPU chunks without
// re-uploading their shapes or glyphs, while keeping every output pixel
// byte-for-byte identical to a fresh render.

use std::time::Duration;

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, mutableStateOf, remember};
use cranpose_render_wgpu::{FrameDamage, RenderStatsSnapshot, WgpuRenderer};
use cranpose_ui::{
    Color, Column, ColumnSpec, GraphicsLayer, Modifier, Row, RowSpec, Size, Text, TextStyle,
    composable,
    widgets::{Box, BoxSpec},
};

use crate::support;

const ROWS: usize = 16;
const COLS: usize = 16;
const BASE_WIDTH: u32 = 440;
const BASE_HEIGHT: u32 = 340;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const FRAME: Duration = Duration::from_nanos(16_666_667);

type MutatedRows = [Option<(usize, u32)>; 2];

#[derive(Clone, Copy, PartialEq, Eq)]
struct WallState {
    tick: MutableState<u32>,
    mutated_rows: MutableState<MutatedRows>,
    row_count: MutableState<usize>,
}

#[composable]
fn clock_header(tick: MutableState<u32>) {
    let t = tick.get();
    let clock_color = Color(0.15 + 0.1 * (t % 6) as f32, 0.55, 0.85, 1.0);
    Row(
        Modifier::empty().height(18.0),
        RowSpec::default(),
        move || {
            Box(
                Modifier::empty()
                    .size(Size::new(64.0, 14.0))
                    .background(clock_color)
                    .rounded_corners(4.0),
                BoxSpec::default(),
                || {},
            );
            Text(
                format!("T{t}"),
                Modifier::empty().padding_horizontal(6.0),
                TextStyle::default(),
            );
        },
    );
}

#[composable]
fn tile_row(row: usize, mutated: MutableState<MutatedRows>) {
    let hit = mutated
        .get()
        .into_iter()
        .flatten()
        .find_map(|(target, stamp)| (target == row).then_some(stamp));
    Row(
        Modifier::empty().height(18.0),
        RowSpec::default(),
        move || {
            for col in 0..COLS {
                let bump = if hit.is_some() && col == 0 { 0.45 } else { 0.0 };
                let r = (0.14 + (row as f32) * 0.03 + bump).min(1.0);
                let g = 0.22 + (col as f32) * 0.035;
                let b = 0.42 + ((row + col) % 5) as f32 * 0.08;
                Box(
                    Modifier::empty()
                        .size(Size::new(24.0, 16.0))
                        .padding(1.0)
                        .background(Color(r, g, b, 1.0))
                        .rounded_corners(3.0),
                    BoxSpec::default(),
                    move || {
                        let label = if let Some(stamp) = hit
                            && col == 0
                        {
                            format!("X{stamp}")
                        } else {
                            format!("{:X}{:X}", row % 16, col % 16)
                        };
                        Text(label, Modifier::empty(), TextStyle::default());
                    },
                );
            }
        },
    );
}

#[composable]
fn wall_grid(state: WallState) {
    let row_count = state.row_count.get();
    let tick = state.tick;
    let mutated = state.mutated_rows;
    let split = (ROWS / 2).min(row_count);
    Column(
        Modifier::empty()
            .fill_max_size()
            .background(Color(0.08, 0.09, 0.12, 1.0))
            .padding(6.0),
        ColumnSpec::default(),
        move || {
            clock_header(tick);
            Column(Modifier::empty(), ColumnSpec::default(), move || {
                for row in 0..split {
                    tile_row(row, mutated);
                }
            });
            Box(
                Modifier::empty()
                    .size(Size::new(384.0, 2.0))
                    .graphics_layer(|| GraphicsLayer {
                        alpha: 0.95,
                        ..GraphicsLayer::default()
                    })
                    .background(Color(0.2, 0.25, 0.35, 1.0)),
                BoxSpec::default(),
                || {},
            );
            Column(Modifier::empty(), ColumnSpec::default(), move || {
                for row in split..row_count {
                    tile_row(row, mutated);
                }
            });
        },
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RepaintMode {
    Full,
    SwapchainSeed,
    SwapchainKept,
}

struct Target {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
}

impl Target {
    fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let (texture, view) = support::render_target(
            device,
            width,
            height,
            FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        Self {
            texture,
            view,
            width,
            height,
        }
    }
}

struct Harness {
    shell: AppShell<WgpuRenderer>,
    state: WallState,
    device: wgpu::Device,
    queue: wgpu::Queue,
    target: Target,
}

impl Harness {
    fn new(renderer: WgpuRenderer, width: u32, height: u32) -> Self {
        let device = renderer.try_device().expect("device").clone();
        let queue = renderer.try_queue_for_tests().expect("queue").clone();
        let target = Target::new(&device, width, height);
        let state_slot = std::rc::Rc::new(std::cell::Cell::new(None::<WallState>));
        let capture = std::rc::Rc::clone(&state_slot);
        let shell = AppShell::new_with_size_and_density(
            renderer,
            location_key(file!(), line!(), column!()),
            move || {
                let tick = remember(|| mutableStateOf(0u32)).with(|s| *s);
                let mutated_rows = remember(|| mutableStateOf([None, None])).with(|s| *s);
                let row_count = remember(|| mutableStateOf(ROWS)).with(|s| *s);
                let state = WallState {
                    tick,
                    mutated_rows,
                    row_count,
                };
                capture.set(Some(state));
                wall_grid(state);
            },
            (width, height),
            (width as f32, height as f32),
            1.0,
        );
        let state = state_slot.get().expect("wall state initialized");
        Self {
            shell,
            state,
            device,
            queue,
            target,
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.target = Target::new(&self.device, width, height);
        self.shell.set_buffer_size(width, height);
        self.shell.set_viewport(width as f32, height as f32);
    }

    fn step(&mut self, mode: RepaintMode) -> (Vec<u8>, RenderStatsSnapshot) {
        self.shell.update_after_exact_interval(FRAME);
        match mode {
            RepaintMode::Full => {
                self.shell
                    .renderer()
                    .render(
                        &self.target.texture,
                        &self.target.view,
                        self.target.width,
                        self.target.height,
                    )
                    .expect("full frame renders");
            }
            RepaintMode::SwapchainSeed | RepaintMode::SwapchainKept => {
                let kept = mode == RepaintMode::SwapchainKept;
                self.shell
                    .renderer()
                    .render_swapchain_image_for_tests(
                        &self.target.texture,
                        &self.target.view,
                        0,
                        1,
                        kept,
                    )
                    .expect("swapchain frame renders");
            }
        }
        let stats = self
            .shell
            .renderer()
            .last_frame_stats()
            .expect("frame statistics");
        if mode == RepaintMode::Full {
            assert_eq!(
                stats.damage,
                FrameDamage::Untracked,
                "RepaintMode::Full must execute an untracked whole-window repaint"
            );
        }
        let pixels = support::read_texture(&self.device, &self.queue, &self.target.texture);
        (pixels, stats)
    }
}

fn cold_renderer() -> WgpuRenderer {
    let device = support::device::HeadlessDevice::request(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        "Retained Full Repaint Reference Device",
    )
    .expect("reference device");
    let mut renderer = WgpuRenderer::new(&[support::TEST_FONT]);
    device.attach(&mut renderer, FORMAT, support::device::Pipelines::Inline);
    renderer
}

fn cold_capture(
    width: u32,
    height: u32,
    tick: u32,
    mutated_rows: MutatedRows,
    row_count: usize,
) -> (Vec<u8>, RenderStatsSnapshot) {
    let mut harness = Harness::new(cold_renderer(), width, height);
    harness.state.tick.set(tick);
    harness.state.mutated_rows.set(mutated_rows);
    harness.state.row_count.set(row_count);
    harness.step(RepaintMode::Full)
}

#[test]
fn full_repaint_matches_cold_capture_and_skips_unchanged_uploads() {
    let (_lock, renderer) = match support::headless_renderer_parts_with_display_format(FORMAT) {
        Ok(parts) => parts,
        Err(error) => {
            eprintln!("skipping retained full repaint test: {error}");
            return;
        }
    };
    let mut harness = Harness::new(renderer, BASE_WIDTH, BASE_HEIGHT);
    let (frame0_px, frame0_stats) = harness.step(RepaintMode::Full);
    let (cold0_px, _) = cold_capture(BASE_WIDTH, BASE_HEIGHT, 0, [None, None], ROWS);
    support::assert_same_bytes("frame 0 vs cold", BASE_WIDTH, &frame0_px, &cold0_px);
    assert!(
        support::distinct_colors(&frame0_px) > 16,
        "frame 0 should render the colored tile grid"
    );
    assert!(
        frame0_stats.upload_bytes > 4096,
        "frame 0 should upload the initial grid: {frame0_stats:?}"
    );

    // Tick only the clock header and force a full repaint: unchanged tile rows
    // must reuse their retained GPU chunks with tiny uploads and identical pixels.
    harness.state.tick.set(1);
    let (repaint_px, repaint_stats) = harness.step(RepaintMode::Full);
    let (cold1_px, _) = cold_capture(BASE_WIDTH, BASE_HEIGHT, 1, [None, None], ROWS);
    support::assert_same_bytes(
        "forced full repaint vs cold",
        BASE_WIDTH,
        &repaint_px,
        &cold1_px,
    );
    assert!(
        repaint_stats.upload_bytes * 5 < frame0_stats.upload_bytes,
        "full repaint should avoid re-uploading unchanged grid chunks: frame0={} repaint={}",
        frame0_stats.upload_bytes,
        repaint_stats.upload_bytes,
    );

    // Establish a tracked swapchain image (full repaint reusing chunks), then
    // tick and render a partial-damage (kept) frame: proves TargetState::shown
    // stayed exact across retained chunk reuse.
    let (_, seed_stats) = harness.step(RepaintMode::SwapchainSeed);
    assert!(
        seed_stats.upload_bytes * 5 < frame0_stats.upload_bytes,
        "swapchain seed full repaint should also reuse retained chunks: seed={} frame0={}",
        seed_stats.upload_bytes,
        frame0_stats.upload_bytes,
    );
    harness.state.tick.set(2);
    let (kept_px, kept_stats) = harness.step(RepaintMode::SwapchainKept);
    assert!(
        matches!(kept_stats.damage, FrameDamage::Part(_)),
        "kept swapchain frame after retained full repaint should draw partial damage: {:?}",
        kept_stats.damage,
    );
    let (cold2_px, _) = cold_capture(BASE_WIDTH, BASE_HEIGHT, 2, [None, None], ROWS);
    support::assert_same_bytes(
        "kept frame after retained full repaint vs cold",
        BASE_WIDTH,
        &kept_px,
        &cold2_px,
    );
}

#[test]
fn resize_keeps_valid_chunks_and_matches_cold_capture() {
    let (_lock, renderer) = match support::headless_renderer_parts_with_display_format(FORMAT) {
        Ok(parts) => parts,
        Err(error) => {
            eprintln!("skipping retained resize test: {error}");
            return;
        }
    };
    let mut harness = Harness::new(renderer, BASE_WIDTH, BASE_HEIGHT);
    let (_, frame0_stats) = harness.step(RepaintMode::Full);

    // Resize A: small grow keeping all existing rows inside the viewport.
    let (grow_w, grow_h) = (BASE_WIDTH + 20, BASE_HEIGHT + 20);
    harness.resize(grow_w, grow_h);
    let (grow_px, grow_stats) = harness.step(RepaintMode::Full);
    let (cold_grow_px, cold_grow_stats) = cold_capture(grow_w, grow_h, 0, [None, None], ROWS);
    support::assert_same_bytes("resize grow vs cold", grow_w, &grow_px, &cold_grow_px);
    assert!(
        grow_stats.upload_bytes * 5 < cold_grow_stats.upload_bytes,
        "small resize grow should reuse unchanged retained chunks: grow={} cold={} frame0={}",
        grow_stats.upload_bytes,
        cold_grow_stats.upload_bytes,
        frame0_stats.upload_bytes,
    );

    // Resize B: vertical grow adding extra rows at the bottom.
    let (tall_w, tall_h) = (grow_w, BASE_HEIGHT + 120);
    harness.state.row_count.set(ROWS + 5);
    harness.resize(tall_w, tall_h);
    let (tall_px, tall_stats) = harness.step(RepaintMode::Full);
    let (cold_tall_px, cold_tall_stats) = cold_capture(tall_w, tall_h, 0, [None, None], ROWS + 5);
    support::assert_same_bytes("resize tall vs cold", tall_w, &tall_px, &cold_tall_px);
    assert!(
        tall_stats.upload_bytes < cold_tall_stats.upload_bytes,
        "growing viewport with extra rows should upload less than cold render: tall={} cold={}",
        tall_stats.upload_bytes,
        cold_tall_stats.upload_bytes,
    );

    // Resize C: vertical shrink clipping bottom rows — clipped rows must NOT be
    // falsely replayed out of viewport bounds. Seed the swapchain at this size
    // and then mutate one tile on a kept partial frame to prove ShownChunks +
    // TargetState::shown stayed exact across every resize.
    let (short_w, short_h) = (grow_w, 200);
    harness.resize(short_w, short_h);
    let (short_px, _) = harness.step(RepaintMode::SwapchainSeed);
    let (cold_short_px, _) = cold_capture(short_w, short_h, 0, [None, None], ROWS + 5);
    support::assert_same_bytes("resize shrink vs cold", short_w, &short_px, &cold_short_px);

    harness.state.tick.set(3);
    harness.state.mutated_rows.set([Some((2, 3)), None]);
    let (after_resize_px, after_stats) = harness.step(RepaintMode::SwapchainKept);
    assert!(
        matches!(after_stats.damage, FrameDamage::Part(_)),
        "partial mutation after resize should use partial damage: {:?}",
        after_stats.damage,
    );
    let (cold_after_px, _) = cold_capture(short_w, short_h, 3, [Some((2, 3)), None], ROWS + 5);
    support::assert_same_bytes(
        "partial mutation after resize vs cold",
        short_w,
        &after_resize_px,
        &cold_after_px,
    );
}

#[test]
fn mutating_one_chunk_reuploads_only_that_chunk_on_full_repaint() {
    let (_lock, renderer) = match support::headless_renderer_parts_with_display_format(FORMAT) {
        Ok(parts) => parts,
        Err(error) => {
            eprintln!("skipping partial mutation retained test: {error}");
            return;
        }
    };
    let mut harness = Harness::new(renderer, BASE_WIDTH, BASE_HEIGHT);
    drop(harness.step(RepaintMode::Full));

    // Warm the mutation glyph digits so atlas uploads do not skew byte counts,
    // then settle the bottom chunk for one frame before comparing steady
    // single-chunk mutation against two-chunk mutation.
    harness.state.tick.set(4);
    harness
        .state
        .mutated_rows
        .set([Some((1, 4)), Some((10, 4))]);
    drop(harness.step(RepaintMode::Full));

    harness.state.tick.set(5);
    harness
        .state
        .mutated_rows
        .set([Some((1, 5)), Some((10, 5))]);
    let (_, both_stats) = harness.step(RepaintMode::Full);

    // Let row 10 stop mutating so the bottom chunk promotes back into the cache,
    // then mutate ONLY row 1 in the top chunk: the cached bottom chunk must not
    // re-upload.
    harness.state.tick.set(6);
    harness
        .state
        .mutated_rows
        .set([Some((1, 4)), Some((10, 5))]);
    drop(harness.step(RepaintMode::Full));

    harness.state.tick.set(7);
    harness
        .state
        .mutated_rows
        .set([Some((1, 5)), Some((10, 5))]);
    let (one_px, one_stats) = harness.step(RepaintMode::Full);
    let (cold_one_px, _) = cold_capture(
        BASE_WIDTH,
        BASE_HEIGHT,
        7,
        [Some((1, 5)), Some((10, 5))],
        ROWS,
    );
    support::assert_same_bytes(
        "single-chunk mutation full repaint vs cold",
        BASE_WIDTH,
        &one_px,
        &cold_one_px,
    );
    assert!(
        one_stats.upload_bytes * 4 < both_stats.upload_bytes * 3,
        "mutating one sibling chunk should re-upload far less than mutating both: one={} both={}",
        one_stats.upload_bytes,
        both_stats.upload_bytes,
    );
}

#[test]
fn uniform_buffer_backend_reuses_retained_chunks_with_identical_pixels() {
    let _lock = support::gpu_test_lock();
    let limits = wgpu::Limits {
        max_storage_buffers_per_shader_stage: 0,
        ..wgpu::Limits::default()
    };
    let device = match support::device::HeadlessDevice::request(
        wgpu::Backends::all(),
        limits,
        "Retained Uniform Buffer Test Device",
    ) {
        Ok(device) => device,
        Err(error) => {
            eprintln!("skipping uniform-buffer retained test: {error}");
            return;
        }
    };
    let mut renderer = WgpuRenderer::new(&[support::TEST_FONT]);
    device.attach(&mut renderer, FORMAT, support::device::Pipelines::Inline);
    let mut harness = Harness::new(renderer, BASE_WIDTH, BASE_HEIGHT);

    let (frame0_px, frame0_stats) = harness.step(RepaintMode::Full);
    let (cold0_px, _) = cold_capture(BASE_WIDTH, BASE_HEIGHT, 0, [None, None], ROWS);
    support::assert_same_bytes(
        "uniform-buffer frame 0 vs storage cold",
        BASE_WIDTH,
        &frame0_px,
        &cold0_px,
    );

    harness.state.tick.set(1);
    let (repaint_px, repaint_stats) = harness.step(RepaintMode::Full);
    let (cold1_px, _) = cold_capture(BASE_WIDTH, BASE_HEIGHT, 1, [None, None], ROWS);
    support::assert_same_bytes(
        "uniform-buffer full repaint vs storage cold",
        BASE_WIDTH,
        &repaint_px,
        &cold1_px,
    );
    assert!(
        repaint_stats.upload_bytes * 5 < frame0_stats.upload_bytes,
        "uniform-buffer full repaint should skip unchanged chunk uploads: frame0={} repaint={}",
        frame0_stats.upload_bytes,
        repaint_stats.upload_bytes,
    );
}

#[test]
fn cold_background_pipelines_settle_to_identical_full_repaint() {
    let (_lock, renderer) =
        match support::headless_renderer_parts_compiling_in_background_for(FORMAT) {
            Ok(parts) => parts,
            Err(error) => {
                eprintln!("skipping cold pipeline retained test: {error}");
                return;
            }
        };
    let mut harness = Harness::new(renderer, BASE_WIDTH, BASE_HEIGHT);
    // Frame 0 draws while pipelines compile in the background (DepthGate closed):
    // retained compilation stays deferred so cold frames allocate no throwaway chunks.
    let (_, frame0_stats) = harness.step(RepaintMode::Full);
    support::wait_for_background_compiler_idle();
    // Settle through DepthGate open + first retained compile + cached replay.
    for _ in 0..3 {
        drop(harness.step(RepaintMode::Full));
    }
    let (settled_px, settled_stats) = harness.step(RepaintMode::Full);
    let (cold_px, cold_stats) = cold_capture(BASE_WIDTH, BASE_HEIGHT, 0, [None, None], ROWS);
    support::assert_same_bytes(
        "settled full repaint after cold background compile vs cold",
        BASE_WIDTH,
        &settled_px,
        &cold_px,
    );
    assert!(
        settled_stats.pipelines_settled(),
        "pipelines should be settled after background compiler idle: {settled_stats:?}"
    );
    assert!(
        settled_stats.upload_bytes * 5 < cold_stats.upload_bytes,
        "settled full repaint should replay cached retained chunks: cold={} settled={} frame0={}",
        cold_stats.upload_bytes,
        settled_stats.upload_bytes,
        frame0_stats.upload_bytes,
    );
    assert!(
        frame0_stats.upload_writes < cold_stats.upload_writes.max(24),
        "cold launch frame 0 should not allocate per-chunk retained buffers: writes={}",
        frame0_stats.upload_writes,
    );
}

#[expect(
    clippy::disallowed_methods,
    reason = "the test waits past the shell rest deadline to reproduce a slow frame 0"
)]
#[test]
fn resize_after_elapsed_rest_keeps_valid_chunks() {
    let (_lock, renderer) = match support::headless_renderer_parts_with_display_format(FORMAT) {
        Ok(parts) => parts,
        Err(error) => {
            eprintln!("skipping retained resize-after-rest test: {error}");
            return;
        }
    };
    let mut harness = Harness::new(renderer, BASE_WIDTH, BASE_HEIGHT);
    let (_, frame0_stats) = harness.step(RepaintMode::Full);
    if let Some(due) = harness.shell.frame_schedule().next_deadline {
        std::thread::sleep(
            due.saturating_duration_since(std::time::Instant::now()) + Duration::from_millis(5),
        );
    } else if !harness.shell.needs_update_without_frame() {
        std::thread::sleep(Duration::from_millis(550));
    }
    assert!(
        harness.shell.needs_update_without_frame(),
        "rest deadline should have elapsed before resize"
    );

    let (grow_w, grow_h) = (BASE_WIDTH + 20, BASE_HEIGHT + 20);
    harness.resize(grow_w, grow_h);
    harness.shell.update();
    harness
        .shell
        .renderer()
        .render(
            &harness.target.texture,
            &harness.target.view,
            grow_w,
            grow_h,
        )
        .expect("grow frame renders");
    let grow_stats = harness
        .shell
        .renderer()
        .last_frame_stats()
        .expect("grow frame statistics");
    let grow_px = support::read_texture(&harness.device, &harness.queue, &harness.target.texture);
    let (cold_grow_px, cold_grow_stats) = cold_capture(grow_w, grow_h, 0, [None, None], ROWS);
    support::assert_same_bytes("resize after rest vs cold", grow_w, &grow_px, &cold_grow_px);
    assert!(
        grow_stats.upload_bytes * 5 < cold_grow_stats.upload_bytes,
        "resize after rest should reuse unchanged retained chunks: grow={} cold={} frame0={}",
        grow_stats.upload_bytes,
        cold_grow_stats.upload_bytes,
        frame0_stats.upload_bytes,
    );
}
