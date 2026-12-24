use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering},
};

use crate::{
    frame_graph::FrameCommandStats,
    gpu_stats::{self, FrameStats, FrameStatsSnapshot, gpu_stats_enabled},
};

const CACHE_MISS_WARMUP_FRAMES: u8 = 1;
#[cfg(not(target_arch = "wasm32"))]
const MAX_DRAIN_SKIPS: u8 = 8;

static PRESENTED_FRAMES: AtomicU64 = AtomicU64::new(0);

// What waits for the process's first present; emptied by it.
static AFTER_FIRST_PRESENT: Mutex<Vec<Box<dyn FnOnce() + Send>>> = Mutex::new(Vec::new());

/// How many frames this process has handed to a swapchain since it started.
/// A frame drawn into a texture of the app's own, and the cleared image a
/// new surface shows before the first frame, count as none.
pub fn frames_presented() -> u64 {
    PRESENTED_FRAMES.load(Ordering::Relaxed)
}

// Hands `frame` to its swapchain.
pub(crate) fn present(queue: &wgpu::Queue, frame: wgpu::SurfaceTexture) {
    queue.present(frame);
    count_present();
}

/// Runs `action` once the process hands its first frame to a swapchain, on
/// the thread that presents it, right after the present; at once when a
/// frame was presented already. A launch measures its first frame with it,
/// as the frame clock may not tick again until something changes.
pub fn after_first_present(action: impl FnOnce() + Send + 'static) {
    let mut waiting = AFTER_FIRST_PRESENT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if PRESENTED_FRAMES.load(Ordering::Acquire) == 0 {
        waiting.push(Box::new(action));
        return;
    }
    drop(waiting);
    action();
}

pub(crate) fn count_present() {
    if PRESENTED_FRAMES.fetch_add(1, Ordering::AcqRel) == 0 {
        run_after_first_present();
    }
}

#[cold]
fn run_after_first_present() {
    let waiting = std::mem::take(
        &mut *AFTER_FIRST_PRESENT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    for action in waiting {
        action();
    }
}

// What a renderer keeps of the frames it drew: the last frame's stats, the
// frames a cache miss still asks for, and how many frames it printed.
#[derive(Default)]
pub(super) struct FrameHistory {
    last: Box<FrameStats>,
    has_last: bool,
    last_pipelines_created: u64,
    extra_commands: Option<FrameCommandStats>,
    warmup_frames: u8,
    #[cfg(not(target_arch = "wasm32"))]
    drain_skips: u8,
    count: u64,
}

impl FrameHistory {
    // Keeps the frame's stats, and logs and prints them as asked.
    pub(super) fn close(&mut self, stats: &mut Box<FrameStats>, device: &wgpu::Device) {
        if crate::frame_graph::frame_graph_pass_telemetry_threshold_ms().is_some() {
            log_frame_stats_telemetry(stats);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.drain_skips = 0;
        }
        if drawn_again_at_landing(stats) {
            self.warmup_frames = 0;
        } else if self.warmup_frames > 0 {
            self.warmup_frames -= 1;
        } else if needs_warmup_frame(stats) {
            self.warmup_frames = CACHE_MISS_WARMUP_FRAMES;
        }
        let pipelines_created = crate::render::pipelines_created();
        if gpu_stats_enabled() {
            self.print_gpu_stats(stats, pipelines_created, device);
        }
        std::mem::swap(&mut self.last, stats);
        self.has_last = true;
        self.last_pipelines_created = pipelines_created;
        self.extra_commands = None;
    }

    #[cold]
    #[inline(never)]
    fn print_gpu_stats(
        &mut self,
        stats: &FrameStats,
        pipelines_created: u64,
        device: &wgpu::Device,
    ) {
        let snapshot = stats.snapshot_with_pipelines(pipelines_created);
        stats.maybe_print_snapshot(&snapshot, &mut self.count, true);
        if self.count.is_multiple_of(60) {
            gpu_stats::print_gpu_memory_report(device, self.count);
        }
    }

    pub(super) fn last_stats(&self) -> &FrameStats {
        &self.last
    }

    // A frame the surface already showed takes the warm-up frame it was owed.
    pub(super) fn skip_frame(&mut self) {
        self.warmup_frames = self.warmup_frames.saturating_sub(1);
    }

    // Keeps polling on idle frames until submitted staging uploads retire.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn keep_draining(&mut self) {
        if self.warmup_frames == 0 && self.drain_skips < MAX_DRAIN_SKIPS {
            self.warmup_frames = 1;
            self.drain_skips += 1;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn finish_draining(&mut self) {
        self.drain_skips = 0;
    }

    pub(super) fn last(&self) -> Option<FrameStatsSnapshot> {
        self.has_last.then(|| {
            let snapshot = self
                .last
                .snapshot_with_pipelines(self.last_pipelines_created);
            match self.extra_commands {
                Some(extra) => snapshot.with_command_stats_added(extra),
                None => snapshot,
            }
        })
    }

    // Whether a cache the last frames missed still asks for a frame.
    pub(super) fn warming_up(&self) -> bool {
        self.warmup_frames > 0
    }

    // Adds the commands of a copy made after the frame closed.
    pub(super) fn add_command_stats(&mut self, stats: FrameCommandStats) {
        if self.has_last {
            match &mut self.extra_commands {
                Some(existing) => *existing += stats,
                None => self.extra_commands = Some(stats),
            }
        }
    }
}

#[cold]
#[inline(never)]
fn log_frame_stats_telemetry(stats: &FrameStats) {
    log::warn!(
        "[wgpu-render-stage:frame-stats] layer_hit={} layer_miss={} miss_px={} \
         offscreen_acq={} offscreen_new={} isolated={} draws={}",
        stats.layer_cache_hits.get(),
        stats.layer_cache_misses.get(),
        stats.layer_cache_miss_pixels.get(),
        stats.offscreen_acquires.get(),
        stats.offscreen_news.get(),
        stats.isolated_layer_renders.get(),
        stats.draw_calls.get(),
    );
}

// Whether a page draws this frame again once the pipelines of its placeholders
// land. That frame fills the caches. One before it would show this picture a
// second time, and its own pipelines would land apart from these.
fn drawn_again_at_landing(stats: &FrameStats) -> bool {
    cfg!(target_arch = "wasm32")
        && (stats.placeholder_draws.get() > 0
            || stats.instant_draws.get() > 0
            || stats.kept_stand_in_pixels.get() > 0)
}

fn needs_warmup_frame(stats: &FrameStats) -> bool {
    stats.layer_cache_misses.get() > 0
        || stats.shadow_shape_cache_misses.get() > 0
        || stats.text_image_cache_misses.get() > 0
        || stats.text_glyph_atlas_misses.get() > 0
}
