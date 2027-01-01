use std::{fmt::Write as _, path::PathBuf};

use crate::{ShortNames, Template, piece_runs::PieceRuns, with_decided};

#[derive(Clone, Copy)]
enum OutputTarget {
    WgpuHal,
    UiGraphics,
}

/// The Rust source of a static for each of `modules`, named as given, that
/// holds the module's templates as `wgpu::hal::GlslTemplate`s, for a crate
/// that depends on `wgpu`. It imports `wgpu`'s `hal` and `naga` once and names
/// every type through them. Each run of GLSL the templates share is written
/// once, with `names` and without the indentation and the blank lines of its
/// lines.
///
/// An error names a resource that a backend would not find in the text.
pub fn rust_source(
    modules: &[(&str, Vec<Template>)],
    names: &ShortNames,
) -> Result<String, String> {
    emit_rust_source(modules, names, OutputTarget::WgpuHal)
}

fn emit_rust_source(
    modules: &[(&str, Vec<Template>)],
    names: &ShortNames,
    target: OutputTarget,
) -> Result<String, String> {
    let (header, tmpl_ty, stage_prefix, macro_ty, macro_kind_prefix, block_ty, tex_ty) =
        match target {
            OutputTarget::WgpuHal => (
                "use wgpu::{hal, naga};\n",
                "hal::GlslTemplate",
                "naga::ShaderStage",
                "hal::GlslMacro",
                "hal::GlslMacroKind",
                "hal::GlslBlock",
                "hal::GlslTexture",
            ),
            OutputTarget::UiGraphics => (
                "use cranpose_ui_graphics::runtime_shader_registry as reg;\n",
                "reg::RuntimeGlslTemplate",
                "reg::RuntimeGlslStage",
                "reg::RuntimeGlslMacro",
                "reg::RuntimeGlslMacroKind",
                "reg::RuntimeGlslBlock",
                "reg::RuntimeGlslTexture",
            ),
        };
    let texts: Vec<_> = modules
        .iter()
        .flat_map(|(_, templates)| templates)
        .map(|template| names.shorten(&template.generated.glsl))
        .collect();
    let mut source = header.to_string();
    let mut lists = texts.iter().zip(write_pieces(&texts, &mut source));
    let mut statics = String::new();
    for (name, templates) in modules {
        let _ = write!(statics, "pub(crate) static {name}: &[{tmpl_ty}] = &[");
        for (template, (glsl, list)) in templates.iter().zip(&mut lists) {
            let generated = &template.generated;
            let _ = write!(
                statics,
                "{tmpl_ty} {{ entry_point: {:?}, stage: {stage_prefix}::{:?}, glsl: &[",
                template.entry_point, template.stage
            );
            statics.extend(list.iter().map(|piece| format!("P{piece},")));
            let found = |resource: &str| {
                let missing = || format!("{name} {}: no {resource}", template.entry_point);
                names.found(resource, glsl).ok_or_else(missing)
            };
            statics.push_str("], macros: &[");
            for (name, kind) in &generated.macros {
                let _ = write!(
                    statics,
                    "{macro_ty} {{ constant: {name:?}, name: \"CP_{name}\", kind: {macro_kind_prefix}::{kind:?} }},",
                );
            }
            statics.push_str("], blocks: &[");
            for block in &generated.blocks {
                let _ = write!(
                    statics,
                    "{block_ty} {{ name: {:?}, storage: {}, binding: {} }},",
                    found(&block.name)?,
                    block.storage,
                    resource_binding(block.binding, target)
                );
            }
            statics.push_str("], textures: &[");
            for texture in &generated.textures {
                let sampler = match texture.sampler {
                    Some(sampler) => format!("Some({})", resource_binding(sampler, target)),
                    None => "None".to_string(),
                };
                let _ = write!(
                    statics,
                    "{tex_ty} {{ name: {:?}, storage: {}, binding: {}, sampler: {sampler} }},",
                    found(&texture.name)?,
                    texture.storage,
                    resource_binding(texture.binding, target)
                );
            }
            statics.push_str("], varyings: &[");
            for (name, location) in &generated.varyings {
                let _ = write!(statics, "({:?}, {location}),", found(name)?);
            }
            let _ = write!(
                statics,
                "], clip_distance_count: {} }},",
                generated.clip_distance_count
            );
        }
        statics.push_str("];\n");
    }
    source.push_str(&statics);
    Ok(source)
}

