use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_render_wgpu::{GpuTarget, RenderStatsSnapshot, WgpuRenderer};

use crate::{
    layout::{
        DEFAULT_DENSITY, EffectLayersScreen, EffectLayersSpec, GPU_LOGICAL_HEIGHT,
        GPU_LOGICAL_WIDTH,
    },
    report::{FrameSample, StepOutcome},
};

pub fn step_outcome_from_stats(stats: &RenderStatsSnapshot) -> StepOutcome {
    if stats.submits > 0 || stats.pass_count > 0 || stats.copy_count > 0 {
        StepOutcome::Presented
    } else {
        StepOutcome::IdlePoll
    }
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
