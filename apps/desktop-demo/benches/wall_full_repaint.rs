// Measures full-repaint upload bytes, draw calls and CPU render time on the
// real still wall at a heavy tier across launch (frame 0), steady full
// repaints and window resizes (#2192).

#![allow(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "a benchmark prints its measurements"
)]

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use cranpose::prelude::*;
use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_render_wgpu::{
    optional_device_features, FrameDamage, GpuTarget, RenderStatsSnapshot, WgpuRenderer,
};
use cranpose_ui_graphics::{Brush, Color, CornerRadii, Rect, Stroke};
use perf_compare::{
    GauntletLoad, GauntletScreen, PatchworkLoad, PatchworkScreen, WallLoad, WallScreen,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Wall,
    Gauntlet,
    Patchwork,
    NonPlain,
}

impl Screen {
    fn from_args() -> Self {
        let value = std::env::args()
            .find_map(|arg| arg.strip_prefix("--screen=").map(str::to_owned))
            .unwrap_or_else(|| "wall".to_owned());
        match value.as_str() {
            "wall" => Self::Wall,
            "gauntlet" => Self::Gauntlet,
            "patchwork" => Self::Patchwork,
            "non-plain" => Self::NonPlain,
            other => panic!(
                "unknown --screen={other} (expected wall, gauntlet, patchwork, or non-plain)"
            ),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Wall => "wall",
            Self::Gauntlet => "gauntlet",
            Self::Patchwork => "patchwork",
            Self::NonPlain => "non-plain",
        }
    }
}

const DEFAULT_TIER: usize = 20;
const DEFAULT_FRAMES: usize = 3;
const DENSITY_SCALE: u32 = 2;
const DENSITY: f32 = DENSITY_SCALE as f32;
const LOGICAL_WIDTH: u32 = 1280;
const LOGICAL_HEIGHT: u32 = 820;
const FRAME_STEP: Duration = Duration::from_nanos(16_666_667);

// Tier 20 budgets: before retained full-repaint caching and placement folding,
// Frame 0 uploaded ~64 MiB in ~2,200 draws for bare WallScreen (57.50 MiB in
// 2,055 draws with the app top bar), and every full repaint or resize
// re-uploaded the entire scene again.
const TIER20_FRAME0_MAX_UPLOAD_BYTES: u64 = 46 * 1024 * 1024;
const TIER20_REPAINT_MAX_UPLOAD_BYTES: u64 = 64 * 1024;
const TIER20_SAME_GRID_RESIZE_MAX_UPLOAD_BYTES: u64 = 64 * 1024;
const TIER20_ADD_ROWS_RESIZE_MAX_UPLOAD_BYTES: u64 = 4 * 1024 * 1024;
const TIER20_MAX_DRAW_CALLS: u32 = 96;

const FACES: [&[u8]; 3] = [
    include_bytes!("../../../benchmarks/compose-vs-cranpose/fonts/Roboto-Regular.ttf"),
    include_bytes!("../../../benchmarks/compose-vs-cranpose/fonts/Roboto-Medium.ttf"),
    include_bytes!("../../../benchmarks/compose-vs-cranpose/fonts/Roboto-Bold.ttf"),
];

fn arg_or(name: &str, default: usize) -> usize {
    let prefix = format!("--{name}=");
    std::env::args()
        .find_map(|arg| arg.strip_prefix(&prefix).and_then(|v| v.parse().ok()))
        .unwrap_or(default)
}

struct Target {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: (u32, u32),
}

impl Target {
    fn create(device: &wgpu::Device, size: (u32, u32)) -> Self {
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::TEXTURE_BINDING;
        let extent = wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("wall_full_repaint target"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            texture,
            view,
            size,
        }
    }
}

fn create_headless_device() -> Option<(wgpu::Adapter, Arc<wgpu::Device>, Arc<wgpu::Queue>)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::from_env().unwrap_or_else(wgpu::Backends::all),
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let pref = wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::LowPower);
    let adapter = [false, true].into_iter().find_map(|fallback| {
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: if fallback {
                wgpu::PowerPreference::LowPower
            } else {
                pref
            },
            force_fallback_adapter: fallback,
            ..Default::default()
        }))
        .ok()
    })?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("wall_full_repaint"),
        required_features: optional_device_features(&adapter),
        required_limits: wgpu::Limits::default(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::default(),
        trace: wgpu::Trace::Off,
    }))
    .ok()?;
    Some((adapter, Arc::new(device), Arc::new(queue)))
}

