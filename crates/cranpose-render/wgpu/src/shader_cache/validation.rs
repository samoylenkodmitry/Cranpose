use naga::ShaderStage;

// What a runtime shader's module tells of the shader.
#[derive(Clone, Copy)]
pub(super) struct ModuleFacts {
    // its fragment stage ignores the pixel position
    pub(super) position_independent: bool,
    // it asks `textureDimensions` of its input texture
    pub(super) sizes_input: bool,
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
        position_independent: fragment_position_independent(&module, &module_info, fragment),
        sizes_input: sizes_input(&module),
    };
    Ok((module, facts))
}

// Whether any function of `module` asks the size of the input texture,
// group 0 binding 0. Sampling a transparent input gives zero at any size:
// its size is all a shader can tell of it. A texture handed to a function
// as an argument may be the input.
fn sizes_input(module: &naga::Module) -> bool {
    let input = module.global_variables.iter().find_map(|(handle, global)| {
        let binding = global.binding.as_ref()?;
        (binding.group == 0 && binding.binding == 0).then_some(handle)
    });
    let functions = module.functions.iter().map(|(_, function)| function);
    let entry_points = module.entry_points.iter().map(|entry| &entry.function);
    functions.chain(entry_points).any(|function| {
        function.expressions.iter().any(|(_, expression)| {
            let naga::Expression::ImageQuery {
                image,
                query: naga::ImageQuery::Size { .. },
            } = expression
            else {
                return false;
            };
            match function.expressions[*image] {
                naga::Expression::GlobalVariable(global) => Some(global) == input,
                _ => true,
            }
        })
    })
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

fn is_position(binding: &Option<naga::Binding>) -> bool {
    matches!(
        binding,
        Some(naga::Binding::BuiltIn(naga::BuiltIn::Position { .. }))
    )
}

fn fragment_position_independent(
    module: &naga::Module,
    info: &naga::valid::ModuleInfo,
    fragment: usize,
) -> bool {
    let function = &module.entry_points[fragment].function;
    let info = info.get_entry_point(fragment);
    function.expressions.iter().all(|(handle, expression)| {
        let naga::Expression::FunctionArgument(index) = expression else {
            return true;
        };
        let argument = &function.arguments[*index as usize];
        if is_position(&argument.binding) {
            return info[handle].ref_count == 0;
        }
        let naga::TypeInner::Struct { members, .. } = &module.types[argument.ty].inner else {
            return true;
        };
        if !members.iter().any(|member| is_position(&member.binding)) {
            return true;
        }
        let safe_uses = function
            .expressions
            .iter()
            .filter(|(_, expression)| {
                matches!(expression,
                naga::Expression::AccessIndex { base, index }
                    if *base == handle && !is_position(&members[*index as usize].binding))
            })
            .count();
        safe_uses == info[handle].ref_count
    })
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

// The module of a volume's shader: `source` after the framework's
// prelude. `None`, with a warning, when it does not validate for
// `backend`.
pub(crate) fn create_volume_shader_module(
    device: &wgpu::Device,
    source: &str,
    backend: wgpu::Backend,
) -> Option<wgpu::ShaderModule> {
    create_app_shader_module(
        device,
        (
            cranpose_ui_graphics::framework_shaders::MESH_VOLUME_PRELUDE_WGSL,
            source,
        ),
        (backend, ("mesh_volume_vs", "mesh_volume_fs")),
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
) -> Option<wgpu::ShaderModule> {
    create_app_shader_module(
        device,
        (
            cranpose_ui_graphics::framework_shaders::MESH_SHADED_PRELUDE_WGSL,
            source,
        ),
        (backend, ("mesh_shaded_vs", "mesh_shaded_fs")),
        ("Scene Shaded Surface", "Drawing lit the surfaces"),
    )
}

// The module of `source` after `prelude`, labelled `label`, once it holds
// `entry_points` and validates for `backend`; otherwise `None`, with a
// warning that starts with `left_out`.
fn create_app_shader_module(
    device: &wgpu::Device,
    (prelude, source): (&str, &str),
    (backend, entry_points): (wgpu::Backend, (&str, &str)),
    (label, left_out): (&'static str, &str),
) -> Option<wgpu::ShaderModule> {
    let text = format!("{prelude}{source}");
    match validate_shader_source(&text, backend, entry_points) {
        Ok((parsed, _, _)) => Some(device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: validated_source(&text, parsed),
        })),
        Err(err) => {
            log::warn!("{left_out} of a shader that does not build: {err}");
            None
        }
    }
}
