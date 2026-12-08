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
    DEFAULT_DENSITY, DEFAULT_DENSITY_SCALE, DEFAULT_LAYERS, DEFAULT_SHADER_VARIANTS,
    DEFAULT_SPAN_SECS, EffectLayersSpec, FootprintSnapshot, FramePhase, GPU_LOGICAL_HEIGHT,
    GPU_LOGICAL_WIDTH, LaunchMetadata, LaunchTracker, StepOutcome, distinct_rgba_samples,
    elapsed_ms_u64, has_flag, parse_arg, proc_status_footprint, str_arg,
};

const SWAPCHAIN_IMAGES: usize = 3;
const MEMORY_POLL_INTERVAL_MS: u64 = 100;

struct CliArgs {
    platform: String,
    start: String,
    cache_file: Option<PathBuf>,
    layers: usize,
    shader_variants: usize,
    rest_frames: usize,
    span_secs: u32,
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
            span_secs: parse_arg("span-secs", DEFAULT_SPAN_SECS),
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
        let _: (&wgpu::Device, Option<&RenderStatsSnapshot>) = (device, stats);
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
        memory_hints,
        ..Default::default()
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
    let desc = cranpose_render_wgpu::texture_2d_descriptor(
        Some("effect-layers-launch swapchain"),
        (width, height),
        format,
        usage,
    );
    (0..SWAPCHAIN_IMAGES)
        .map(|_| {
            let texture = device.create_texture(&desc);
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            (texture, view)
        })
        .collect()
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
        bytes_per_row: Some(u32::try_from(padded_row).expect("padded row fits in u32")),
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
        drop(tx.send(res));
    });
    drop(device.poll(wgpu::PollType::wait_indefinitely()));
    rx.recv()
        .expect("readback signal")
        .expect("map readback buffer");
    let data = slice.get_mapped_range().expect("mapped readback range");
    let count = distinct_rgba_samples(&data, width, height, padded_row);
    drop(data);
    buffer.unmap();
    count
}

struct SpanOutcome {
    tracker: LaunchTracker,
    last_presented_image: usize,
    span_elapsed_ms: u64,
}

fn advance_span_phase(
    phase: &mut FramePhase,
    settled_streak: &mut usize,
    tracker: &mut LaunchTracker,
    stats: &RenderStatsSnapshot,
    elapsed_ms: u64,
    settle_target: usize,
) {
    match *phase {
        FramePhase::Settling => {
            if stats.pipelines_settled() && tracker.total_frames > 0 {
                let frame_idx = usize::try_from(tracker.total_frames - 1)
                    .expect("presented frame count fits in usize");
                tracker.mark_settled_candidate(frame_idx, elapsed_ms);
                *settled_streak += 1;
                if *settled_streak >= settle_target {
                    *phase = FramePhase::Resting;
                }
            } else {
                *settled_streak = 0;
                tracker.clear_settled_candidate();
            }
        }
        FramePhase::Resting => {
            assert!(
                stats.pipelines_settled(),
                "resting frame lost pipeline readiness: {stats:?}"
            );
        }
    }
}

fn run_launch_span(
    process_start: Instant,
    shell: &mut AppShell<WgpuRenderer>,
    images: &[(wgpu::Texture, wgpu::TextureView)],
    device: &wgpu::Device,
    span_secs: u32,
    rest_count: usize,
) -> SpanOutcome {
    let span = Duration::from_secs(u64::from(span_secs));
    let span_ms = u64::from(span_secs) * 1000;
    let mut tracker = LaunchTracker::new(span_secs, rest_count);
    let mut slot = 0usize;
    let mut image_drawn = vec![false; images.len()];
    let mut last_presented_image = None;
    let mut phase = FramePhase::Settling;
    let mut settled_streak = 0usize;
    let mut last_mem_poll_ms = 0u64;
    let mut cached_gpu_bytes = 0u64;

    while process_start.elapsed() < span {
        let index = slot % images.len();
        let kept = image_drawn[index];
        let (texture, view) = &images[index];
        let image_index = u32::try_from(index).expect("swapchain index fits in u32");
        let image_count = u32::try_from(images.len()).expect("swapchain length fits in u32");
        let stats = with_autorelease_pool(|| {
            shell.update();
            shell
                .renderer()
                .render_swapchain_image_for_tests(texture, view, image_index, image_count, kept)
                .expect("swapchain frame renders");
            drop(device.poll(wgpu::PollType::Poll));
            shell
                .renderer()
                .last_frame_stats()
                .expect("frame stats after render")
        });
        let elapsed_ms = elapsed_ms_u64(process_start.elapsed());
        if elapsed_ms >= span_ms {
            break;
        }
        let outcome = effect_layers_bench::step_outcome_from_stats(&stats);
        let first_iteration = slot == 0;
        slot += 1;
        if outcome == StepOutcome::Presented {
            image_drawn[index] = true;
            last_presented_image = Some(index);
        }
        let sample_memory = first_iteration
            || (phase == FramePhase::Settling && outcome == StepOutcome::Presented)
            || (phase == FramePhase::Resting && tracker.resting_checks() < rest_count as u64)
            || elapsed_ms.saturating_sub(last_mem_poll_ms) >= MEMORY_POLL_INTERVAL_MS;
        if sample_memory {
            last_mem_poll_ms = elapsed_ms;
            if let Some((rss, hwm)) = proc_status_footprint() {
                tracker.note_footprint_sample(rss.max(hwm));
            }
            cached_gpu_bytes = gpu_allocated_bytes(device, Some(&stats));
        }
        let sample = effect_layers_bench::frame_sample_from_stats(&stats, cached_gpu_bytes, 0);
        tracker.record(&sample, phase, outcome, elapsed_ms);
        advance_span_phase(
            &mut phase,
            &mut settled_streak,
            &mut tracker,
            &stats,
            elapsed_ms,
            images.len(),
        );
        if outcome == StepOutcome::IdlePoll {
            // Yield during unchanged polls so background compilers and the OS make progress.
            std::thread::yield_now();
        }
    }

    let span_elapsed_ms = elapsed_ms_u64(process_start.elapsed()).max(span_ms);
    assert_eq!(
        phase,
        FramePhase::Resting,
        "effect-layers-launch did not settle within {span_secs}s (presented={}, idle_polls={}, settled_streak={settled_streak}): {:?}",
        tracker.total_frames,
        tracker.idle_polls,
        shell.renderer().last_frame_stats()
    );
    assert!(
        tracker.resting_checks() >= rest_count as u64,
        "effect-layers-launch recorded only {} resting checks within {span_secs}s (need {rest_count})",
        tracker.resting_checks()
    );
    let last_presented_image = last_presented_image
        .expect("effect-layers-launch must present at least one frame before resting");
    SpanOutcome {
        tracker,
        last_presented_image,
        span_elapsed_ms,
    }
}

