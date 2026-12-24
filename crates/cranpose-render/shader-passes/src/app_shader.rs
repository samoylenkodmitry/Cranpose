//! The check of an app's WGSL, before a renderer makes pipelines of it.

use naga::ShaderStage;

use crate::{
    facts::{fragment_position_independent, queries_input_size},
    operations::fragment_operations,
    shade_alpha::shade_preserves_alpha,
};

/// What an app's shader draws, which decides the entry points it needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppShaderKind {
    /// The effect of a layer.
    Effect,
    /// A volume inside a mesh.
    Volume,
    /// The surface of a mesh.
    ShadedSurface,
}

impl AppShaderKind {
    fn entry_points(self) -> [(ShaderStage, &'static str); 2] {
        let (vertex, fragment) = match self {
            Self::Effect => ("fullscreen_vs", "effect_fs"),
            Self::Volume => ("mesh_volume_vs", "mesh_volume_fs"),
            Self::ShadedSurface => ("mesh_shaded_vs", "mesh_shaded_fs"),
        };
        [
            (ShaderStage::Vertex, vertex),
            (ShaderStage::Fragment, fragment),
        ]
    }
}

/// What compiles the shader that the check reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppShaderTarget {
    /// A GL device: the shader must also have a form in GLSL ES 3.00.
    Gl,
    /// A device of any other kind.
    NotGl,
}

/// What the check learns of an app's shader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppShaderFacts {
    /// Whether the fragment stage ignores the position of its pixel.
    pub position_independent: bool,
    /// Whether the shader asks for the size of its input texture.
    pub sizes_input: bool,
    /// About how many operations the fragment stage runs for one pixel, as
    /// [`fragment_operations`] counts them.
    pub operations: u64,
    /// Whether a shaded surface is as opaque as its content.
    pub preserves_alpha: bool,
}

/// Why an app's shader cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppShaderError {
    /// The text is not WGSL.
    Parse(String),
    /// The shader lacks an entry point that its kind needs.
    MissingEntryPoint {
        /// The stage of the entry point.
        stage: ShaderStage,
        /// The name of the entry point.
        name: &'static str,
    },
    /// The WGSL breaks a rule of the language.
    Invalid(String),
    /// The shader has no form in the GLSL that a GL device compiles.
    Glsl {
        /// The name of the entry point.
        entry_point: &'static str,
        /// What GLSL lacks.
        reason: String,
    },
    /// The build has no GLSL writer.
    GlslNotBuilt {
        /// The name of the entry point.
        entry_point: &'static str,
    },
    /// Nothing called [`enable_app_shaders`](crate::enable_app_shaders).
    NotEnabled,
}

impl std::error::Error for AppShaderError {}

impl std::fmt::Display for AppShaderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Parse(reason) => write!(f, "WGSL parse error: {reason}"),
            Self::MissingEntryPoint { stage, name } => {
                let stage = match stage {
                    ShaderStage::Vertex => "vertex",
                    _ => "fragment",
                };
                write!(f, "missing required {stage} entry point `{name}`")
            }
            Self::Invalid(reason) => write!(f, "WGSL validation error: {reason}"),
            Self::Glsl {
                entry_point,
                reason,
            } => write!(
                f,
                "GL/WebGL portability validation failed for `{entry_point}`: {reason}"
            ),
            Self::GlslNotBuilt { entry_point } => write!(
                f,
                "GL backend active for `{entry_point}` but GL support is not compiled in \
                 (enable `backend-gles`, or `renderer-wgpu-gles` on the `cranpose` crate)"
            ),
            Self::NotEnabled => f.write_str(
                "this page checks no shader of an app before \
                 `cranpose_shader_passes::enable_app_shaders()`",
            ),
        }
    }
}

/// An app's shader that passed the check.
pub struct AppShader {
    /// The parsed WGSL.
    pub module: naga::Module,
    /// What validation learned of the module.
    pub info: naga::valid::ModuleInfo,
    /// What a renderer asks of the shader.
    pub facts: AppShaderFacts,
}

impl AppShader {
    /// Parses `source`, a whole shader of `kind`, and validates it for
    /// `target`.
    pub fn parse(
        source: &str,
        kind: AppShaderKind,
        target: AppShaderTarget,
    ) -> Result<Self, AppShaderError> {
        let module = naga::front::wgsl::parse_str(source)
            .map_err(|error| AppShaderError::Parse(error.to_string()))?;
        let entry_points = kind.entry_points();
        let mut fragment = 0;
        for (stage, name) in entry_points {
            fragment = module
                .entry_points
                .iter()
                .position(|entry| entry.stage == stage && entry.name == name)
                .ok_or(AppShaderError::MissingEntryPoint { stage, name })?;
        }
        let info = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .map_err(|error| AppShaderError::Invalid(error.to_string()))?;
        if target == AppShaderTarget::Gl {
            for entry_point in entry_points {
                check_glsl(&module, &info, entry_point)?;
            }
        }
        let effect = kind == AppShaderKind::Effect;
        let facts = AppShaderFacts {
            position_independent: effect && fragment_position_independent(&module, &info, fragment),
            sizes_input: effect && queries_input_size(&module),
            operations: fragment_operations(&module, &info, fragment),
            preserves_alpha: kind == AppShaderKind::ShadedSurface && shade_preserves_alpha(&module),
        };
        Ok(Self {
            module,
            info,
            facts,
        })
    }
}

#[cfg(feature = "glsl")]
fn check_glsl(
    module: &naga::Module,
    info: &naga::valid::ModuleInfo,
    (shader_stage, entry_point): (ShaderStage, &'static str),
) -> Result<(), AppShaderError> {
    use naga::back::glsl;

    let failed = |reason: String| AppShaderError::Glsl {
        entry_point,
        reason,
    };
    let options = glsl::Options {
        version: glsl::Version::new_gles(300),
        writer_flags: glsl::WriterFlags::ADJUST_COORDINATE_SPACE,
        ..Default::default()
    };
    let pipeline_options = glsl::PipelineOptions {
        shader_stage,
        entry_point: entry_point.to_owned(),
        multiview: None,
    };
    let (module, info) = naga::back::pipeline_constants::process_overrides(
        module,
        info,
        Some((shader_stage, entry_point)),
        &naga::back::PipelineConstants::default(),
    )
    .map_err(|error| failed(format!("override resolution failed: {error}")))?;
    glsl::write_string(
        &mut String::new(),
        &module,
        &info,
        &options,
        &pipeline_options,
        naga::proc::BoundsCheckPolicies::default(),
    )
    .map(drop)
    .map_err(|error| failed(error.to_string()))
}

#[cfg(not(feature = "glsl"))]
fn check_glsl(
    _module: &naga::Module,
    _info: &naga::valid::ModuleInfo,
    (_, entry_point): (ShaderStage, &'static str),
) -> Result<(), AppShaderError> {
    Err(AppShaderError::GlslNotBuilt { entry_point })
}