fn render_full(shell: &mut AppShell<WgpuRenderer>, target: &Target) -> (f64, RenderStatsSnapshot) {
    shell.update_after_exact_interval(FRAME_STEP);
    let start = Instant::now();
    shell
        .renderer()
        .render(&target.texture, &target.view, target.size.0, target.size.1)
        .expect("full repaint frame renders");
    let render_ms = start.elapsed().as_secs_f64() * 1000.0;
    let stats = shell
        .renderer()
        .last_frame_stats()
        .expect("frame statistics");
    assert_eq!(
        stats.damage,
        FrameDamage::Untracked,
        "wall_full_repaint must render an untracked whole-window repaint"
    );
    (render_ms, stats)
}

fn resize(
    shell: &mut AppShell<WgpuRenderer>,
    device: &wgpu::Device,
    logical_w: u32,
    logical_h: u32,
) -> Target {
    let phys = (logical_w * DENSITY_SCALE, logical_h * DENSITY_SCALE);
    shell.set_buffer_size(phys.0, phys.1);
    shell.set_viewport(logical_w as f32, logical_h as f32);
    Target::create(device, phys)
}

fn report(screen: Screen, phase: &str, tier: usize, render_ms: f64, stats: &RenderStatsSnapshot) {
    println!(
        "{{\"benchmark\":\"wall_full_repaint\",\"screen\":\"{}\",\"phase\":\"{phase}\",\"tier\":{tier},\"render_ms\":{render_ms:.2},\"upload_bytes\":{},\"upload_writes\":{},\"draw_calls\":{},\"shape_passes\":{},\"text_passes\":{}}}",
        screen.name(),
        stats.upload_bytes,
        stats.upload_writes,
        stats.draw_calls,
        stats.shape_passes,
        stats.text_passes,
    );
}

fn assert_wall_tier20_budgets(
    frame0_stats: &RenderStatsSnapshot,
    steady_max_upload: u64,
    steady_max_draws: u32,
    same_grid_stats: &RenderStatsSnapshot,
    add_rows_stats: &RenderStatsSnapshot,
) {
    assert!(
        frame0_stats.upload_bytes <= TIER20_FRAME0_MAX_UPLOAD_BYTES,
        "tier 20 frame 0 upload {} exceeded budget {TIER20_FRAME0_MAX_UPLOAD_BYTES}",
        frame0_stats.upload_bytes,
    );
    assert!(
        frame0_stats.draw_calls <= TIER20_MAX_DRAW_CALLS,
        "tier 20 frame 0 draws {} exceeded budget {TIER20_MAX_DRAW_CALLS}",
        frame0_stats.draw_calls,
    );
    assert!(
        steady_max_upload <= TIER20_REPAINT_MAX_UPLOAD_BYTES,
        "tier 20 steady full repaint upload {steady_max_upload} exceeded budget {TIER20_REPAINT_MAX_UPLOAD_BYTES}",
    );
    assert!(
        steady_max_draws <= TIER20_MAX_DRAW_CALLS,
        "tier 20 steady full repaint draws {steady_max_draws} exceeded budget {TIER20_MAX_DRAW_CALLS}",
    );
    assert!(
        same_grid_stats.upload_bytes <= TIER20_SAME_GRID_RESIZE_MAX_UPLOAD_BYTES,
        "tier 20 resize_same_grid upload {} exceeded budget {TIER20_SAME_GRID_RESIZE_MAX_UPLOAD_BYTES}",
        same_grid_stats.upload_bytes,
    );
    assert!(
        same_grid_stats.draw_calls <= TIER20_MAX_DRAW_CALLS,
        "tier 20 resize_same_grid draws {} exceeded budget {TIER20_MAX_DRAW_CALLS}",
        same_grid_stats.draw_calls,
    );
    assert!(
        add_rows_stats.upload_bytes <= TIER20_ADD_ROWS_RESIZE_MAX_UPLOAD_BYTES,
        "tier 20 resize_add_rows upload {} exceeded budget {TIER20_ADD_ROWS_RESIZE_MAX_UPLOAD_BYTES}",
        add_rows_stats.upload_bytes,
    );
    assert!(
        add_rows_stats.draw_calls <= TIER20_MAX_DRAW_CALLS,
        "tier 20 resize_add_rows draws {} exceeded budget {TIER20_MAX_DRAW_CALLS}",
        add_rows_stats.draw_calls,
    );
}