fn verify_rendered_pixels(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    images: &[(wgpu::Texture, wgpu::TextureView)],
    image_index: usize,
    phys_w: u32,
    phys_h: u32,
) -> usize {
    let last_tex = &images[image_index].0;
    let colors = read_distinct_colors(device, queue, last_tex, phys_w, phys_h);
    assert!(
        colors >= 8,
        "effect-layers-launch rendered too few distinct colors ({colors}); expected populated screen"
    );
    colors
}

fn main() {
    let process_start = Instant::now();
    let args = CliArgs::parse();
    assert!(args.span_secs >= 1, "span-secs must be at least 1");
    if let Some(cache_file) = &args.cache_file {
        pipeline_disk_cache::set_file_path(cache_file.clone());
    }
    let phys_w = GPU_LOGICAL_WIDTH * DEFAULT_DENSITY_SCALE;
    let phys_h = GPU_LOGICAL_HEIGHT * DEFAULT_DENSITY_SCALE;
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

    let rest_count = args.rest_frames.max(SWAPCHAIN_IMAGES);
    let outcome = run_launch_span(
        process_start,
        &mut shell,
        &images,
        &device,
        args.span_secs,
        rest_count,
    );

    with_autorelease_pool(|| {
        drop(device.poll(wgpu::PollType::wait_indefinitely()));
    });

    let last_stats = shell.renderer().last_frame_stats();
    let gpu_resting = gpu_allocated_bytes(&device, last_stats.as_ref());
    let (resting_fp, peak_fp, source) = match proc_status_footprint() {
        Some((rss, hwm)) => (Some(rss), Some(hwm), "proc_status_rss_hwm"),
        None => (None, None, "external"),
    };
    let inline_colors = if args.verify_pixels && !args.hold_for_stdin {
        Some(verify_rendered_pixels(
            &device,
            &queue,
            &images,
            outcome.last_presented_image,
            phys_w,
            phys_h,
        ))
    } else {
        None
    };

    let report = outcome.tracker.finish(
        LaunchMetadata {
            platform: args.platform,
            start: args.start,
            adapter: format!("{} ({:?})", adapter_info.name, adapter_info.device_type),
            backend: format!("{:?}", adapter_info.backend),
            width: phys_w,
            height: phys_h,
            density: DEFAULT_DENSITY,
            layers: args.layers,
            shader_variants: args.shader_variants,
            rest_frames: rest_count,
            span_secs: args.span_secs,
            pid: std::process::id(),
        },
        outcome.span_elapsed_ms,
        &FootprintSnapshot {
            resting_bytes: resting_fp,
            kernel_peak_bytes: peak_fp,
            source,
            gpu_resting_override: Some(gpu_resting),
        },
        inline_colors,
    );
    println!("{}", report.to_json_line());
    drop(io::stdout().flush());

    // Hold process alive with GPU drained while the parent reads kernel footprint counters.
    if args.hold_for_stdin {
        let mut buf = [0u8; 1];
        drop(io::stdin().read(&mut buf));
        if args.verify_pixels {
            let colors = verify_rendered_pixels(
                &device,
                &queue,
                &images,
                outcome.last_presented_image,
                phys_w,
                phys_h,
            );
            eprintln!("pixel_verify distinct_sample_colors={colors}");
        }
    }

    // Explicit drop flushes pipeline disk cache persistence watcher before process exit.
    drop(shell);
}
