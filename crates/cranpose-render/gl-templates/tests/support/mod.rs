//! Templates as the GL backend expands them.

use cranpose_gl_templates::{MacroKind, Template};

fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

/// `template` with the text `source`, as the build script writes it for the
/// GL backend.
pub(crate) fn hal_template(template: &Template, source: String) -> wgpu_hal::GlslTemplate {
    let macros: Vec<wgpu_hal::GlslMacro> = template
        .generated
        .macros
        .iter()
        .map(|(name, kind)| wgpu_hal::GlslMacro {
            constant: leak(name.clone()),
            name: leak(format!("CP_{name}")),
            kind: match kind {
                MacroKind::Bool => wgpu_hal::GlslMacroKind::Bool,
                MacroKind::Sint => wgpu_hal::GlslMacroKind::Sint,
                MacroKind::Uint => wgpu_hal::GlslMacroKind::Uint,
                MacroKind::Float => wgpu_hal::GlslMacroKind::Float,
            },
        })
        .collect();
    wgpu_hal::GlslTemplate {
        entry_point: leak(template.entry_point.clone()),
        stage: template.stage,
        glsl: Box::leak(vec![leak(source)].into_boxed_slice()),
        macros: Box::leak(macros.into_boxed_slice()),
        blocks: &[],
        textures: &[],
        varyings: &[],
        clip_distance_count: 0,
    }
}

/// The GLSL of `template` with the text `source` for a pipeline whose
/// `constants` are given by name.
pub(crate) fn expand_source(
    template: &Template,
    source: String,
    constants: &[(&str, f64)],
) -> Result<String, String> {
    let constants: naga::back::PipelineConstants = constants
        .iter()
        .map(|(name, value)| (name.to_string(), *value))
        .collect();
    hal_template(template, source).expand(&constants)
}

pub(crate) fn expand(template: &Template, constants: &[(&str, f64)]) -> Result<String, String> {
    expand_source(template, template.generated.glsl.clone(), constants)
}