#[composable]
fn NonPlainScreen(tier: usize) {
    let side = (tier * 4).clamp(16, 128);
    let tile_w = (LOGICAL_WIDTH as f32 / side as f32).floor().max(8.0);
    let tile_h = (LOGICAL_HEIGHT as f32 / side as f32).floor().max(6.0);
    let radii = CornerRadii::uniform(2.0);
    let stroke = Stroke::new(1.5);
    Column(
        Modifier::empty()
            .fill_max_size()
            .background(Color::from_rgb_u8(24, 26, 32)),
        ColumnSpec::default(),
        move || {
            for row in 0..side {
                Row(
                    Modifier::empty().fill_max_width().height(tile_h),
                    RowSpec::default(),
                    move || {
                        for col in 0..side {
                            let tone = u8::try_from((row * 17 + col * 31) & 0x7f).unwrap_or(0);
                            let base = Color::from_rgb_u8(80 + tone, 110 + (tone / 2), 180);
                            let accent = Color::from_rgb_u8(200, 90 + tone, 100);
                            match col & 3 {
                                0 => {
                                    Box(
                                        Modifier::empty().size_points(tile_w, tile_h).draw_behind(
                                            move |scope| {
                                                let s = scope.size();
                                                scope.draw_rect_at(
                                                    Rect {
                                                        x: 1.0,
                                                        y: 1.0,
                                                        width: (s.width - 2.0).max(1.0),
                                                        height: (s.height - 2.0).max(1.0),
                                                    },
                                                    Brush::solid(base),
                                                );
                                                scope.draw_round_rect_stroked(
                                                    Brush::solid(accent),
                                                    radii,
                                                    stroke,
                                                );
                                            },
                                        ),
                                        BoxSpec::default(),
                                        || {},
                                    );
                                }
                                1 => {
                                    Box(
                                        Modifier::empty().size_points(tile_w, tile_h).draw_behind(
                                            move |scope| {
                                                scope.draw_round_rect(
                                                    Brush::linear_gradient(vec![base, accent]),
                                                    radii,
                                                );
                                            },
                                        ),
                                        BoxSpec::default(),
                                        || {},
                                    );
                                }
                                2 => {
                                    Box(
                                        Modifier::empty().size_points(tile_w, tile_h).draw_behind(
                                            move |scope| {
                                                let s = scope.size();
                                                scope.draw_rect(Brush::solid(base));
                                                scope.draw_rect_at(
                                                    Rect {
                                                        x: 2.0,
                                                        y: 2.0,
                                                        width: (s.width - 4.0).max(1.0),
                                                        height: (s.height - 4.0).max(1.0),
                                                    },
                                                    Brush::solid(accent),
                                                );
                                            },
                                        ),
                                        BoxSpec::default(),
                                        || {},
                                    );
                                }
                                _ => {
                                    Box(
                                        Modifier::empty()
                                            .size_points(tile_w, tile_h)
                                            .clip_to_bounds()
                                            .background(base),
                                        BoxSpec::default(),
                                        || {},
                                    );
                                }
                            }
                        }
                    },
                );
            }
        },
    );
}

#[inline(never)]
fn measure_steady_repaints(
    shell: &mut AppShell<WgpuRenderer>,
    targets: &[Target; 2],
    tier: usize,
    frames: usize,
) {
    for index in 0..frames {
        let (ms, stats) = render_full(shell, &targets[index & 1]);
        report(
            Screen::NonPlain,
            &format!("steady_{index}"),
            tier,
            ms,
            &stats,
        );
    }
}

#[inline(never)]
fn measure_repeated_targets(
    shell: &mut AppShell<WgpuRenderer>,
    device: &wgpu::Device,
    phys: (u32, u32),
    tier: usize,
    count: usize,
) {
    for index in 0..count {
        let target = Target::create(device, phys);
        let (ms, stats) = render_full(shell, &target);
        report(
            Screen::NonPlain,
            &format!("target_{index}"),
            tier,
            ms,
            &stats,
        );
    }
}

#[inline(never)]
fn measure_repeated_resizes(
    shell: &mut AppShell<WgpuRenderer>,
    device: &wgpu::Device,
    tier: usize,
    count: usize,
) {
    for index in 0..count {
        let (w, h) = if index & 1 == 0 {
            (LOGICAL_WIDTH - 40, LOGICAL_HEIGHT - 20)
        } else {
            (LOGICAL_WIDTH, LOGICAL_HEIGHT)
        };
        let target = resize(shell, device, w, h);
        let (ms, stats) = render_full(shell, &target);
        report(
            Screen::NonPlain,
            &format!("resize_{index}"),
            tier,
            ms,
            &stats,
        );
    }
}

