use naga::ShaderStage;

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

    const GPU_TEXT_BRUSH_EFFECT_IDENTITY: (u64, usize) =
        cranpose_ui_graphics::framework_shaders::runtime_module_identity("GPU_TEXT_BRUSH_EFFECT");

    if (source_hash, source_len) == GPU_TEXT_BRUSH_EFFECT_IDENTITY {
        return Some((
            "GPU_TEXT_BRUSH_EFFECT",
            crate::gl_templates::GPU_TEXT_BRUSH_EFFECT,
        ));
    }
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

// What a runtime shader's module tells of the shader.
#[derive(Clone, Copy)]
pub(crate) struct ModuleFacts {
    // its fragment stage ignores the pixel position
    pub(crate) position_independent: bool,
    // it asks `textureDimensions` of its input texture
    pub(crate) sizes_input: bool,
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
    let (parsed, info, facts) = match validate_runtime_shader_with_info(source, backend) {
        Ok(validated) => validated,
        Err(err) => {
            log::warn!(
                "Disabling RuntimeShader (hash={source_hash}): {err}. Falling back to pass-through."
            );
            return None;
        }
    };
    #[cfg(not(target_arch = "wasm32"))]
    let kept_parsed = (backend != wgpu::Backend::Noop && !parsed.overrides.is_empty())
        .then(|| (parsed.clone(), info));
    #[cfg(target_arch = "wasm32")]
    let _ = info;
    crate::render::pipeline_builds::record_runtime_module_fallback();
    Some(RuntimeShaderModule {
        module: device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("RuntimeShader Effect"),
            source: validated_source(source, parsed, backend),
        }),
        facts,
        #[cfg(not(target_arch = "wasm32"))]
        parsed: kept_parsed,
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

pub(super) fn build_wgsl_pipeline(
    device: &wgpu::Device,
    pipeline_cache: Option<&wgpu::PipelineCache>,
    layout: &wgpu::PipelineLayout,
    label: &str,
    module: &RuntimeShaderModule,
    constants: &[(&'static str, f64)],
    color: wgpu::ColorTargetState,
) -> wgpu::RenderPipeline {
    #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
    if let Some(name) = module.builtin_gl_name {
        let entries = (crate::render::FULLSCREEN_VS, "effect_fs");
        if let Some(list) = crate::first_screen_glsl::listing() {
            list(name, entries, constants);
        }
        if let Some(exact_module) = crate::first_screen_glsl::program(name, entries, constants)
            .and_then(|program| device.create_shader_module_glsl_templates(Some(name), program))
        {
            return crate::shared_shader::create_fullscreen_strip_pipeline(
                device,
                pipeline_cache,
                label,
                "RuntimeShader Effect Pipeline",
                layout,
                crate::shared_shader::StripStages {
                    vertex: (&exact_module, crate::render::FULLSCREEN_VS),
                    fragment: (&exact_module, "effect_fs"),
                    fragment_constants: &[],
                },
                (color, None),
            );
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    if !constants.is_empty()
        && !cranpose_core::DIAGNOSTICS.no_shader_fold.equals("1")
        && let Some(parsed) = module.parsed.as_ref()
        && let Some((vertex, fragment)) = fold_runtime_stage(
            device,
            parsed,
            ShaderStage::Vertex,
            crate::render::FULLSCREEN_VS,
            constants,
        )
        .zip(fold_runtime_stage(
            device,
            parsed,
            ShaderStage::Fragment,
            "effect_fs",
            constants,
        ))
    {
        return crate::shared_shader::create_fullscreen_strip_pipeline(
            device,
            pipeline_cache,
            label,
            "RuntimeShader Effect Pipeline",
            layout,
            crate::shared_shader::StripStages {
                vertex: (&vertex, crate::render::FULLSCREEN_VS),
                fragment: (&fragment, "effect_fs"),
                fragment_constants: &[],
            },
            (color, None),
        );
    }
    crate::shared_shader::create_fullscreen_strip_pipeline(
        device,
        pipeline_cache,
        label,
        "RuntimeShader Effect Pipeline",
        layout,
        crate::shared_shader::StripStages {
            vertex: (&module.module, crate::render::FULLSCREEN_VS),
            fragment: (&module.module, "effect_fs"),
            fragment_constants: constants,
        },
        (color, None),
    )
}

impl ModuleFacts {
    // Facts that hold of any shader.
    pub(super) const UNKNOWN: Self = Self {
        position_independent: false,
        sizes_input: true,
    };
}

// The parsed `source`, its validation info, and what it tells of the shader.
fn validate_runtime_shader_with_info(
    source: &str,
    backend: wgpu::Backend,
) -> Result<(naga::Module, naga::valid::ModuleInfo, ModuleFacts), String> {
    let (module, module_info, fragment) =
        validate_shader_source(source, backend, ("fullscreen_vs", "effect_fs"))?;
    let facts = ModuleFacts {
        position_independent: cranpose_shader_passes::fragment_position_independent(
            &module,
            &module_info,
            fragment,
        ),
        sizes_input: cranpose_shader_passes::queries_input_size(&module),
    };
    Ok((module, module_info, facts))
}

// The parsed `source` and what it tells of the shader, once it holds the
// entry points a runtime shader needs and validates for `backend`.
#[cfg(test)]
pub(super) fn validate_runtime_shader_source(
    source: &str,
    backend: wgpu::Backend,
) -> Result<(naga::Module, ModuleFacts), String> {
    let (module, _, facts) = validate_runtime_shader_with_info(source, backend)?;
    Ok((module, facts))
}

/// The parsed `source`, what validation learned of it and the index of its
/// fragment entry point, once it holds the `vertex` and `fragment` entry
/// points and validates for `backend`.
pub(super) fn validate_shader_source(
    source: &str,
    backend: wgpu::Backend,
    (vertex, fragment): (&str, &str),
) -> Result<(naga::Module, naga::valid::ModuleInfo, usize), String> {
    let module =
        naga::front::wgsl::parse_str(source).map_err(|err| format!("WGSL parse error: {err}"))?;
    let entry = |stage: ShaderStage, name: &str| {
        module
            .entry_points
            .iter()
            .position(|ep| ep.stage == stage && ep.name == name)
    };
    if entry(ShaderStage::Vertex, vertex).is_none() {
        return Err(format!("missing required vertex entry point `{vertex}`"));
    }
    let Some(fragment_index) = entry(ShaderStage::Fragment, fragment) else {
        return Err(format!(
            "missing required fragment entry point `{fragment}`"
        ));
    };

    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    let module_info = validator
        .validate(&module)
        .map_err(|err| format!("WGSL validation error: {err}"))?;

    if backend == wgpu::Backend::Gl {
        validate_glsl_portability(&module, &module_info, vertex, ShaderStage::Vertex)?;
        validate_glsl_portability(&module, &module_info, fragment, ShaderStage::Fragment)?;
    }
    Ok((module, module_info, fragment_index))
}

#[cfg(any(test, feature = "backend-gles", target_arch = "wasm32"))]
fn validate_glsl_portability(
    module: &naga::Module,
    module_info: &naga::valid::ModuleInfo,
    entry_point: &str,
    shader_stage: ShaderStage,
) -> Result<(), String> {
    use naga::back::glsl;

    let mut glsl_source = String::new();
    let options = glsl::Options {
        version: glsl::Version::new_gles(300),
        writer_flags: glsl::WriterFlags::ADJUST_COORDINATE_SPACE,
        ..Default::default()
    };
    let pipeline_options = glsl::PipelineOptions {
        shader_stage,
        entry_point: entry_point.to_string(),
        multiview: None,
    };

    let (module, module_info) = naga::back::pipeline_constants::process_overrides(
        module,
        module_info,
        Some((shader_stage, entry_point)),
        &naga::back::PipelineConstants::default(),
    )
    .map_err(|err| format!("override resolution failed for `{entry_point}`: {err}"))?;
    glsl::write_string(
        &mut glsl_source,
        &module,
        &module_info,
        &options,
        &pipeline_options,
        naga::proc::BoundsCheckPolicies::default(),
    )
    .map(|_| ())
    .map_err(|err| format!("GL/WebGL portability validation failed for `{entry_point}`: {err}"))
}

#[cfg(not(any(test, feature = "backend-gles", target_arch = "wasm32")))]
fn validate_glsl_portability(
    _module: &naga::Module,
    _module_info: &naga::valid::ModuleInfo,
    entry_point: &str,
    _shader_stage: ShaderStage,
) -> Result<(), String> {
    Err(format!(
        "GL backend active for `{entry_point}` but GL support is not compiled in \
         (enable `backend-gles`, or `renderer-wgpu-gles` on the `cranpose` crate)"
    ))
}

// The shader source wgpu takes: natively the module validation parsed, so
// wgpu does not parse the text again (the liquid glass shader is 56 KB of
// WGSL); browsers and custom (`Backend::Noop`) backends take the text so
// offline shader archives can match modules verbatim.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn validated_source(
    text: &str,
    parsed: naga::Module,
    backend: wgpu::Backend,
) -> wgpu::ShaderSource<'_> {
    if backend == wgpu::Backend::Noop {
        wgpu::ShaderSource::Wgsl(text.into())
    } else {
        wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(parsed))
    }
}

#[cfg(target_arch = "wasm32")]
pub(super) fn validated_source(
    text: &str,
    _parsed: naga::Module,
    _backend: wgpu::Backend,
) -> wgpu::ShaderSource<'_> {
    wgpu::ShaderSource::Wgsl(text.into())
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
    let (module, _) = create_app_shader_module(
        device,
        (
            cranpose_ui_graphics::framework_shaders::MESH_VOLUME_PRELUDE_WGSL,
            source,
        ),
        (backend, ("mesh_volume_vs", "mesh_volume_fs")),
        ("Scene Volume", "Leaving out the volumes"),
        |_| false,
    )?;
    Some(BuiltAppShader {
        module,
        preserves_alpha: false,
    })
}

// The module of a shaded surface's shader: `source` after the framework's
// prelude. `None`, with a warning, when it does not validate for
// `backend`.
pub(crate) fn create_shaded_shader_module(
    device: &wgpu::Device,
    source: &str,
    backend: wgpu::Backend,
) -> Option<BuiltAppShader> {
    let (module, preserves_alpha) = create_app_shader_module(
        device,
        (
            cranpose_ui_graphics::framework_shaders::MESH_SHADED_PRELUDE_WGSL,
            source,
        ),
        (backend, ("mesh_shaded_vs", "mesh_shaded_fs")),
        ("Scene Shaded Surface", "Drawing lit the surfaces"),
        shade_preserves_alpha,
    )?;
    Some(BuiltAppShader {
        module,
        preserves_alpha,
    })
}

// The module of `source` after `prelude`, labelled `label`, once it holds
// `entry_points` and validates for `backend`; otherwise `None`, with a
// warning that starts with `left_out`.
fn create_app_shader_module(
    device: &wgpu::Device,
    (prelude, source): (&str, &str),
    (backend, entry_points): (wgpu::Backend, (&str, &str)),
    (label, left_out): (&'static str, &str),
    analyze: fn(&naga::Module) -> bool,
) -> Option<(wgpu::ShaderModule, bool)> {
    let text = format!("{prelude}{source}");
    match validate_shader_source(&text, backend, entry_points) {
        Ok((parsed, _, _)) => {
            let fact = analyze(&parsed);
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: validated_source(&text, parsed, backend),
            });
            Some((module, fact))
        }
        Err(err) => {
            log::warn!("{left_out} of a shader that does not build: {err}");
            None
        }
    }
}

