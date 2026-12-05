use naga::ShaderStage;

#[cfg(not(target_arch = "wasm32"))]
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

// What a runtime shader's module tells of the shader.
#[derive(Clone, Copy)]
pub(super) struct ModuleFacts {
    // its fragment stage ignores the pixel position
    pub(super) position_independent: bool,
    // it asks `textureDimensions` of its input texture
    pub(super) sizes_input: bool,
}

pub(super) struct RuntimeShaderModule {
    pub(super) module: wgpu::ShaderModule,
    pub(super) facts: ModuleFacts,
}

pub(super) fn create_runtime_shader_module(
    device: &wgpu::Device,
    source: &str,
    source_hash: u64,
    backend: wgpu::Backend,
) -> Option<RuntimeShaderModule> {
    #[cfg(target_arch = "wasm32")]
    if crate::effect_renderer::framework_shader_sources().any(|wgsl| wgsl == source) {
        return Some(RuntimeShaderModule {
            module: device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("RuntimeShader Effect"),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            }),
            facts: ModuleFacts::UNKNOWN,
        });
    }
    let (parsed, facts) = match validate_runtime_shader_source(source, backend) {
        Ok(validated) => validated,
        Err(err) => {
            log::warn!(
                "Disabling RuntimeShader (hash={source_hash}): {err}. Falling back to pass-through."
            );
            return None;
        }
    };
    Some(RuntimeShaderModule {
        module: device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("RuntimeShader Effect"),
            source: validated_source(source, parsed),
        }),
        facts,
    })
}

impl ModuleFacts {
    // Facts that hold of any shader.
    pub(super) const UNKNOWN: Self = Self {
        position_independent: false,
        sizes_input: true,
    };
}

// The parsed `source` and what it tells of the shader, once it holds the
// entry points a runtime shader needs and validates for `backend`.
pub(super) fn validate_runtime_shader_source(
    source: &str,
    backend: wgpu::Backend,
) -> Result<(naga::Module, ModuleFacts), String> {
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
    let mut writer = glsl::Writer::new(
        &mut glsl_source,
        &module,
        &module_info,
        &options,
        &pipeline_options,
        naga::proc::BoundsCheckPolicies::default(),
    )
    .map_err(|err| format!("GL/WebGL portability validation failed for `{entry_point}`: {err}"))?;

    writer
        .write()
        .map(|_| ())
        .map_err(|err| format!("GL/WebGL portability emission failed for `{entry_point}`: {err}"))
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
// WGSL); a browser takes the text.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn validated_source(_text: &str, parsed: naga::Module) -> wgpu::ShaderSource<'static> {
    wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(parsed))
}

#[cfg(target_arch = "wasm32")]
pub(super) fn validated_source(text: &str, _parsed: naga::Module) -> wgpu::ShaderSource<'_> {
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
                source: validated_source(&text, parsed),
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

#[cfg(not(target_arch = "wasm32"))]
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
