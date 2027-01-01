#![deny(missing_docs)]
//! Writes GLSL templates of WGSL shaders for WebGL2, in a build script.
//!
//! On WebGL every pipeline's shaders reach the browser as GLSL. Cranpose's
//! renderer writes its shaders in WGSL with pipeline constants, and naga
//! translating them on the page cost a first visit on a Mate 20 X about
//! 0.3 s of the page's only thread before anything showed: parsing the shape
//! shader, applying each pipeline's constants and writing its GLSL.
//!
//! A template is that GLSL written once, at build time, for one entry point:
//! each pipeline constant is a macro, and each branch and function the
//! constants can rule out is under a preprocessor `#if`. For a pipeline, the
//! GL backend of Cranpose's `wgpu` works out the `#if`s from its constants
//! and hands the browser the code they keep, as naga's pruning would
//! (`wgpu::hal::GlslTemplate`).
//!
//! A page whose first screen was recorded also fetches the exact GLSL of
//! the stages that screen compiles ([`first_screen_glsl`]): each specialized
//! by its pipeline's constants, folded and flattened.
//!
//! A release build gives the shaders of a page names of a letter or two
//! ([`ShortNames`]) and lists them beside the source that it writes.

mod analysis;
mod arithmetic;
mod condition;
mod definitions;
mod directives;
mod evaluation;
mod exact;
mod first_screen;
mod fixed;
mod function;
mod generate;
mod line;
mod partial;
mod parts;
mod piece_runs;
mod reads;
mod rust_source;
mod short_names;
mod simplify;
mod template_code;
mod transform;
mod unread;
mod wgsl_lines;
mod written;

pub use first_screen::first_screen_glsl;
pub use generate::{
    Generated, MacroKind, Template, check_wgsl, generate, module_templates, with_decided,
};
pub use rust_source::{rust_source, write_wasm_graphics_templates, write_wasm_templates};
pub use short_names::ShortNames;
pub use wgsl_lines::wgsl_with_lines;
pub use written::{BlockBinding, TextureBinding, compact};
