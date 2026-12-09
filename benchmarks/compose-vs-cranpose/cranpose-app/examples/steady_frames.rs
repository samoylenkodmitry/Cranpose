//! The allocator calls of a bench layout's start and steady frames, through
//! the wgpu renderer's producer side without a GPU: the work a phone's UI
//! thread does for each frame. `scripts/perf/steady_ledger.sh` runs it for
//! every bench layout and compares the counts with their budgets.
//!
//! It is an example, not a bench: cargo builds benches with `panic =
//! "unwind"` whatever the profile says, and their code moves more bytes
//! than the app's `panic = "abort"` release build does. An example builds
//! with the app's release profile.
//!
//! The layout comes from the app's own command line, as on a desktop
//! (`--scenario=feed --speed=12000 --fcols=4 --ui=0.3`), in the 1280 by 820
//! point window of the desktop apps at `--density` (default 2). The run
//! starts the app with its first frame in `start`, steps `--warmup` frames,
//! then counts `--frames` frames in `steady_frames`; the gate's script sets
//! both. It prints one line of counts: the start's `malloc`, `realloc` and
//! `free` calls and the nodes it left, then those calls of the counted
//! frames and the heap bytes those frames left allocated
//! (`steady_live_bytes`).
//!
//! With `--present-images=N` the frames draw into N images of a headless
//! swapchain on a GPU, and each frame waits for the GPU to finish it. A
//! display hands a swapchain image back only after the GPU drew it, so an
//! app never runs far ahead of its GPU; this loop has no display, and
//! without the wait the heap holds every frame that the GPU has not yet
//! finished.
//!
//! Under valgrind, the stacks that hold `start` or `steady_frames` place a
//! copy or a block in its phase. Each phase also begins with a
//! `steady_frames: phase NAME` line on stderr, which places the allocator
//! calls that valgrind traces there in their phase.

use std::{alloc::System, hint::black_box, sync::Arc};

use cranpose::{launch_args_from_command_line, set_platform_launch_args};
use cranpose_app_shell::AppShell;
use cranpose_render_wgpu::{GpuTarget, WgpuRenderer, optional_device_features};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[path = "../benches/support/desktop_window.rs"]
mod desktop_window;

use desktop_window::{DesktopWindow, FRAME, arg, arg_or};

#[derive(Clone, Copy)]
struct PresentOptions {
    images: u32,
    force_full_repaint: bool,
    print_stats: bool,
}

struct PresentSurface {
    images: Vec<(wgpu::Texture, wgpu::TextureView)>,
    presented: usize,
    force_full_repaint: bool,
    print_stats: bool,
    device: Arc<wgpu::Device>,
}

impl PresentSurface {
    fn new(renderer: &mut WgpuRenderer, size: (u32, u32), options: PresentOptions) -> Self {
        let count = options.images.max(1) as usize;
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::from_env().unwrap_or_else(wgpu::Backends::all);
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference:
                wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::LowPower),
            ..wgpu::RequestAdapterOptions::default()
        }))
        .or_else(|_| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                force_fallback_adapter: true,
                ..wgpu::RequestAdapterOptions::default()
            }))
        })
        .expect("a headless wgpu adapter is required for --present-images");
        let info = adapter.get_info();
        eprintln!(
            "steady_frames: adapter {:?} {} ({:?})",
            info.backend, info.name, info.device_type
        );
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("steady_frames present surface"),
            required_features: optional_device_features(&adapter),
            required_limits: wgpu::Limits::default(),
            default_queue: wgpu::QueueDescriptor::default(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::Off,
        }))
        .expect("headless wgpu device");
        let device = Arc::new(device);
        let queue = Arc::new(queue);
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::TEXTURE_BINDING;
        let descriptor = cranpose_render_wgpu::texture_2d_descriptor(
            Some("steady_frames swapchain"),
            size,
            format,
            usage,
        );
        let images = (0..count)
            .map(|_| {
                let texture = device.create_texture(&descriptor);
                let view = texture.create_view(&Default::default());
                (texture, view)
            })
            .collect();
        renderer.init_gpu(GpuTarget::on_adapter(
            &adapter,
            Arc::clone(&device),
            queue,
            format,
        ));
        Self {
            images,
            presented: 0,
            force_full_repaint: options.force_full_repaint,
            print_stats: options.print_stats,
            device,
        }
    }

    fn frame(&mut self, shell: &mut AppShell<WgpuRenderer>) {
        let t0 = std::time::Instant::now();
        shell.update_after_exact_interval(FRAME);
        let update_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let count = self.images.len();
        let index = self.presented % count;
        let kept = !self.force_full_repaint && self.presented >= count;
        let frame_idx = self.presented;
        self.presented += 1;
        let (texture, view) = &self.images[index];
        let t1 = std::time::Instant::now();
        shell
            .renderer()
            .render_swapchain_image_for_tests(texture, view, index as u32, count as u32, kept)
            .expect("swapchain frame renders");
        let render_ms = t1.elapsed().as_secs_f64() * 1000.0;
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the GPU finishes the frame");
        if self.print_stats
            && let Some(s) = shell.renderer().last_frame_stats()
        {
            eprintln!(
                "frame={frame_idx} kept={kept} update_ms={update_ms:.2} render_ms={render_ms:.2} \
                 uploads={:.2}MB writes={} draws={} passes={} shape_passes={} shape_verts={} \
                 text_passes={} glyph_atlas_hit={} glyph_atlas_miss={} runs_collected={} \
                 text_exact={} text_shifted={} layer_hit={} layer_miss={} \
                 shadow_hit={} shadow_miss={} \
                 breaks=first:{} kind:{} pipe:{} bg:{} scis:{} uni:{} buf:{} unch:{} untrk:{}",
                s.upload_bytes as f64 / (1024.0 * 1024.0),
                s.upload_writes,
                s.draw_calls,
                s.pass_count,
                s.shape_passes,
                s.shape_vertices,
                s.text_passes,
                s.text_glyph_atlas_hits,
                s.text_glyph_atlas_misses,
                s.text_glyph_runs_collected,
                s.text_item_exact_hits,
                s.text_item_shifted_hits,
                s.layer_cache_hits,
                s.layer_cache_misses,
                s.shadow_shape_cache_hits,
                s.shadow_shape_cache_misses,
                s.batch_breaks.first,
                s.batch_breaks.kind,
                s.batch_breaks.pipeline,
                s.batch_breaks.bind_group,
                s.batch_breaks.scissor,
                s.batch_breaks.uniform,
                s.batch_breaks.buffers,
                s.batch_breaks.unchanged,
                s.batch_breaks.untracked,
            );
        }
    }

    fn settle_pipelines(&mut self, shell: &mut AppShell<WgpuRenderer>) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let needed = self.images.len();
        let mut settled = usize::from(
            shell
                .renderer()
                .last_frame_stats()
                .is_some_and(|stats| stats.pipelines_settled()),
        );
        while settled < needed {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            assert!(
                !remaining.is_zero(),
                "steady_frames pipelines did not settle before measurement: {:?}",
                shell.renderer().last_frame_stats()
            );
            if settled == 0 {
                let idle = shell.renderer().wait_for_background_pipelines(remaining);
                assert!(
                    idle || std::time::Instant::now() < deadline,
                    "steady_frames background pipelines timed out before measurement: {:?}",
                    shell.renderer().last_frame_stats()
                );
            }
            self.frame(shell);
            let complete = shell
                .renderer()
                .last_frame_stats()
                .is_some_and(|stats| stats.pipelines_settled());
            settled = if complete { settled + 1 } else { 0 };
        }
    }
}

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

