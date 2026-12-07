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
    DEFAULT_DENSITY, DEFAULT_LAYERS, DEFAULT_SHADER_VARIANTS, EffectLayersScreen, EffectLayersSpec,
    GPU_LOGICAL_HEIGHT, GPU_LOGICAL_WIDTH, WATCH_LOGICAL_HEIGHT, WATCH_LOGICAL_WIDTH,
};
pub use report::{
    FramePhase, FrameSample, LaunchMetadata, LaunchReport, LaunchTracker, MemorySummary,
    distinct_rgba_samples, proc_status_footprint,
};
#[cfg(all(target_arch = "wasm32", feature = "web"))]
pub use web::run_effect_launch;
#[cfg(any(feature = "renderer-wgpu", feature = "web"))]
pub use wgpu_shell::{FirstFrameMode, frame_sample_from_stats, init_effect_shell};
