//! Passes over a naga module that shrink a pipeline's shader stages before a
//! driver compiles them: [`fold`] decides the branches a stage's override
//! constants decide, and [`flatten`] inlines its calls and splits its struct
//! variables. The renderer runs them on each native pipeline's stages, and
//! the web build on the stages a WebGL page's first screen compiles.
//!
//! [`AppShader`] is the check of a shader that an app brings, and [`DrawCosts`]
//! decides which of its draws are too long for one submit.

mod app_shader;
mod app_shader_slot;
mod draw_bands;
mod draw_costs;
mod facts;
mod flatten;
mod fold;
mod motion_share;
mod operands;
mod operations;
mod shade_alpha;
mod trusted_backdrop;
mod whole_draws;

/// Names the code of these passes: it changes with any of their source files,
/// so a cache of the shaders that they wrote drops what other code wrote.
pub const SOURCE_KEY: u64 = match u64::from_str_radix(env!("SHADER_PASSES_SOURCE_KEY"), 10) {
    Ok(key) => key,
    Err(_) => panic!("the build script writes a number"),
};

pub use app_shader::{AppShader, AppShaderError, AppShaderFacts, AppShaderKind, AppShaderTarget};
pub use app_shader_slot::{app_draw_costs, check_app_shader, enable_app_shaders};
pub use draw_bands::{BandTurn, DrawBands, PageMotion};
pub use draw_costs::{DrawCosts, EstimatedDrawCosts, TimedDraw};
pub use facts::{fragment_position_independent, queries_input_size};
pub use flatten::{Unsupported, flatten};
pub use fold::fold;
pub use operations::fragment_operations;
pub use trusted_backdrop::{
    TrustedBackdropShaderFacts, TrustedBackdropWgslError, TrustedBackdropWgslLimits,
    validate_trusted_backdrop_module,
};