fn begin(phase: &str) {
    eprintln!("steady_frames: phase {phase}");
}

fn frames_arg(name: &str) -> usize {
    arg(name)
        .and_then(|value| value.parse().ok())
        .unwrap_or_else(|| panic!("--{name}=N is needed: scripts/perf/steady_ledger.sh sets it"))
}

#[inline(never)]
fn start(
    window: DesktopWindow,
    options: PresentOptions,
) -> (AppShell<WgpuRenderer>, Option<PresentSurface>) {
    if options.images > 0 {
        let mut renderer = DesktopWindow::new_renderer();
        let mut surface = PresentSurface::new(&mut renderer, window.size, options);
        let mut shell = window.new_shell(renderer);
        surface.frame(&mut shell);
        (shell, Some(surface))
    } else {
        (window.start(), None)
    }
}

#[inline(never)]
fn steady_frames(
    shell: &mut AppShell<WgpuRenderer>,
    window: DesktopWindow,
    surface: Option<&mut PresentSurface>,
    frames: usize,
) {
    if let Some(surface) = surface {
        for _ in 0..frames {
            surface.frame(shell);
        }
    } else {
        for _ in 0..frames {
            window.frame(shell);
        }
    }
}

fn main() {
    let warmup = frames_arg("warmup");
    let frames = frames_arg("frames");
    let density: f32 = arg_or("density", 2.0);
    let present_images: u32 = arg_or("present-images", 0);
    let force_full_repaint = std::env::args().any(|a| a == "--force-full-repaint");
    let print_stats = std::env::args().any(|a| a == "--print-stats");
    set_platform_launch_args(Arc::new(launch_args_from_command_line(
        std::env::args().skip(1),
        false,
    )));
    let window = DesktopWindow::new(density);
    begin("start");
    let region = Region::new(GLOBAL);
    let options = PresentOptions {
        images: present_images,
        force_full_repaint,
        print_stats,
    };
    let (mut shell, mut surface) = start(window, options);
    let started = region.change();
    begin("warmup");
    let nodes = shell.debug_runtime_leak_stats().applier_stats.nodes_len;
    for _ in 0..warmup {
        if let Some(surface) = surface.as_mut() {
            surface.frame(&mut shell);
        } else {
            window.frame(&mut shell);
        }
    }
    if let Some(surface) = surface.as_mut() {
        surface.settle_pipelines(&mut shell);
    }
    begin("steady");
    let region = Region::new(GLOBAL);
    steady_frames(&mut shell, window, surface.as_mut(), frames);
    let steady = region.change();
    begin("end");
    black_box(&mut shell);
    // The shell's teardown is no part of the counts.
    std::mem::forget(shell);
    std::mem::forget(surface);
    // stats_alloc counts a realloc's growth or shrink in the allocated or
    // deallocated bytes already; its `bytes_reallocated` repeats it.
    let live_bytes = steady.bytes_allocated as i128 - steady.bytes_deallocated as i128;
    println!(
        "steady_frames warmup={warmup} frames={frames} start_malloc={} start_realloc={} \
         start_free={} nodes={nodes} malloc={} realloc={} free={} steady_live_bytes={live_bytes}",
        started.allocations,
        started.reallocations,
        started.deallocations,
        steady.allocations,
        steady.reallocations,
        steady.deallocations
    );
}