// Whether `fn shade(surface: ShadedSurface) -> vec4<f32>` guarantees output
// alpha >= 1 whenever `surface.color.a == 1` and never discards.
fn shade_preserves_alpha(module: &naga::Module) -> bool {
    let mut discards = false;
    for (_, f) in module.functions.iter() {
        visit_block(&f.body, &mut |stmt| {
            if matches!(stmt, naga::Statement::Kill) {
                discards = true;
            }
        });
    }
    if discards {
        return false;
    }
    let Some((_, func)) = module
        .functions
        .iter()
        .find(|(_, f)| f.name.as_deref() == Some("shade"))
    else {
        return false;
    };
    let mut returns = 0usize;
    let mut ok = true;
    visit_block(&func.body, &mut |stmt| {
        if let naga::Statement::Return { value } = stmt {
            returns += 1;
            let Some(expr) = value else {
                ok = false;
                return;
            };
            if !vec4_preserves_alpha(module, func, *expr, 8) {
                ok = false;
            }
        }
    });
    ok && returns > 0
}

fn visit_block(block: &naga::Block, f: &mut impl FnMut(&naga::Statement)) {
    for stmt in block {
        f(stmt);
        match stmt {
            naga::Statement::Block(inner) => visit_block(inner, f),
            naga::Statement::If { accept, reject, .. } => {
                visit_block(accept, f);
                visit_block(reject, f);
            }
            naga::Statement::Switch { cases, .. } => {
                for case in cases {
                    visit_block(&case.body, f);
                }
            }
            naga::Statement::Loop {
                body, continuing, ..
            } => {
                visit_block(body, f);
                visit_block(continuing, f);
            }
            _ => {}
        }
    }
}

