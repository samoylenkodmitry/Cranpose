use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering},
};

use crate::{
    frame_graph::FrameCommandStats,
    gpu_stats::{self, FrameStats, FrameStatsSnapshot, gpu_stats_enabled},
};

const CACHE_MISS_WARMUP_FRAMES: u8 = 1;

#[doc(hidden)]
pub static DIAG_UPLOADS: AtomicU64 = AtomicU64::new(0);
#[doc(hidden)]
pub static DIAG_FILLS: AtomicU64 = AtomicU64::new(0);
#[doc(hidden)]
pub static DIAG_DEFERRALS: AtomicU64 = AtomicU64::new(0);
#[doc(hidden)]
pub static DIAG_PLACEHOLDERS: AtomicU64 = AtomicU64::new(0);

#[doc(hidden)]
pub fn diag_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("DIAG_EFF_FILE").is_some())
}

#[doc(hidden)]
pub fn diag_write(line: &str) {
    use std::io::Write;
    static FILE: std::sync::OnceLock<Option<Mutex<std::fs::File>>> = std::sync::OnceLock::new();
    let file = FILE.get_or_init(|| {
        let path = std::env::var_os("DIAG_EFF_FILE")?;
        std::fs::OpenOptions::new().create(true).append(true).open(path).ok().map(Mutex::new)
    });
    if let Some(file) = file {
        let mut file = file.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = writeln!(file, "{line}");
    }
}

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
    last: Option<FrameStatsSnapshot>,
    warmup_frames: u8,
    count: u64,
}

impl FrameHistory {
    // Keeps the frame's stats, and logs and prints them as asked.
    pub(super) fn close(&mut self, stats: &FrameStats, device: &wgpu::Device) {
        let snapshot = stats.snapshot();
        if crate::frame_graph::frame_graph_pass_telemetry_threshold_ms().is_some() {
            log::warn!(
                "[wgpu-render-stage:frame-stats] layer_hit={} layer_miss={} miss_px={} \
                 offscreen_acq={} offscreen_new={} isolated={} draws={}",
                snapshot.layer_cache_hits,
                snapshot.layer_cache_misses,
                snapshot.layer_cache_miss_pixels,
                snapshot.offscreen_acquires,
                snapshot.offscreen_news,
                snapshot.isolated_layer_renders,
                snapshot.draw_calls,
            );
        }
        self.last = Some(snapshot);
        if diag_on() && (snapshot.pass_count > 0 || snapshot.layer_cache_misses > 0 || snapshot.layer_cache_hits > 0) {
            diag_write(&format!("DIAG close miss={} hit={} by_kind={:?} uploads={} fills={} deferrals={} placeholders={} shadowmiss={} textmiss={} glyphmiss={} passes={} copies={} warm={} settled={}", snapshot.layer_cache_misses, snapshot.layer_cache_hits, snapshot.layer_cache_misses_by_kind, DIAG_UPLOADS.swap(0, Ordering::Relaxed), DIAG_FILLS.swap(0, Ordering::Relaxed), DIAG_DEFERRALS.swap(0, Ordering::Relaxed), DIAG_PLACEHOLDERS.swap(0, Ordering::Relaxed), snapshot.shadow_shape_cache_misses, snapshot.text_image_cache_misses, snapshot.text_glyph_atlas_misses, snapshot.pass_count, snapshot.copy_count, self.warmup_frames, snapshot.pipelines_settled()));
        }
        if self.warmup_frames > 0 {
            self.warmup_frames -= 1;
        } else if needs_warmup_frame(&snapshot) {
            self.warmup_frames = CACHE_MISS_WARMUP_FRAMES;
        }
        let gpu_stats_on = gpu_stats_enabled();
        stats.maybe_print_snapshot(snapshot, &mut self.count, gpu_stats_on);
        if gpu_stats_on && self.count.is_multiple_of(60) {
            gpu_stats::print_gpu_memory_report(device, self.count);
        }
    }

    // A frame the surface already showed takes the warm-up frame it was owed.
    pub(super) fn skip_frame(&mut self) {
        self.warmup_frames = self.warmup_frames.saturating_sub(1);
    }

    pub(super) fn last(&self) -> Option<FrameStatsSnapshot> {
        self.last
    }

    // Whether a cache the last frames missed still asks for a frame.
    pub(super) fn warming_up(&self) -> bool {
        self.warmup_frames > 0
    }

    // Adds the commands of a copy made after the frame closed.
    pub(super) fn add_command_stats(&mut self, stats: FrameCommandStats) {
        self.last = self
            .last
            .map(|snapshot| snapshot.with_command_stats_added(stats));
    }
}

fn needs_warmup_frame(snapshot: &FrameStatsSnapshot) -> bool {
    snapshot.layer_cache_misses > 0
        || snapshot.shadow_shape_cache_misses > 0
        || snapshot.text_image_cache_misses > 0
        || snapshot.text_glyph_atlas_misses > 0
}
