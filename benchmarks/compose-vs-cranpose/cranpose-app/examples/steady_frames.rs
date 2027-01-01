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
//! point window of the desktop apps at `--density` (default 2) and
//! `--font-scale` (default 1). The run starts the app with its first frame in
//! `start`, steps `--warmup` frames, then counts `--frames` frames in
//! `steady_frames`; the gate's script sets both. It prints one line of
//! counts: the start's `malloc`, `realloc` and `free` calls, the bytes its
//! reallocs kept and the nodes it left, then those of the counted frames.
//!
//! `--semantics-every=N` reads the semantics tree at the end of the start and
//! after every Nth frame of the warm-up and of the counted frames, as an
//! accessibility bridge that publishes the tree once a second does: from the
//! first read on, layout notes each node it changes for the next one.
//!
//! Under valgrind, the stacks that hold `start` or `steady_frames` place a
//! copy or a block in its phase.

use std::{hint::black_box, sync::Arc};

use cranpose::{launch_args_from_command_line, set_platform_launch_args};
use cranpose_app_shell::AppShell;
use cranpose_render_wgpu::{
    CancelReason, GpuTarget, PresentOutcome, WgpuRenderer, optional_device_features,
};

#[path = "../benches/support/desktop_window.rs"]
mod desktop_window;
#[path = "../../../../crates/cranpose-app-shell/benches/support/ledger_alloc.rs"]
mod ledger_alloc;
use desktop_window::{DesktopWindow, FRAME, arg, arg_or};
use ledger_alloc::{LEDGER, LedgerRegion};

#[derive(Clone, Copy)]
struct PresentOptions {
    images: u32,
    force_full_repaint: bool,
    print_stats: bool,
}

struct PresentSurface {
    images: Vec<(wgpu::Texture, wgpu::TextureView)>,
    // The work submitted after each image was last drawn. A swapchain hands
    // an image out again once the GPU is done with it, which bounds how far
    // the CPU runs ahead; drawing into textures does not, so the surface
    // waits for that work before it draws into the image again.
    drawn: Vec<Option<wgpu::SubmissionIndex>>,
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    presented: usize,
    force_full_repaint: bool,
    print_stats: bool,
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
            Arc::clone(&queue),
            format,
        ));
        Self {
            images,
            drawn: vec![None; count],
            device,
            queue,
            presented: 0,
            force_full_repaint: options.force_full_repaint,
            print_stats: options.print_stats,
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
        if let Some(at) = self.drawn[index].take() {
            self.device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(at),
                    timeout: None,
                })
                .expect("the GPU finishes the image's last frame");
        }
        let (texture, view) = &self.images[index];
        let t1 = std::time::Instant::now();
        // A frame deferred while the GPU ran behind is drawn again once it
        // caught up: every counted frame is drawn.
        let behind = PresentOutcome::Cancelled(CancelReason::UploadsBehind);
        loop {
            let outcome = shell
                .renderer()
                .render_swapchain_image_for_tests(texture, view, index as u32, count as u32, kept)
                .expect("swapchain frame renders");
            if outcome != behind {
                assert_eq!(outcome, PresentOutcome::Presented, "the frame is drawn");
                break;
            }
            drop(self.device.poll(wgpu::PollType::wait_indefinitely()));
        }
        self.drawn[index] = self.queue.submit(std::iter::empty());
        let render_ms = t1.elapsed().as_secs_f64() * 1000.0;
        if self.print_stats
            && let Some(s) = shell.renderer().last_frame_stats()
        {
            eprintln!(
                "frame={frame_idx} kept={kept} update_ms={update_ms:.2} render_ms={render_ms:.2} \
                 uploads={:.2}MB writes={} draws={} passes={} shape_passes={} shape_verts={} \
                 text_passes={} glyph_atlas_hit={} glyph_atlas_miss={} runs_collected={} \
                 text_exact={} text_shifted={} layer_hit={} layer_miss={} \
                 shadow_hit={} shadow_miss={} breaks={}",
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
                BreaksText(s.batch_breaks),
            );
        }
    }

    fn wait_background_pipelines(
        &self,
        shell: &mut AppShell<WgpuRenderer>,
        deadline: std::time::Instant,
    ) {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "steady_frames pipelines did not settle before measurement: {:?}",
            shell.renderer().last_frame_stats()
        );
        let idle = shell.renderer().wait_for_background_pipelines(remaining);
        assert!(
            idle || std::time::Instant::now() < deadline,
            "steady_frames background pipelines timed out before measurement: {:?}",
            shell.renderer().last_frame_stats()
        );
    }

    fn wait_initial_pipelines(&self, shell: &mut AppShell<WgpuRenderer>) {
        let deadline = std::time::Instant::now() + PIPELINE_SETTLE_TIMEOUT;
        self.wait_background_pipelines(shell, deadline);
    }

    fn frame_settled(shell: &mut AppShell<WgpuRenderer>) -> bool {
        let renderer = shell.renderer();
        renderer
            .last_frame_stats()
            .is_some_and(|stats| stats.pipelines_settled())
            && renderer.wait_for_background_pipelines(std::time::Duration::ZERO)
    }

    // Waits until every frame draws with its own pipelines and no background
    // compile is queued or running, and starts cyclic animated card scenarios
    // at a fixed phase of their cycle.
    fn settle_pipelines(
        &mut self,
        shell: &mut AppShell<WgpuRenderer>,
        warmup: usize,
        cycle_period: usize,
    ) {
        let deadline = std::time::Instant::now() + PIPELINE_SETTLE_TIMEOUT;
        let needed = self.images.len();
        // `pipelines_settled()` can already be true while specialized shape
        // pipelines finish compiling on background threads; wait unconditionally.
        self.wait_background_pipelines(shell, deadline);
        let target_phase = if cycle_period > 1 {
            (1 + warmup + needed) % cycle_period
        } else {
            0
        };
        let mut settled = 0;
        while settled < needed
            || (cycle_period > 1 && self.presented % cycle_period != target_phase)
        {
            self.wait_background_pipelines(shell, deadline);
            self.frame(shell);
            if Self::frame_settled(shell) {
                settled += 1;
            } else {
                settled = 0;
            }
        }
    }
}