fn is_surface_color(func: &naga::Function, expr: naga::Handle<naga::Expression>) -> bool {
    matches!(
        func.expressions[expr],
        naga::Expression::AccessIndex { base, index: 0 }
            if matches!(func.expressions[base], naga::Expression::FunctionArgument(0))
    )
}

fn is_const_at_least_one(module: &naga::Module, expr: &naga::Expression) -> bool {
    match expr {
        naga::Expression::Literal(naga::Literal::F32(v)) => *v >= 1.0,
        naga::Expression::Literal(naga::Literal::AbstractFloat(v)) => *v >= 1.0,
        naga::Expression::Constant(handle) => is_const_at_least_one(
            module,
            &module.global_expressions[module.constants[*handle].init],
        ),
        _ => false,
    }
}

fn scalar_preserves_alpha(
    module: &naga::Module,
    func: &naga::Function,
    expr: naga::Handle<naga::Expression>,
    depth: u8,
) -> bool {
    if depth == 0 {
        return false;
    }
    match &func.expressions[expr] {
        e if is_const_at_least_one(module, e) => true,
        naga::Expression::AccessIndex { base, index: 3 } => is_surface_color(func, *base),
        naga::Expression::Select { accept, reject, .. } => {
            scalar_preserves_alpha(module, func, *accept, depth - 1)
                && scalar_preserves_alpha(module, func, *reject, depth - 1)
        }
        naga::Expression::Load { pointer } => {
            let naga::Expression::LocalVariable(local) = func.expressions[*pointer] else {
                return false;
            };
            local_preserves(module, func, local, depth - 1, scalar_preserves_alpha)
        }
        _ => false,
    }
}

