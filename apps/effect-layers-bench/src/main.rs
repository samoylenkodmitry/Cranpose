#![forbid(unsafe_code)]
#![allow(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "a benchmark prints its measurements"
)]

use std::{
    io::{self, Read as _, Write as _},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use cranpose_app_shell::AppShell;
use cranpose_render_wgpu::{
    GpuTarget, RenderStatsSnapshot, WgpuRenderer, optional_device_features, pipeline_disk_cache,
};
use effect_layers_bench::{
    DEFAULT_DENSITY, DEFAULT_LAYERS, DEFAULT_SHADER_VARIANTS, EffectLayersSpec, GPU_LOGICAL_HEIGHT,
    GPU_LOGICAL_WIDTH, LaunchTracker, distinct_rgba_samples, has_flag, parse_arg,
    proc_status_footprint, str_arg,
};

const SWAPCHAIN_IMAGES: usize = 3;
const FRAME_STEP: Duration = Duration::from_nanos(16_666_667);
const MAX_SETTLE_FRAMES: usize = 64;

struct CliArgs {
    platform: String,
    start: String,
    cache_file: Option<PathBuf>,
    layers: usize,
    shader_variants: usize,
    rest_frames: usize,
    in_flight_frames: usize,
    settle_timeout_ms: u64,
    hold_for_stdin: bool,
    verify_pixels: bool,
}

impl CliArgs {
    fn parse() -> Self {
        Self {
            platform: str_arg("platform").unwrap_or_else(|| default_platform().to_owned()),
            start: str_arg("start").unwrap_or_else(|| "first".to_owned()),
            cache_file: str_arg("cache-file").map(PathBuf::from),
            layers: parse_arg("layers", DEFAULT_LAYERS),
            shader_variants: parse_arg("shader-variants", DEFAULT_SHADER_VARIANTS),
            rest_frames: parse_arg("rest-frames", 6),
            in_flight_frames: parse_arg("in-flight-frames", 2),
            settle_timeout_ms: parse_arg("settle-timeout-ms", 30_000),
            hold_for_stdin: has_flag("hold-for-stdin"),
            verify_pixels: has_flag("verify-pixels"),
        }
    }
}

fn default_platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos-metal"
    } else if cfg!(target_os = "ios") {
        "ios-sim-metal"
    } else if cfg!(target_os = "windows") {
        "windows-dx12"
    } else if cfg!(target_os = "android") {
        "android-emu"
    } else {
        "linux-vulkan"
    }
}

fn surface_format() -> wgpu::TextureFormat {
    if cfg!(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "windows"
    )) {
        wgpu::TextureFormat::Bgra8Unorm
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    }
}

fn with_autorelease_pool<R>(f: impl FnOnce() -> R) -> R {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        objc2::rc::autoreleasepool(|_| f())
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        f()
    }
}

fn gpu_allocated_bytes(device: &wgpu::Device, stats: Option<&RenderStatsSnapshot>) -> u64 {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        let _ = (device, stats);
        use objc2_metal::{MTLCreateSystemDefaultDevice, MTLDevice as _};
        MTLCreateSystemDefaultDevice().map_or(0, |mtl| mtl.currentAllocatedSize() as u64)
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        if let Some(report) = device.generate_allocator_report() {
            return report.total_allocated_bytes;
        }
        stats.map_or(0, |s| {
            s.retained_texture_bytes
                .saturating_add(s.transient_texture_bytes)
        })
    }
}

fn create_headless_device() -> (wgpu::Adapter, Arc<wgpu::Device>, Arc<wgpu::Queue>) {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::from_env().unwrap_or_else(wgpu::Backends::all);
    let instance = wgpu::Instance::new(descriptor);
    let pref = wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::LowPower);
    let adapter = [false, true]
        .into_iter()
        .find_map(|fallback| {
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
        })
        .expect("a headless wgpu adapter is required for effect-layers-launch");
    let adapter_limits = adapter.limits();
    let limits = if adapter.get_info().backend == wgpu::Backend::Gl {
        wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter_limits)
    } else if cfg!(any(target_os = "ios", target_os = "android")) {
        wgpu::Limits::downlevel_defaults().using_resolution(adapter_limits)
    } else {
        wgpu::Limits::default().using_resolution(adapter_limits)
    };
    let memory_hints = if cfg!(any(target_os = "ios", target_os = "android")) {
        const MOBILE_BLOCK_BYTES: u64 = 8 * 1024 * 1024;
        wgpu::MemoryHints::Manual {
            suballocated_device_memory_block_size: MOBILE_BLOCK_BYTES..MOBILE_BLOCK_BYTES,
        }
    } else {
        wgpu::MemoryHints::default()
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("effect-layers-launch"),
        required_features: optional_device_features(&adapter),
        required_limits: limits,
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints,
        trace: wgpu::Trace::Off,
    }))
    .expect("request headless wgpu device");
    (adapter, Arc::new(device), Arc::new(queue))
}