const PIPELINE_SETTLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

// Animated card grids (`AnimatedCardGrid`) step each card's phase by `0.7` rad
// while `2t` advances by `1/30` rad a frame, repeating every `0.7 * 30 = 21`
// frames.
const CARD_GRID_CYCLE_FRAMES: usize = 21;

fn scenario_cycle_period() -> usize {
    match arg("scenario").as_deref() {
        Some("blurs" | "blur_shader" | "backdrop_miss" | "shadows") => CARD_GRID_CYCLE_FRAMES,
        _ => 1,
    }
}

// A frame's batch breaks as `--print-stats` prints them: `off` unless the
// build has the diagnostic switches (`--features cranpose-core/diagnostics`)
// and `CRANPOSE_GPU_STATS=1` turns them on.
struct BreaksText(cranpose_render_wgpu::BatchBreaks);

impl std::fmt::Display for BreaksText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if !cranpose_core::DIAGNOSTICS.gpu_stats.flag() {
            return f.write_str("off");
        }
        let b = self.0;
        write!(
            f,
            "first:{} kind:{} state:{} unch:{} untrk:{} pipe:{} bg:{} scis:{} uni:{} buf:{}",
            b.first,
            b.kind,
            b.state,
            b.unchanged,
            b.untracked,
            b.pipeline,
            b.bind_group,
            b.scissor,
            b.uniform,
            b.buffers,
        )
    }
}

fn frames_arg(name: &str) -> usize {
    arg(name)
        .and_then(|value| value.parse().ok())
        .unwrap_or_else(|| panic!("--{name}=N is needed: scripts/perf/steady_ledger.sh sets it"))
}

#[inline(never)]
fn start(
    window: DesktopWindow,
    present: Option<(WgpuRenderer, PresentSurface)>,
    semantics_every: usize,
) -> (AppShell<WgpuRenderer>, Option<PresentSurface>) {
    let (mut shell, surface) = if let Some((renderer, mut surface)) = present {
        let mut shell = window.new_shell(renderer);
        surface.frame(&mut shell);
        (shell, Some(surface))
    } else {
        (window.start(), None)
    };
    if semantics_every != 0 {
        shell.set_semantics_enabled(true);
        read_semantics(&mut shell, 0, semantics_every);
    }
    (shell, surface)
}

