use cranpose_shader_passes::{AppShaderError, AppShaderFacts, AppShaderKind, AppShaderTarget};
#[cfg(any(not(target_arch = "wasm32"), feature = "gl-templates"))]
use naga::ShaderStage;

use super::PipelineFactory;

pub(super) fn declared_override(text: &'static str, name: &str) -> Option<&'static str> {
    const OVERRIDE: &str = "override ";
    text.match_indices(OVERRIDE).find_map(|(at, _)| {
        let declared = &text[at + OVERRIDE.len()..];
        declared
            .strip_prefix(name)?
            .starts_with(':')
            .then(|| &declared[..name.len()])
    })
}

#[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
fn convert_registered_gl_templates(
    templates: &'static [cranpose_ui_graphics::runtime_shader_registry::RuntimeGlslTemplate],
) -> &'static [wgpu::hal::GlslTemplate] {
    use cranpose_ui_graphics::runtime_shader_registry::{
        RuntimeGlslBinding, RuntimeGlslMacroKind, RuntimeGlslStage,
    };
    use wgpu::hal;

    let binding = |b: RuntimeGlslBinding| naga::ResourceBinding {
        group: b.group,
        binding: b.binding,
    };
    let converted: Vec<hal::GlslTemplate> = templates
        .iter()
        .map(|t| {
            let macros: Vec<hal::GlslMacro> = t
                .macros
                .iter()
                .map(|m| hal::GlslMacro {
                    constant: m.constant,
                    name: m.name,
                    kind: match m.kind {
                        RuntimeGlslMacroKind::Bool => hal::GlslMacroKind::Bool,
                        RuntimeGlslMacroKind::Sint => hal::GlslMacroKind::Sint,
                        RuntimeGlslMacroKind::Uint => hal::GlslMacroKind::Uint,
                        RuntimeGlslMacroKind::Float => hal::GlslMacroKind::Float,
                    },
                })
                .collect();
            let blocks: Vec<hal::GlslBlock> = t
                .blocks
                .iter()
                .map(|b| hal::GlslBlock {
                    name: b.name,
                    storage: b.storage,
                    binding: binding(b.binding),
                })
                .collect();
            let textures: Vec<hal::GlslTexture> = t
                .textures
                .iter()
                .map(|tx| hal::GlslTexture {
                    name: tx.name,
                    storage: tx.storage,
                    binding: binding(tx.binding),
                    sampler: tx.sampler.map(binding),
                })
                .collect();
            hal::GlslTemplate {
                entry_point: t.entry_point,
                stage: match t.stage {
                    RuntimeGlslStage::Vertex => ShaderStage::Vertex,
                    RuntimeGlslStage::Fragment => ShaderStage::Fragment,
                },
                glsl: t.glsl,
                macros: macros.leak(),
                blocks: blocks.leak(),
                textures: textures.leak(),
                varyings: t.varyings,
                clip_distance_count: t.clip_distance_count,
            }
        })
        .collect();
    converted.leak()
}

#[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
fn webgl_builtin_runtime_templates(
    source_hash: u64,
    source_len: usize,
) -> Option<(&'static str, &'static [wgpu::hal::GlslTemplate])> {
    use std::sync::{Mutex, OnceLock, PoisonError};

    type ConvertedCache = cranpose_ui_graphics::FxHashMap<
        (u64, usize),
        (&'static str, &'static [wgpu::hal::GlslTemplate]),
    >;
    static CACHE: OnceLock<Mutex<ConvertedCache>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(Default::default()));
    if let Some(&hit) = cache
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&(source_hash, source_len))
    {
        return Some(hit);
    }
    let (name, raw) =
        cranpose_ui_graphics::runtime_shader_registry::lookup_registered_gl_templates(
            source_hash,
            source_len,
        )?;
    let converted = (name, convert_registered_gl_templates(raw));
    let mut guard = cache.lock().unwrap_or_else(PoisonError::into_inner);
    let entry = *guard.entry((source_hash, source_len)).or_insert(converted);
    Some(entry)
}

// How much code the WebGL program of `shader` holds, where its GLSL was
// written ahead.
#[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
pub(super) fn program_code(shader: &cranpose_ui_graphics::RuntimeShader) -> Option<usize> {
    let (_, templates) =
        webgl_builtin_runtime_templates(shader.source_hash(), shader.source().len())?;
    let fragment = templates
        .iter()
        .find(|template| template.stage == ShaderStage::Fragment)?;
    let constant = |name: &str| {
        let mut held = shader.overrides().iter();
        held.find(|held| held.0 == name).map(|held| held.1)
    };
    Some(fragment.expand(&constant).ok()?.len())
}

