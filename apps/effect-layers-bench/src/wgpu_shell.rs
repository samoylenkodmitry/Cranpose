use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_render_wgpu::{GpuTarget, PresentOutcome, RenderStatsSnapshot, WgpuRenderer};

use crate::{
    layout::{
        DEFAULT_DENSITY, EffectLayersScreen, EffectLayersSpec, GPU_LOGICAL_HEIGHT,
        GPU_LOGICAL_WIDTH,
    },
    report::{FramePhase, FrameSample, LaunchTracker, StepOutcome},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StepMemory {
    pub gpu_allocated_bytes: u64,
    pub wasm_memory_bytes: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SettleState {
    pub phase: FramePhase,
    // The images drawn or found current on settled steps since the last step
    // that was not settled, a bit for each.
    current: u64,
    images: usize,
}

impl SettleState {
    // A launch over `images` images rests once each of them was drawn or
    // found current on a settled step since the last step that was not.
    pub fn new(images: usize) -> Self {
        Self {
            phase: FramePhase::Settling,
            current: 0,
            images: images.clamp(1, u64::BITS as usize),
        }
    }

    // The images drawn or found current since the last step that was not
    // settled.
    pub fn current_images(&self) -> u32 {
        self.current.count_ones()
    }

    // Advances over a step on `image`; a step on an image the surface does
    // not tell apart, `None`, counts as one more image.
    pub fn advance(
        &mut self,
        tracker: &mut LaunchTracker,
        outcome: StepOutcome,
        image: Option<usize>,
        stats: Option<&RenderStatsSnapshot>,
        elapsed_ms: u64,
    ) -> Result<bool, &'static str> {
        if outcome == StepOutcome::Cancelled {
            return Ok(false);
        }
        let settled = stats.is_some_and(RenderStatsSnapshot::pipelines_settled);
        match self.phase {
            FramePhase::Settling => {
                if settled && tracker.total_frames > 0 {
                    let frame_idx = usize::try_from(tracker.total_frames - 1)
                        .expect("presented frame count fits in usize");
                    tracker.mark_settled_candidate(frame_idx, elapsed_ms);
                    let image = image.unwrap_or(self.current.count_ones() as usize);
                    self.current |= 1 << (image % self.images);
                    if self.current.count_ones() as usize >= self.images {
                        self.phase = FramePhase::Resting;
                    }
                    Ok(true)
                } else {
                    self.current = 0;
                    tracker.clear_settled_candidate();
                    Ok(false)
                }
            }
            FramePhase::Resting => {
                if settled {
                    Ok(true)
                } else {
                    Err("resting frame lost pipeline readiness")
                }
            }
        }
    }
}

// Follows the frames that change a settled picture. A launch settles on its
// final picture, which the general shape pipeline may have drawn while the
// specialized ones compile, so the first of these frames may draw with it too.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ReuseState {
    frames: u32,
    settled: u32,
    uncached: u32,
}

impl ReuseState {
    // The frames in which the pipelines have to land: five seconds at 60 Hz.
    pub const MAX_FRAMES: u32 = 300;
    const SETTLED_FRAMES: u32 = 4;
    const MAX_UNCACHED: u32 = 1;

    // Whether enough settled frames were drawn.
    pub fn is_done(&self) -> bool {
        self.settled >= Self::SETTLED_FRAMES
    }

    // Advances over a frame. Every frame after a settled one has to be
    // settled, and all but one of them have to read a kept layer.
    pub fn advance(
        &mut self,
        outcome: StepOutcome,
        stats: Option<&RenderStatsSnapshot>,
    ) -> Result<(), &'static str> {
        self.frames += 1;
        if outcome == StepOutcome::Presented
            && let Some(stats) = stats
        {
            if stats.pipelines_settled() {
                self.settled += 1;
                self.uncached += u32::from(stats.layer_cache_hits == 0);
            } else if self.settled > 0 {
                return Err("settled reuse frames lost pipeline readiness");
            }
        }
        if self.uncached > Self::MAX_UNCACHED {
            return Err("settled reuse frames read no kept layer");
        }
        if self.frames >= Self::MAX_FRAMES && !self.is_done() {
            return Err("reuse frames did not settle");
        }
        Ok(())
    }
}

