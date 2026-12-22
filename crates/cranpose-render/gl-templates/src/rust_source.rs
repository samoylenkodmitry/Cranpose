use std::{collections::BTreeMap, fmt::Write as _};

use crate::Template;

#[derive(Clone, Copy)]
enum OutputTarget {
    WgpuHal,
    UiGraphics,
}

/// The Rust source of a static for each of `modules`, named as given, that
/// holds the module's templates as `wgpu::hal::GlslTemplate`s, for a crate
/// that depends on `wgpu`. It imports `wgpu`'s `hal` and `naga` once and names
/// every type through them. Each piece of GLSL the templates share is written
/// once, without the indentation and the blank lines of its lines.
pub fn rust_source(modules: &[(&str, Vec<Template>)]) -> String {
    emit_rust_source(modules, OutputTarget::WgpuHal)
}

/// The Rust source of a static for each of `modules`, named as given, that
/// holds the module's templates as
/// `cranpose_ui_graphics::runtime_shader_registry::RuntimeGlslTemplate`s, for
/// crates that do not depend on `wgpu`.
pub fn rust_source_graphics(modules: &[(&str, Vec<Template>)]) -> String {
    emit_rust_source(modules, OutputTarget::UiGraphics)
}

fn emit_rust_source(modules: &[(&str, Vec<Template>)], target: OutputTarget) -> String {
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
    let mut pool: BTreeMap<String, usize> = BTreeMap::new();
    let mut pieces_out = String::new();
    let mut statics = String::new();
    for (name, templates) in modules {
        let _ = write!(statics, "pub(crate) static {name}: &[{tmpl_ty}] = &[");
        for template in templates {
            let generated = &template.generated;
            let _ = write!(
                statics,
                "{tmpl_ty} {{ entry_point: {:?}, stage: {stage_prefix}::{:?}, glsl: &[",
                template.entry_point, template.stage
            );
            for piece in pieces(&generated.glsl).map(crate::written::compact) {
                let next = pool.len();
                let index = *pool.entry(piece).or_insert_with_key(|piece| {
                    let _ = writeln!(pieces_out, "const P{next}: &str = {piece:?};");
                    next
                });
                let _ = write!(statics, "P{index},");
            }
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
                    block.name,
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
                    texture.name,
                    texture.storage,
                    resource_binding(texture.binding, target)
                );
            }
            statics.push_str("], varyings: &[");
            for (name, location) in &generated.varyings {
                let _ = write!(statics, "({name:?}, {location}),");
            }
            let _ = write!(
                statics,
                "], clip_distance_count: {} }},",
                generated.clip_distance_count
            );
        }
        statics.push_str("];\n");
    }
    format!("{header}{pieces_out}{statics}")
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
/// `OUT_DIR/<out_file>` using [`rust_source_graphics`] when targeting `wasm32`.
///
/// On non-wasm targets this is a no-op so host/native build scripts skip naga
/// lowering completely.
pub fn write_wasm_graphics_templates(
    out_file: &str,
    modules: &[(&str, &str)],
) -> Result<(), String> {
    #[expect(
        clippy::disallowed_methods,
        reason = "build script reads cargo target env"
    )]
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("wasm32") {
        return Ok(());
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "build script reads cargo OUT_DIR"
    )]
    let out = std::env::var_os("OUT_DIR").ok_or("OUT_DIR unset")?;
    let compiled = modules
        .iter()
        .map(|&(name, wgsl)| {
            crate::module_templates(wgsl)
                .map(|templates| (name, templates))
                .map_err(|error| format!("{name}: {error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    std::fs::write(
        std::path::Path::new(&out).join(out_file),
        rust_source_graphics(&compiled),
    )
    .map_err(|error| format!("write {out_file}: {error}"))
}