// What a runtime shader's module tells of the shader.
#[derive(Clone, Copy)]
pub(crate) struct ModuleFacts {
    // its fragment stage ignores the pixel position
    pub(crate) position_independent: bool,
    // it asks `textureDimensions` of its input texture
    pub(crate) sizes_input: bool,
    // about how many operations its fragment stage runs for one pixel
    pub(crate) operations: u64,
}

pub(crate) struct RuntimeShaderModule {
    pub(super) module: wgpu::ShaderModule,
    pub(super) facts: ModuleFacts,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) parsed: Option<(naga::Module, naga::valid::ModuleInfo)>,
    #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
    pub(super) builtin_gl_name: Option<&'static str>,
}

pub(super) fn create_runtime_shader_module(
    device: &wgpu::Device,
    source: &str,
    source_hash: u64,
    backend: wgpu::Backend,
) -> Option<RuntimeShaderModule> {
    #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
    if backend == wgpu::Backend::Gl
        && let Some((name, templates)) = webgl_builtin_runtime_templates(source_hash, source.len())
        && let Some(module) = device.create_shader_module_glsl_templates(Some(name), templates)
    {
        return Some(RuntimeShaderModule {
            module,
            facts: ModuleFacts::UNKNOWN,
            builtin_gl_name: Some(name),
        });
    }
    #[cfg(target_arch = "wasm32")]
    if let Some(builtin_name) = cranpose_ui_graphics::framework_shaders::runtime_module_name(
        source_hash,
        Some(source.len()),
    ) {
        #[cfg(feature = "gl-templates")]
        let builtin_gl_name = (backend == wgpu::Backend::Gl).then(|| {
            log::warn!(
                "[runtime-shader-fallback] built-in {builtin_name} fell back to WGSL on WebGL"
            );
            builtin_name
        });
        #[cfg(not(feature = "gl-templates"))]
        let _ = builtin_name;
        crate::render::pipeline_builds::record_runtime_module_fallback();
        return Some(RuntimeShaderModule {
            module: device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("RuntimeShader Effect"),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            }),
            facts: ModuleFacts::UNKNOWN,
            #[cfg(feature = "gl-templates")]
            builtin_gl_name,
        });
    }
    let checked = match check_shader(source, AppShaderKind::Effect, backend) {
        Ok(checked) => checked,
        Err(error) => {
            log_refusal(
                &error,
                format_args!(
                    "Disabling RuntimeShader (hash={source_hash}): {error}. Falling back to pass-through."
                ),
            );
            return None;
        }
    };
    let facts = ModuleFacts {
        position_independent: checked.facts.position_independent,
        sizes_input: checked.facts.sizes_input,
        operations: checked.facts.operations,
    };
    crate::render::pipeline_builds::record_runtime_module_fallback();
    Some(RuntimeShaderModule {
        module: device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("RuntimeShader Effect"),
            source: checked.source,
        }),
        facts,
        #[cfg(not(target_arch = "wasm32"))]
        parsed: checked.parsed,
        #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
        builtin_gl_name: None,
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn fold_runtime_stage(
    device: &wgpu::Device,
    parsed: &(naga::Module, naga::valid::ModuleInfo),
    stage: ShaderStage,
    entry: &str,
    constants: &[(&str, f64)],
) -> Option<wgpu::ShaderModule> {
    use std::borrow::Cow;

    let pipeline_constants: naga::back::PipelineConstants = constants
        .iter()
        .map(|&(name, value)| (name.to_owned(), value))
        .collect();
    let (specialized, _) = naga::back::pipeline_constants::process_overrides(
        &parsed.0,
        &parsed.1,
        Some((stage, entry)),
        &pipeline_constants,
    )
    .ok()?;
    let mut folded = specialized.into_owned();
    cranpose_shader_passes::fold(&mut folded);
    if !cranpose_core::DIAGNOSTICS.no_shader_flatten.equals("1") {
        let mut flat = folded.clone();
        if cranpose_shader_passes::flatten(&mut flat).is_ok() {
            naga::compact::compact(&mut flat, naga::compact::KeepUnused::No);
            let mut validator = naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            );
            if validator.validate(&flat).is_ok() {
                return Some(device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("RuntimeShader Effect Folded"),
                    source: wgpu::ShaderSource::Naga(Cow::Owned(flat)),
                }));
            }
        }
    }
    naga::compact::compact(&mut folded, naga::compact::KeepUnused::No);
    Some(device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("RuntimeShader Effect Folded"),
        source: wgpu::ShaderSource::Naga(Cow::Owned(folded)),
    }))
}