fn create_swapchain_images(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> Vec<(wgpu::Texture, wgpu::TextureView)> {
    let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
        | wgpu::TextureUsages::COPY_SRC
        | wgpu::TextureUsages::COPY_DST
        | wgpu::TextureUsages::TEXTURE_BINDING;
    let desc = wgpu::TextureDescriptor {
        label: Some("effect-layers-launch swapchain"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    };
    (0..SWAPCHAIN_IMAGES)
        .map(|_| {
            let texture = device.create_texture(&desc);
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            (texture, view)
        })
        .collect()
}

fn render_next(
    shell: &mut AppShell<WgpuRenderer>,
    images: &[(wgpu::Texture, wgpu::TextureView)],
    presented: &mut usize,
    device: &wgpu::Device,
    tracker: &mut LaunchTracker,
    phase: effect_layers_bench::FramePhase,
) -> RenderStatsSnapshot {
    let index = *presented % images.len();
    let kept = *presented >= images.len();
    *presented += 1;
    let (texture, view) = &images[index];
    let stats = with_autorelease_pool(|| {
        shell.update_after_exact_interval(FRAME_STEP);
        shell
            .renderer()
            .render_swapchain_image_for_tests(
                texture,
                view,
                index as u32,
                images.len() as u32,
                kept,
            )
            .expect("swapchain frame renders");
        shell
            .renderer()
            .last_frame_stats()
            .expect("frame stats after render")
    });
    if let Some((rss, hwm)) = proc_status_footprint() {
        tracker.note_footprint_sample(rss.max(hwm));
    }
    tracker.record(
        effect_layers_bench::frame_sample_from_stats(
            &stats,
            gpu_allocated_bytes(device, Some(&stats)),
            0,
        ),
        phase,
    );
    stats
}

fn read_distinct_colors(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
) -> usize {
    let row_bytes = (width as usize) * 4;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize;
    let padded_row = row_bytes.div_ceil(align) * align;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("effect-layers-launch readback"),
        size: (padded_row * height as usize) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("effect-layers-launch readback encoder"),
    });
    let layout = wgpu::TexelCopyBufferLayout {
        offset: 0,
        bytes_per_row: Some(padded_row as u32),
        rows_per_image: Some(height),
    };
    let dst = wgpu::TexelCopyBufferInfo {
        buffer: &buffer,
        layout,
    };
    encoder.copy_texture_to_buffer(texture.as_image_copy(), dst, texture.size());
    queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv()
        .expect("readback signal")
        .expect("map readback buffer");
    let data = slice.get_mapped_range().expect("mapped readback range");
    let count = distinct_rgba_samples(&data, width, height, padded_row);
    drop(data);
    buffer.unmap();
    count
}

fn settle_launch(
    shell: &mut AppShell<WgpuRenderer>,
    images: &[(wgpu::Texture, wgpu::TextureView)],
    device: &wgpu::Device,
    tracker: &mut LaunchTracker,
    in_flight_frames: usize,
    settle_timeout_ms: u64,
) -> usize {
    let mut presented = 0usize;
    let deadline = Instant::now() + Duration::from_millis(settle_timeout_ms);
    let first_stats = render_next(
        shell,
        images,
        &mut presented,
        device,
        tracker,
        effect_layers_bench::FramePhase::Settling,
    );
    let mut settled_streak = usize::from(first_stats.pipelines_settled());
    if settled_streak == 1 {
        tracker.settled_frame = Some(0);
    }

    // Exercise immediate launch frames across the triple buffer while cold pipelines compile.
    for _ in 0..in_flight_frames {
        if settled_streak >= SWAPCHAIN_IMAGES {
            break;
        }
        let stats = render_next(
            shell,
            images,
            &mut presented,
            device,
            tracker,
            effect_layers_bench::FramePhase::Settling,
        );
        update_settled_streak(
            stats.pipelines_settled(),
            presented,
            tracker,
            &mut settled_streak,
        );
    }

    while settled_streak < SWAPCHAIN_IMAGES {
        assert!(
            presented < MAX_SETTLE_FRAMES,
            "effect-layers-launch exceeded {MAX_SETTLE_FRAMES} frames waiting for pipelines: {:?}",
            shell.renderer().last_frame_stats()
        );
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "effect-layers-launch timed out waiting for pipelines: {:?}",
            shell.renderer().last_frame_stats()
        );
        if settled_streak == 0 {
            let idle = shell.renderer().wait_for_background_pipelines(remaining);
            assert!(
                idle || Instant::now() < deadline,
                "background pipelines stayed busy past timeout"
            );
        }
        let stats = render_next(
            shell,
            images,
            &mut presented,
            device,
            tracker,
            effect_layers_bench::FramePhase::Settling,
        );
        update_settled_streak(
            stats.pipelines_settled(),
            presented,
            tracker,
            &mut settled_streak,
        );
    }
    presented
}

