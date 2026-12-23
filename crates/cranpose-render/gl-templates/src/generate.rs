//! Writes a template from WGSL, in a build script.
//!
//! The entry point's module is compacted to what the entry point reaches and
//! validated. Each side of an `if` that the pipeline constants can rule out
//! goes under a preprocessor `#if` that holds for the constants that leave
//! the side reachable, and each function under one that holds where a call
//! to it is left. The `if` itself stays, its condition reading the constants
//! as macros, so a side the constants rule out reaches the compiler empty.
//! What the constants decide is worked out as naga's pruning does it
//! (`wgpu_hal::auxil::prune`): integer and bool operations, `select`,
//! `min`, `max`, and calls of functions whose first statement returns a
//! value. A condition joins a constant to a run-time value with `&`: naga
//! writes WGSL's `&&` with a run-time side as a branch of its own.
//!
//! naga's GLSL writer neither writes directives nor reads unresolved
//! constants, so the generator marks each directive as a call to an empty
//! function, and each constant as a numbered literal, and puts the directives
//! and the macros in their place in the written text.

use std::collections::BTreeMap;

use naga::{Function, Handle, Module, Span, valid};

use crate::{
    directives::{Directive, marker},
    evaluation::{Evaluation, Validated},
    partial::Partial,
    template_code::{finish, macros, mark_constants},
    transform::{directives, rewrite},
    written::{BlockBinding, TextureBinding},
};

/// How a pipeline constant's value is written as its macro: the variants of
/// `wgpu_hal::GlslMacroKind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MacroKind {
    /// A `bool` constant, written as `0` or `1`.
    Bool,
    /// An `i32` constant.
    Sint,
    /// A `u32` constant.
    Uint,
    /// An `f32` constant.
    Float,
}

/// The template of one entry point.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
    /// The entry point's name in the WGSL.
    pub entry_point: String,
    /// The pipeline stage the entry point runs in.
    pub stage: naga::ShaderStage,
    /// The GLSL of the entry point and what a backend needs to bind it.
    pub generated: Generated,
}

/// The templates of every vertex and fragment entry point of the WGSL
/// `source`.
pub fn module_templates(source: &str) -> Result<Vec<Template>, String> {
    let module =
        naga::front::wgsl::parse_str(source).map_err(|error| error.emit_to_string(source))?;
    module
        .entry_points
        .iter()
        .filter(|entry| {
            matches!(
                entry.stage,
                naga::ShaderStage::Vertex | naga::ShaderStage::Fragment
            )
        })
        .map(|entry| {
            Ok(Template {
                entry_point: entry.name.clone(),
                stage: entry.stage,
                generated: generate(source, &entry.name, entry.stage)?,
            })
        })
        .collect()
}

/// A template as the build script writes it into the renderer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Generated {
    /// The GLSL ES 3.00 text, starting with its `#version` line, with the pipeline
    /// constants as macros and the branches they can rule out under `#if`.
    pub glsl: String,
    /// The pipeline constants a pipeline sets, each by its WGSL name, with how its
    /// value is written as a macro.
    pub macros: Vec<(String, MacroKind)>,
    /// The uniform and storage blocks the GLSL names, sorted.
    pub blocks: Vec<BlockBinding>,
    /// The textures the GLSL names, sorted.
    pub textures: Vec<TextureBinding>,
    /// Each vertex input or fragment output by name, with its location, sorted by name.
    pub varyings: Vec<(String, u32)>,
    /// How many clip distances the vertex stage writes; zero when it writes none.
    pub clip_distance_count: u32,
}

/// The template of `entry_point`, the `naga_stage` entry point of the WGSL
/// `source`, for WebGL2.
pub fn generate(
    source: &str,
    entry_point: &str,
    naga_stage: naga::ShaderStage,
) -> Result<Generated, String> {
    let (mut module, root) = stage_module(source, entry_point, naga_stage)?;
    let original = module.clone();
    let original_info = validate(&original)?;
    let shader = Validated {
        module: &original,
        info: &original_info,
    };
    let partials: Vec<Vec<Partial>> = shader
        .bodies()
        .map(|body| Evaluation::run(&shader, body, &[]).0)
        .collect();
    let (directives, reach) = directives(&shader, &partials, root);
    let markers: BTreeMap<Directive, Handle<Function>> = directives
        .iter()
        .enumerate()
        .map(|(index, (directive, _))| {
            let handle = module.functions.append(marker(index), Span::UNDEFINED);
            (directive.clone(), handle)
        })
        .collect();
    let info = validate(&module)?;
    rewrite(&mut module, &shader, &partials, &reach, &markers);
    let macros = macros(&module)?;
    mark_constants(&mut module).map_err(|error| format!("{entry_point}: {error}"))?;
    let written = crate::written::write(&module, &info, entry_point, naga_stage)?;
    Ok(Generated {
        glsl: crate::simplify::run(&finish(&written.glsl, &directives, &macros)?),
        macros: macros
            .iter()
            .filter(|constant| constant.settable)
            .map(|constant| (constant.name.clone(), constant.kind))
            .collect(),
        blocks: written.blocks,
        textures: written.textures,
        varyings: written.varyings,
        clip_distance_count: written.clip_distance_count,
    })
}

/// The WGSL `source` with its `naga_stage` entry points alone, compacted and
/// validated, and the index of `entry_point` among them. Every entry point
/// of the stage stays, so naga names each function and local alike in the
/// templates of all of them, and they share that code.
fn stage_module(
    source: &str,
    entry_point: &str,
    naga_stage: naga::ShaderStage,
) -> Result<(Module, usize), String> {
    let mut module =
        naga::front::wgsl::parse_str(source).map_err(|error| error.emit_to_string(source))?;
    module
        .entry_points
        .retain(|entry| entry.stage == naga_stage);
    let root = module
        .entry_points
        .iter()
        .position(|entry| entry.name == entry_point)
        .ok_or_else(|| format!("no {naga_stage:?} entry point {entry_point}"))?;
    naga::compact::compact(&mut module, naga::compact::KeepUnused::No);
    validate(&module)?;
    Ok((module, root))
}

pub(crate) fn validate(module: &Module) -> Result<valid::ModuleInfo, String> {
    valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::all())
        .validate(module)
        .map_err(|error| format!("{error:?}"))
}