// The pipeline of `source`, by the code that `constants` leave of it where this
// build or the browser can be given that alone. `shared` makes the module of
// the whole text.
pub(super) fn build_wgsl_pipeline<'m>(
    factory: &PipelineFactory,
    label: &str,
    #[cfg_attr(
        not(all(target_arch = "wasm32", feature = "gl-templates")),
        expect(unused_variables, reason = "native modules hold their parsed text")
    )]
    source: &str,
    shared: impl FnOnce() -> Option<&'m RuntimeShaderModule>,
    constants: &[(&'static str, f64)],
    color: wgpu::ColorTargetState,
) -> Option<wgpu::RenderPipeline> {
    let strip = |(vertex, fragment): (&wgpu::ShaderModule, &wgpu::ShaderModule),
                 constants: &[(&'static str, f64)]| {
        crate::shared_shader::create_fullscreen_strip_pipeline(
            &factory.device,
            factory.pipeline_cache.as_ref(),
            label,
            "RuntimeShader Effect Pipeline",
            &factory.layout,
            crate::shared_shader::StripStages {
                vertex: (vertex, crate::render::FULLSCREEN_VS),
                fragment: (fragment, "effect_fs"),
                fragment_constants: constants,
            },
            (color, None),
        )
    };
    #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
    if let Some(kept) = kept_module(factory, source, constants) {
        return Some(strip((&kept, &kept), constants));
    }
    let module = shared()?;
    #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
    if let Some(name) = module.builtin_gl_name {
        let entries = (crate::render::FULLSCREEN_VS, "effect_fs");
        if let Some(list) = crate::first_screen_glsl::listing() {
            list(name, entries, constants);
        }
        if let Some(exact) =
            crate::first_screen_glsl::program(name, entries, constants).and_then(|program| {
                factory
                    .device
                    .create_shader_module_glsl_templates(Some(name), program)
            })
        {
            return Some(strip((&exact, &exact), &[]));
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    if !constants.is_empty()
        && !cranpose_core::DIAGNOSTICS.no_shader_fold.equals("1")
        && let Some(parsed) = module.parsed.as_ref()
        && let Some((vertex, fragment)) = fold_runtime_stage(
            &factory.device,
            parsed,
            ShaderStage::Vertex,
            crate::render::FULLSCREEN_VS,
            constants,
        )
        .zip(fold_runtime_stage(
            &factory.device,
            parsed,
            ShaderStage::Fragment,
            "effect_fs",
            constants,
        ))
    {
        return Some(strip((&vertex, &fragment), &[]));
    }
    Some(strip((&module.module, &module.module), constants))
}

// On WebGPU, a module of the code that `constants` leave of a framework shader
// whose text tells it by `//#if` lines. Given the whole text, the browser hands
// the driver all of its code.
#[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
fn kept_module(
    factory: &PipelineFactory,
    source: &str,
    constants: &[(&'static str, f64)],
) -> Option<wgpu::ShaderModule> {
    if factory.backend != wgpu::Backend::BrowserWebGpu || !source.contains("//#if ") {
        return None;
    }
    let kept = wgpu::hal::kept_wgsl(source, constants)
        .inspect_err(|error| log::warn!("[runtime-shader] the whole text compiles: {error}"))
        .ok()?;
    Some(
        factory
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("RuntimeShader Effect"),
                source: wgpu::ShaderSource::Wgsl(kept.into()),
            }),
    )
}

// The operations a pixel of a shader whose module nobody read: many, because a
// draw that splits without need costs one frame, and its time corrects this.
const UNREAD: u64 = 1 << 17;

impl ModuleFacts {
    // Facts that hold of any shader.
    pub(super) const UNKNOWN: Self = Self {
        position_independent: false,
        sizes_input: true,
        operations: UNREAD,
    };
}

fn target_of(backend: wgpu::Backend) -> AppShaderTarget {
    if backend == wgpu::Backend::Gl {
        AppShaderTarget::Gl
    } else {
        AppShaderTarget::NotGl
    }
}

// An app's shader that passed the check for a backend.
struct CheckedShader<'a> {
    source: wgpu::ShaderSource<'a>,
    facts: AppShaderFacts,
    // an effect with override constants, whose pipelines fold it
    #[cfg(not(target_arch = "wasm32"))]
    parsed: Option<(naga::Module, naga::valid::ModuleInfo)>,
}

// Natively wgpu takes the module that the check parsed, so it does not parse
// the text again (the liquid glass shader is 56 KB of WGSL). A custom
// (`Backend::Noop`) backend takes the text, by which an offline shader archive
// finds a module.
#[cfg(not(target_arch = "wasm32"))]
fn check_shader(
    text: &str,
    kind: AppShaderKind,
    backend: wgpu::Backend,
) -> Result<CheckedShader<'_>, AppShaderError> {
    let shader = cranpose_shader_passes::AppShader::parse(text, kind, target_of(backend))?;
    let facts = shader.facts;
    if backend == wgpu::Backend::Noop {
        return Ok(CheckedShader {
            source: wgpu::ShaderSource::Wgsl(text.into()),
            facts,
            parsed: None,
        });
    }
    let parsed = (kind == AppShaderKind::Effect && !shader.module.overrides.is_empty())
        .then(|| (shader.module.clone(), shader.info));
    Ok(CheckedShader {
        source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(shader.module)),
        facts,
        parsed,
    })
}

// A page links the check only when something made an app's shader, which
// `cranpose_shader_passes::enable_app_shaders` tells.
#[cfg(target_arch = "wasm32")]
fn check_shader(
    text: &str,
    kind: AppShaderKind,
    backend: wgpu::Backend,
) -> Result<CheckedShader<'_>, AppShaderError> {
    let target = target_of(backend);
    #[cfg(feature = "gl-templates")]
    let facts = cranpose_shader_passes::check_app_shader(text, kind, target)?;
    #[cfg(not(feature = "gl-templates"))]
    let facts = cranpose_shader_passes::AppShader::parse(text, kind, target)?.facts;
    Ok(CheckedShader {
        source: wgpu::ShaderSource::Wgsl(text.into()),
        facts,
    })
}