#[inline(never)]
fn measure_wide_resizes(
    shell: &mut AppShell<WgpuRenderer>,
    device: &wgpu::Device,
    tier: usize,
    count: usize,
) {
    for index in 0..count {
        let (w, h) = if index & 1 == 0 {
            (LOGICAL_WIDTH / 2, LOGICAL_HEIGHT / 2)
        } else {
            (LOGICAL_WIDTH, LOGICAL_HEIGHT)
        };
        let target = resize(shell, device, w, h);
        let (ms, stats) = render_full(shell, &target);
        report(
            Screen::NonPlain,
            &format!("wide_resize_{index}"),
            tier,
            ms,
            &stats,
        );
    }
}

fn main() {
    let screen = Screen::from_args();
    let tier = arg_or("tier", DEFAULT_TIER);
    let frames = arg_or("frames", DEFAULT_FRAMES).max(1);
    let Some((adapter, device, queue)) = create_headless_device() else {
        eprintln!("skipping wall_full_repaint: no wgpu adapter available");
        return;
    };

    let phys_w = LOGICAL_WIDTH * DENSITY_SCALE;
    let phys_h = LOGICAL_HEIGHT * DENSITY_SCALE;
    let mut renderer = WgpuRenderer::new(&FACES);
    renderer.init_gpu_compiling_inline_for_tests(GpuTarget::on_adapter(
        &adapter,
        Arc::clone(&device),
        queue,
        wgpu::TextureFormat::Rgba8Unorm,
    ));
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        location_key(file!(), line!(), column!()),
        move || match screen {
            Screen::Wall => WallScreen(WallLoad { tier, freeze: 0 }),
            Screen::Gauntlet => GauntletScreen(GauntletLoad { tier, freeze: 0 }),
            Screen::Patchwork => PatchworkScreen(PatchworkLoad { tier, freeze: 0 }),
            Screen::NonPlain => NonPlainScreen(tier),
        },
        (phys_w, phys_h),
        (LOGICAL_WIDTH as f32, LOGICAL_HEIGHT as f32),
        DENSITY,
    );
    let target = Target::create(&device, (phys_w, phys_h));

    let (frame0_ms, frame0_stats) = render_full(&mut shell, &target);
    report(screen, "frame0", tier, frame0_ms, &frame0_stats);

    if screen == Screen::NonPlain {
        let warmup = arg_or("warmup", 2);
        let targets_count = arg_or("targets", 6);
        let resizes_count = arg_or("resizes", 6);
        let wide_resizes_count = arg_or("wide-resizes", 6);
        let pair = [target, Target::create(&device, (phys_w, phys_h))];
        for index in 0..warmup {
            render_full(&mut shell, &pair[index & 1]);
        }
        measure_steady_repaints(&mut shell, &pair, tier, frames);
        measure_repeated_targets(&mut shell, &device, (phys_w, phys_h), tier, targets_count);
        measure_repeated_resizes(&mut shell, &device, tier, resizes_count);
        measure_wide_resizes(&mut shell, &device, tier, wide_resizes_count);
        return;
    }

    let mut steady_max_upload = 0u64;
    let mut steady_max_draws = 0u32;
    for index in 0..frames {
        let (ms, stats) = render_full(&mut shell, &target);
        steady_max_upload = steady_max_upload.max(stats.upload_bytes);
        steady_max_draws = steady_max_draws.max(stats.draw_calls);
        report(screen, &format!("repaint_{index}"), tier, ms, &stats);
    }

    if screen != Screen::Wall {
        return;
    }

    // Resize 1: shrink by 1 pt within the 4 pt tier-20 tile pitch (1280x820 ->
    // 1279x819) so column and row counts stay identical (319x198) while every
    // tile remains inside the viewport; every retained chunk stays valid.
    let same_grid_target = resize(&mut shell, &device, LOGICAL_WIDTH - 1, LOGICAL_HEIGHT - 1);
    let (same_grid_ms, same_grid_stats) = render_full(&mut shell, &same_grid_target);
    report(
        screen,
        "resize_same_grid",
        tier,
        same_grid_ms,
        &same_grid_stats,
    );

    // Resize 2: vertical grow adding 4 new rows while keeping column count
    // unchanged (319x198 -> 319x202); all prior tile chunks stay valid and only
    // the new tail uploads.
    let add_rows_target = resize(&mut shell, &device, LOGICAL_WIDTH - 1, LOGICAL_HEIGHT + 15);
    let (add_rows_ms, add_rows_stats) = render_full(&mut shell, &add_rows_target);
    report(
        screen,
        "resize_add_rows",
        tier,
        add_rows_ms,
        &add_rows_stats,
    );

    if tier == DEFAULT_TIER {
        assert_wall_tier20_budgets(
            &frame0_stats,
            steady_max_upload,
            steady_max_draws,
            &same_grid_stats,
            &add_rows_stats,
        );
    }
}