pub fn step_outcome(present: PresentOutcome, stats: Option<&RenderStatsSnapshot>) -> StepOutcome {
    match present {
        // Sync rendering returns `Presented` with zeroed frame counters on a
        // kept swapchain `Repaint::Nothing` turn.
        PresentOutcome::Presented => {
            if stats.is_some_and(|s| s.submits > 0 || s.pass_count > 0 || s.copy_count > 0) {
                StepOutcome::Presented
            } else {
                StepOutcome::IdlePoll
            }
        }
        PresentOutcome::Unchanged => StepOutcome::IdlePoll,
        PresentOutcome::Cancelled(_) | PresentOutcome::NotRun => StepOutcome::Cancelled,
    }
}

pub fn record_wgpu_step(
    tracker: &mut LaunchTracker,
    present: PresentOutcome,
    stats: Option<&RenderStatsSnapshot>,
    memory: StepMemory,
    phase: FramePhase,
    elapsed_ms: u64,
) -> StepOutcome {
    let outcome = step_outcome(present, stats);
    let sample = match stats {
        Some(stats) => {
            frame_sample_from_stats(stats, memory.gpu_allocated_bytes, memory.wasm_memory_bytes)
        }
        None => FrameSample {
            retained_texture_bytes: tracker.memory.resting_retained_texture_bytes,
            transient_texture_bytes: tracker.memory.resting_transient_texture_bytes,
            layer_cache_bytes: tracker.memory.layer_cache_bytes,
            layer_cache_size: tracker.memory.layer_cache_size,
            offscreen_pool_bytes: tracker.memory.offscreen_pool_bytes,
            gpu_allocated_bytes: memory.gpu_allocated_bytes,
            wasm_memory_bytes: memory.wasm_memory_bytes,
            ..FrameSample::default()
        },
    };
    tracker.record(&sample, phase, outcome, elapsed_ms);
    outcome
}

pub fn frame_sample_from_stats(
    stats: &RenderStatsSnapshot,
    gpu_allocated_bytes: u64,
    wasm_memory_bytes: u64,
) -> FrameSample {
    FrameSample {
        pass_count: stats.pass_count,
        layer_cache_misses: stats.layer_cache_misses,
        layer_cache_hits: stats.layer_cache_hits,
        pipelines_created: stats.pipelines_created,
        retained_texture_bytes: stats.retained_texture_bytes,
        transient_texture_bytes: stats.transient_texture_bytes,
        layer_cache_bytes: stats.layer_cache_bytes,
        layer_cache_size: stats.layer_cache_size,
        offscreen_pool_bytes: stats.offscreen_pool_bytes,
        gpu_allocated_bytes,
        wasm_memory_bytes,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FirstFrameMode {
    Standard,
    AsyncWeb,
}

pub fn init_effect_shell(
    target: GpuTarget,
    spec: EffectLayersSpec,
    phys_size: (u32, u32),
    first_frame: FirstFrameMode,
) -> AppShell<WgpuRenderer> {
    let mut renderer = WgpuRenderer::new(&[]);
    renderer.init_gpu(target);
    #[cfg(target_arch = "wasm32")]
    if first_frame == FirstFrameMode::AsyncWeb {
        renderer.begin_first_frame();
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _: FirstFrameMode = first_frame;
    AppShell::new_with_size_and_density(
        renderer,
        location_key(file!(), line!(), column!()),
        move || EffectLayersScreen(spec),
        phys_size,
        (GPU_LOGICAL_WIDTH as f32, GPU_LOGICAL_HEIGHT as f32),
        DEFAULT_DENSITY,
    )
}