fn vec4_preserves_alpha(
    module: &naga::Module,
    func: &naga::Function,
    expr: naga::Handle<naga::Expression>,
    depth: u8,
) -> bool {
    if depth == 0 {
        return false;
    }
    if is_surface_color(func, expr) {
        return true;
    }
    match &func.expressions[expr] {
        naga::Expression::Compose { components, .. } => components
            .last()
            .is_some_and(|&alpha| scalar_preserves_alpha(module, func, alpha, depth - 1)),
        naga::Expression::Binary {
            op: naga::BinaryOperator::Multiply,
            left,
            right,
        } => {
            (vec4_preserves_alpha(module, func, *left, depth - 1)
                && scalar_preserves_alpha(module, func, *right, depth - 1))
                || (scalar_preserves_alpha(module, func, *left, depth - 1)
                    && vec4_preserves_alpha(module, func, *right, depth - 1))
                || (vec4_preserves_alpha(module, func, *left, depth - 1)
                    && vec4_preserves_alpha(module, func, *right, depth - 1))
        }
        naga::Expression::Select { accept, reject, .. } => {
            vec4_preserves_alpha(module, func, *accept, depth - 1)
                && vec4_preserves_alpha(module, func, *reject, depth - 1)
        }
        naga::Expression::Load { pointer } => {
            let naga::Expression::LocalVariable(local) = func.expressions[*pointer] else {
                return false;
            };
            local_preserves(module, func, local, depth - 1, vec4_preserves_alpha)
        }
        _ => false,
    }
}

fn local_preserves(
    module: &naga::Module,
    func: &naga::Function,
    local: naga::Handle<naga::LocalVariable>,
    depth: u8,
    check: fn(&naga::Module, &naga::Function, naga::Handle<naga::Expression>, u8) -> bool,
) -> bool {
    let Some(init) = func.local_variables[local].init else {
        return false;
    };
    if !check(module, func, init, depth) {
        return false;
    }
    let mut ok = true;
    visit_block(&func.body, &mut |stmt| match stmt {
        naga::Statement::Store { pointer, value } => {
            if matches!(func.expressions[*pointer], naga::Expression::LocalVariable(v) if v == local)
            {
                if !check(module, func, *value, depth) {
                    ok = false;
                }
            } else if accesses_local(func, *pointer, local) {
                ok = false;
            }
        }
        naga::Statement::Call { arguments, .. }
            if arguments
                .iter()
                .any(|&arg| accesses_local(func, arg, local)) =>
        {
            ok = false;
        }
        _ => {}
    });
    ok
}

fn accesses_local(
    func: &naga::Function,
    mut expr: naga::Handle<naga::Expression>,
    local: naga::Handle<naga::LocalVariable>,
) -> bool {
    for _ in 0..8 {
        match func.expressions[expr] {
            naga::Expression::LocalVariable(v) => return v == local,
            naga::Expression::Access { base, .. } | naga::Expression::AccessIndex { base, .. } => {
                expr = base;
            }
            _ => return false,
        }
    }
    true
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