fn update_settled_streak(
    settled: bool,
    presented: usize,
    tracker: &mut LaunchTracker,
    settled_streak: &mut usize,
) {
    if settled {
        if tracker.settled_frame.is_none() {
            tracker.settled_frame = Some(presented - 1);
        }
        *settled_streak += 1;
    } else {
        *settled_streak = 0;
    }
}

fn main() {
    let args = CliArgs::parse();
    if let Some(cache_file) = &args.cache_file {
        pipeline_disk_cache::set_file_path(cache_file.clone());
    }
    let scale = DEFAULT_DENSITY as u32;
    let phys_w = GPU_LOGICAL_WIDTH * scale;
    let phys_h = GPU_LOGICAL_HEIGHT * scale;
    let format = surface_format();
    let (adapter, device, queue) = create_headless_device();
    let adapter_info = adapter.get_info();
    let images = create_swapchain_images(&device, phys_w, phys_h, format);

    let spec = EffectLayersSpec {
        layers: args.layers,
        shader_variants: args.shader_variants,
    };
    let mut shell = effect_layers_bench::init_effect_shell(
        GpuTarget::on_adapter(&adapter, Arc::clone(&device), Arc::clone(&queue), format),
        spec,
        (phys_w, phys_h),
        effect_layers_bench::FirstFrameMode::Standard,
    );

    let mut tracker = LaunchTracker::new();
    let mut presented = settle_launch(
        &mut shell,
        &images,
        &device,
        &mut tracker,
        args.in_flight_frames,
        args.settle_timeout_ms,
    );

    let rest_count = args.rest_frames.max(SWAPCHAIN_IMAGES);
    for _ in 0..rest_count {
        let stats = render_next(
            &mut shell,
            &images,
            &mut presented,
            &device,
            &mut tracker,
            effect_layers_bench::FramePhase::Resting,
        );
        assert!(
            stats.pipelines_settled(),
            "resting frame lost pipeline readiness: {stats:?}"
        );
    }

    with_autorelease_pool(|| {
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
    });

    let last_stats = shell.renderer().last_frame_stats();
    let gpu_resting = gpu_allocated_bytes(&device, last_stats.as_ref());
    let verify_pixels = args.verify_pixels;
    emit_report(
        tracker,
        args,
        &adapter_info,
        (phys_w, phys_h),
        rest_count,
        gpu_resting,
    );

    if verify_pixels {
        let last_tex = &images[(presented - 1) % images.len()].0;
        let colors = read_distinct_colors(&device, &queue, last_tex, phys_w, phys_h);
        assert!(
            colors >= 8,
            "effect-layers-launch rendered too few distinct colors ({colors}); expected populated screen"
        );
        eprintln!("pixel_verify distinct_sample_colors={colors}");
    }

    // Explicit drop flushes pipeline disk cache persistence watcher before process exit.
    drop(shell);
}

fn emit_report(
    tracker: LaunchTracker,
    args: CliArgs,
    adapter_info: &wgpu::AdapterInfo,
    size: (u32, u32),
    rest_count: usize,
    gpu_resting: u64,
) {
    let (resting_fp, peak_fp, source) = match proc_status_footprint() {
        Some((rss, hwm)) => (Some(rss), Some(hwm), "proc_status_rss_hwm"),
        None => (None, None, "external"),
    };
    let report = tracker.finish(
        effect_layers_bench::LaunchMetadata {
            platform: args.platform,
            start: args.start,
            adapter: format!("{} ({:?})", adapter_info.name, adapter_info.device_type),
            backend: format!("{:?}", adapter_info.backend),
            width: size.0,
            height: size.1,
            density: DEFAULT_DENSITY,
            layers: args.layers,
            shader_variants: args.shader_variants,
            rest_frames: rest_count,
            pid: std::process::id(),
        },
        resting_fp,
        peak_fp,
        source,
        Some(gpu_resting),
    );
    println!("{}", report.to_json_line());
    let _ = io::stdout().flush();

    // Hold process alive with GPU drained while the parent reads kernel footprint counters.
    if args.hold_for_stdin {
        let mut buf = [0u8; 1];
        let _ = io::stdin().read(&mut buf);
    }
}
