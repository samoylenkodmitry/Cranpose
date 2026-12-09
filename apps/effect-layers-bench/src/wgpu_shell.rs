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
    pub streak: usize,
    target: usize,
}

impl SettleState {
    pub fn new(target: usize) -> Self {
        Self {
            phase: FramePhase::Settling,
            streak: 0,
            target: target.max(1),
        }
    }

    pub fn advance(
        &mut self,
        tracker: &mut LaunchTracker,
        outcome: StepOutcome,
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
                    self.streak += 1;
                    if self.streak >= self.target {
                        self.phase = FramePhase::Resting;
                    }
                    Ok(true)
                } else {
                    self.streak = 0;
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