// A shader refused for its code is the app's to mend. A page without the check
// refuses every shader, which is an error of the build.
fn log_refusal(error: &AppShaderError, message: std::fmt::Arguments<'_>) {
    let level = match error {
        AppShaderError::NotEnabled => log::Level::Error,
        _ => log::Level::Warn,
    };
    log::log!(level, "{message}");
}

// A validated app shader module and static properties read from its Naga IR.
pub(crate) struct BuiltAppShader {
    pub(crate) module: wgpu::ShaderModule,
    pub(crate) preserves_alpha: bool,
}

// The module of a volume's shader: `source` after the framework's
// prelude. `None`, with a warning, when it does not validate for
// `backend`.
pub(crate) fn create_volume_shader_module(
    device: &wgpu::Device,
    source: &str,
    backend: wgpu::Backend,
) -> Option<BuiltAppShader> {
    create_app_shader_module(
        device,
        (
            cranpose_ui_graphics::space::shader_preludes::volume()?,
            source,
        ),
        (backend, AppShaderKind::Volume),
        ("Scene Volume", "Leaving out the volumes"),
    )
}

// The module of a shaded surface's shader: `source` after the framework's
// prelude. `None`, with a warning, when it does not validate for
// `backend`.
pub(crate) fn create_shaded_shader_module(
    device: &wgpu::Device,
    source: &str,
    backend: wgpu::Backend,
) -> Option<BuiltAppShader> {
    create_app_shader_module(
        device,
        (
            cranpose_ui_graphics::space::shader_preludes::shaded()?,
            source,
        ),
        (backend, AppShaderKind::ShadedSurface),
        ("Scene Shaded Surface", "Drawing lit the surfaces"),
    )
}

// The module of `source` after `prelude`, labelled `label`, once it passes the
// check of its kind for `backend`; otherwise `None`, with a message that holds
// `left_out`.
fn create_app_shader_module(
    device: &wgpu::Device,
    (prelude, source): (&str, &str),
    (backend, kind): (wgpu::Backend, AppShaderKind),
    (label, left_out): (&'static str, &str),
) -> Option<BuiltAppShader> {
    let text = format!("{prelude}{source}");
    match check_shader(&text, kind, backend) {
        Ok(checked) => Some(BuiltAppShader {
            module: device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: checked.source,
            }),
            preserves_alpha: checked.facts.preserves_alpha,
        }),
        Err(error) => {
            log_refusal(
                &error,
                format_args!("{label}: {left_out} of a shader that does not build: {error}"),
            );
            None
        }
    }
}

pub(super) fn recorded_constants(
    record: &crate::pipeline_records::ShaderPipelineRecord,
    text: &'static str,
) -> Option<Vec<(&'static str, f64)>> {
    record
        .constants
        .iter()
        .map(|(name, value)| Some((declared_override(text, name)?, *value)))
        .collect()
}

pub(super) fn holds(overrides: &[(&'static str, f64)], (name, value): (&'static str, f64)) -> bool {
    overrides
        .iter()
        .any(|&(own, fixed)| own == name && fixed.to_bits() == value.to_bits())
}

pub(super) fn force_declared_flags(
    forced: &[&'static str],
    source: &str,
    constants: &mut Vec<(&'static str, f64)>,
) {
    for flag in forced {
        if !source.contains(&format!("override {flag}:")) {
            continue;
        }
        match constants.iter_mut().find(|(name, _)| name == flag) {
            Some(constant) => constant.1 = 1.0,
            None => constants.push((flag, 1.0)),
        }
    }
}