// Writes each run of pieces of `texts` to `source` and returns the pieces of
// each text.
fn write_pieces(texts: &[String], source: &mut String) -> Vec<Vec<usize>> {
    let mut runs = PieceRuns::default();
    for glsl in texts {
        runs.push_template(pieces(glsl).map(crate::written::compact));
    }
    let (joined, lists) = runs.joined();
    let constant = |(piece, text)| format!("const P{piece}: &str = {text:?};\n");
    source.extend(joined.into_iter().map(constant));
    lists
}

/// `glsl` cut where templates are likely to share what follows: after the
/// `#version` line, each top-level declaration, each function and each
/// `#if` and `#endif`.
fn pieces(glsl: &str) -> impl Iterator<Item = &str> {
    let mut start = 0;
    let mut end = 0;
    let mut first = true;
    glsl.split_inclusive('\n').filter_map(move |line| {
        end += line.len();
        let text = line.trim_end();
        let top_level = !text.starts_with([' ', '\t', '#']);
        let cut = std::mem::take(&mut first)
            || text.starts_with('}')
            || text.starts_with("#endif")
            || text.starts_with("#if ")
            || (top_level && text.ends_with(';'))
            || end == glsl.len();
        let piece = cut.then(|| &glsl[start..end]);
        if cut {
            start = end;
        }
        piece
    })
}

fn resource_binding(binding: naga::ResourceBinding, target: OutputTarget) -> String {
    let ty = match target {
        OutputTarget::WgpuHal => "naga::ResourceBinding",
        OutputTarget::UiGraphics => "reg::RuntimeGlslBinding",
    };
    format!(
        "{ty} {{ group: {}, binding: {} }}",
        binding.group, binding.binding
    )
}

/// Compiles each `(name, wgsl)` pair into GLSL templates and writes
/// `OUT_DIR/<out_file>` with [`rust_source`], for a page. Every pipeline of a
/// page on WebGL gives the pipeline constants in `decided` their value there,
/// which is written in WGSL, so no template names them. On another target it
/// does nothing, so the build of an app runs no naga there.
pub fn write_wasm_templates(
    out_file: &str,
    modules: &[(&str, &str)],
    decided: &[(&str, &str)],
) -> Result<(), String> {
    write_wasm(out_file, modules, decided, OutputTarget::WgpuHal)
}

/// [`write_wasm_templates`] for a crate that does not depend on `wgpu`: the
/// templates are
/// `cranpose_ui_graphics::runtime_shader_registry::RuntimeGlslTemplate`s.
pub fn write_wasm_graphics_templates(
    out_file: &str,
    modules: &[(&str, &str)],
) -> Result<(), String> {
    write_wasm(out_file, modules, &[], OutputTarget::UiGraphics)
}

// A release build gives the GLSL short names and lists them in
// `OUT_DIR/<out_file>.names`. A debug build keeps the names of the WGSL, by
// which a person reads the error of a browser.
fn write_wasm(
    out_file: &str,
    modules: &[(&str, &str)],
    decided: &[(&str, &str)],
    target: OutputTarget,
) -> Result<(), String> {
    #[expect(
        clippy::disallowed_methods,
        reason = "a build script reads cargo's environment"
    )]
    let cargo = |name: &str| std::env::var(name).map_err(|error| format!("{name}: {error}"));
    if cargo("CARGO_CFG_TARGET_ARCH")? != "wasm32" {
        return Ok(());
    }
    let compiled = modules
        .iter()
        .map(|&(name, wgsl)| {
            crate::module_templates(&with_decided(wgsl, decided))
                .map(|templates| (name, templates))
                .map_err(|error| format!("{name}: {error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let names = if cargo("PROFILE")? == "release" {
        ShortNames::of_glsl(&compiled)
    } else {
        ShortNames::default()
    };
    let out = PathBuf::from(cargo("OUT_DIR")?);
    let write = |file: &str, text: String| {
        std::fs::write(out.join(file), text).map_err(|error| format!("write {file}: {error}"))
    };
    write(&format!("{out_file}.names"), names.table())?;
    write(out_file, emit_rust_source(&compiled, &names, target)?)
}