// The most `malloc` calls one frame made: a burst every few frames shows
// there and hides in the window's mean.
#[inline(never)]
fn steady_frames(
    shell: &mut AppShell<WgpuRenderer>,
    window: DesktopWindow,
    mut surface: Option<&mut PresentSurface>,
    frames: usize,
    semantics_every: usize,
) -> usize {
    let mut peak = 0;
    for frame in 0..frames {
        let region = LedgerRegion::new();
        if let Some(surface) = surface.as_deref_mut() {
            surface.frame(shell);
        } else {
            window.frame(shell);
        }
        read_semantics(shell, frame, semantics_every);
        peak = peak.max(region.change().stats.allocations);
    }
    peak
}

// Reads the semantics tree after frame `frame` when it is an `every`th one.
fn read_semantics(shell: &mut AppShell<WgpuRenderer>, frame: usize, every: usize) {
    if every != 0 && frame.is_multiple_of(every) {
        black_box(shell.semantics_tree());
    }
}

fn main() {
    let warmup = frames_arg("warmup");
    let frames = frames_arg("frames");
    let density: f32 = arg_or("density", 2.0);
    let present_images: u32 = arg_or("present-images", 0);
    let semantics_every: usize = arg_or("semantics-every", 0);
    let force_full_repaint = std::env::args().any(|a| a == "--force-full-repaint");
    let print_stats = std::env::args().any(|a| a == "--print-stats");
    set_platform_launch_args(Arc::new(launch_args_from_command_line(
        std::env::args().skip(1),
        false,
    )));
    let window = DesktopWindow::new(density);
    let options = PresentOptions {
        images: present_images,
        force_full_repaint,
        print_stats,
    };
    let present = (options.images > 0).then(|| {
        let mut renderer = DesktopWindow::new_renderer();
        let surface = PresentSurface::new(&mut renderer, window.size, options);
        (renderer, surface)
    });
    let region = LedgerRegion::new();
    let (mut shell, mut surface) = start(window, present, semantics_every);
    let started = region.change();
    if (warmup > 0 || frames > 0)
        && let Some(surface) = surface.as_ref()
    {
        surface.wait_initial_pipelines(&mut shell);
    }
    let nodes = shell.debug_runtime_leak_stats().applier_stats.nodes_len;
    for frame in 0..warmup {
        if let Some(surface) = surface.as_mut() {
            surface.frame(&mut shell);
        } else {
            window.frame(&mut shell);
        }
        read_semantics(&mut shell, frame, semantics_every);
    }
    if (warmup > 0 || frames > 0)
        && let Some(surface) = surface.as_mut()
    {
        surface.settle_pipelines(&mut shell, warmup, scenario_cycle_period());
    }
    let region = LedgerRegion::new();
    let peak_malloc = steady_frames(
        &mut shell,
        window,
        surface.as_mut(),
        frames,
        semantics_every,
    );
    let steady = region.change();
    black_box(&mut shell);
    // The shell's teardown is no part of the counts.
    std::mem::forget(shell);
    std::mem::forget(surface);
    // The heap bytes the process holds at the end of the counted frames.
    // stats_alloc counts a realloc's growth or shrink in the allocated or
    // deallocated bytes already; its `bytes_reallocated` repeats it.
    let held = LEDGER.stats();
    let live_bytes = held.bytes_allocated as i128 - held.bytes_deallocated as i128;
    println!(
        "steady_frames warmup={warmup} frames={frames} start_malloc={} start_realloc={} \
         start_free={} start_realloc_kept={} nodes={nodes} malloc={} realloc={} free={} \
         realloc_kept={} peak_malloc={peak_malloc} live_bytes={live_bytes}",
        started.stats.allocations,
        started.stats.reallocations,
        started.stats.deallocations,
        started.realloc_kept,
        steady.stats.allocations,
        steady.stats.reallocations,
        steady.stats.deallocations,
        steady.realloc_kept
    );
}
