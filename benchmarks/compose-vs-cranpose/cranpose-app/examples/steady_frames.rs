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
//! frames.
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

struct PresentSurface {
    images: Vec<(wgpu::Texture, wgpu::TextureView)>,
    presented: usize,
}

impl PresentSurface {
    fn new(renderer: &mut WgpuRenderer, size: (u32, u32), count: u32) -> Self {
        let count = count.max(1) as usize;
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
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("steady_frames present surface"),
            required_features: optional_device_features(&adapter),
            required_limits: wgpu::Limits::default(),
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
        let descriptor = wgpu::TextureDescriptor {
            label: Some("steady_frames swapchain"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        };
        let images = (0..count)
            .map(|_| {
                let texture = device.create_texture(&descriptor);
                let view = texture.create_view(&Default::default());
                (texture, view)
            })
            .collect();
        renderer.init_gpu(GpuTarget::on_adapter(&adapter, device, queue, format));
        Self {
            images,
            presented: 0,
        }
    }

    fn frame(&mut self, shell: &mut AppShell<WgpuRenderer>) {
        shell.update_after_exact_interval(FRAME);
        let count = self.images.len();
        let index = self.presented % count;
        let kept = self.presented >= count;
        self.presented += 1;
        let (texture, view) = &self.images[index];
        shell
            .renderer()
            .render_swapchain_image_for_tests(texture, view, index as u32, count as u32, kept)
            .expect("swapchain frame renders");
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
    present_images: u32,
) -> (AppShell<WgpuRenderer>, Option<PresentSurface>) {
    if present_images > 0 {
        let mut renderer = DesktopWindow::new_renderer();
        let mut surface = PresentSurface::new(&mut renderer, window.size, present_images);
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
    set_platform_launch_args(Arc::new(launch_args_from_command_line(
        std::env::args().skip(1),
        false,
    )));
    let window = DesktopWindow::new(density);
    begin("start");
    let region = Region::new(GLOBAL);
    let (mut shell, mut surface) = start(window, present_images);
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
    begin("steady");
    let region = Region::new(GLOBAL);
    steady_frames(&mut shell, window, surface.as_mut(), frames);
    let steady = region.change();
    begin("end");
    black_box(&mut shell);
    // The shell's teardown is no part of the counts.
    std::mem::forget(shell);
    std::mem::forget(surface);
    // The heap bytes the process holds at the end of the counted frames.
    let held = GLOBAL.stats();
    let live_bytes = held.bytes_allocated as i128 - held.bytes_deallocated as i128
        + held.bytes_reallocated as i128;
    println!(
        "steady_frames warmup={warmup} frames={frames} start_malloc={} start_realloc={} \
         start_free={} nodes={nodes} malloc={} realloc={} free={} live_bytes={live_bytes}",
        started.allocations,
        started.reallocations,
        started.deallocations,
        steady.allocations,
        steady.reallocations,
        steady.deallocations
    );
}
