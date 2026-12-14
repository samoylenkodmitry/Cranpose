#![deny(missing_docs)]
#![doc = include_str!("../README.md")]

mod control_pack;
mod error;
mod host;
mod lang;
#[cfg(feature = "liquid")]
mod liquid_pack;
mod shader;
mod ui;
mod value;

pub use control_pack::{ControlPack, ControlPackContext, ScriptCallback, ScriptContent};
pub use error::ScriptError;
pub use host::ScriptHost;
pub use lang::{ScriptProgram, StepBudget, exec_program, invoke_closure, parse_program};
#[cfg(feature = "liquid")]
pub use liquid_pack::LiquidControlPack;
pub use shader::{DynamicShaderHandle, MAX_SCRIPT_SHADER_UNIFORM_FLOATS, ShaderRegistry};
pub use ui::{
    DEFAULT_DRAW_STEP_LIMIT, DEFAULT_EVENT_STEP_LIMIT, DEFAULT_FRAME_STEP_LIMIT, ScriptLimits,
    ScriptSession, ScriptView,
};
pub use value::{ScriptClosure, ScriptValue};
