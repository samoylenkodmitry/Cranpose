#![forbid(unsafe_code)]

mod cli;
mod layout;
mod report;
#[cfg(all(target_arch = "wasm32", feature = "web"))]
mod web;
#[cfg(any(feature = "renderer-wgpu", feature = "web"))]
mod wgpu_shell;

pub use cli::{has_flag, parse_arg, str_arg};
pub use layout::{
    DEFAULT_DENSITY, DEFAULT_DENSITY_SCALE, DEFAULT_LAYERS, DEFAULT_SHADER_VARIANTS,
    EffectLayersScreen, EffectLayersSpec, GPU_LOGICAL_HEIGHT, GPU_LOGICAL_WIDTH,
    WATCH_LOGICAL_HEIGHT, WATCH_LOGICAL_WIDTH,
};
pub use report::{
    DEFAULT_SPAN_SECS, FootprintSnapshot, FramePhase, FrameSample, LaunchMetadata, LaunchReport,
    LaunchTracker, MemorySummary, StepOutcome, distinct_rgba_samples, elapsed_ms_u64,
    proc_status_footprint,
};
#[cfg(all(target_arch = "wasm32", feature = "web"))]
pub use web::{render_effect_delayed_reuse, render_effect_reference, run_effect_launch};
#[cfg(any(feature = "renderer-wgpu", feature = "web"))]
pub use wgpu_shell::{
    FirstFrameMode, ReuseState, SettleState, StepMemory, frame_sample_from_stats,
    init_effect_shell, record_wgpu_step, step_outcome,
};
