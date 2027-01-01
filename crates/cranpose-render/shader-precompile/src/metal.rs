// Build-time Naga WGSL -> MSL -> AIR -> single `.metallib` compiler for Apple targets.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use naga::{ResourceBinding, ShaderStage, back::msl};

use crate::analyze::{AnalyzedShader, fnv1a_bytes};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AppleSdk {
    Ios,
    IosSimulator,
    MacOs,
}

impl AppleSdk {
    pub(crate) fn sdk_name(self) -> &'static str {
        match self {
            Self::Ios => "iphoneos",
            Self::IosSimulator => "iphonesimulator",
            Self::MacOs => "macosx",
        }
    }

    fn metal_std(self) -> &'static str {
        match self {
            Self::Ios | Self::IosSimulator => "-std=ios-metal2.4",
            Self::MacOs => "-std=macos-metal2.4",
        }
    }

    fn min_os_flag(self) -> &'static str {
        match self {
            Self::Ios => "-mios-version-min=15.0",
            Self::IosSimulator => "-mios-simulator-version-min=15.0",
            Self::MacOs => "-mmacosx-version-min=12.0",
        }
    }
}

pub(crate) fn xcrun_cmd(sdk: AppleSdk) -> Command {
    let mut cmd = Command::new("xcrun");
    // Strip ambient Apple deployment target / SDK variables so cross-compiling
    // (for example building `iphonesimulator` under `MACOSX_DEPLOYMENT_TARGET`)
    // never stamps the wrong target triple into AIR bitcode.
    for var in [
        "SDKROOT",
        "MACOSX_DEPLOYMENT_TARGET",
        "IPHONEOS_DEPLOYMENT_TARGET",
        "TVOS_DEPLOYMENT_TARGET",
        "WATCHOS_DEPLOYMENT_TARGET",
    ] {
        cmd.env_remove(var);
    }
    cmd.args(["-sdk", sdk.sdk_name()]);
    cmd
}

pub(crate) fn format_cmd_failure(label: &str, output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut detail = String::new();
    if !stderr.trim().is_empty() {
        detail.push_str(stderr.trim());
    }
    if !stdout.trim().is_empty() {
        if !detail.is_empty() {
            detail.push('\n');
        }
        detail.push_str(stdout.trim());
    }
    if detail.is_empty() {
        format!("{label} failed ({})", output.status)
    } else {
        format!("{label} failed ({}):\n{detail}", output.status)
    }
}

pub(crate) struct MetalLibOutput {
    pub(crate) path: PathBuf,
    pub(crate) library_hash: u64,
    pub(crate) vertex_entry: String,
    pub(crate) fragment_entries: Vec<String>,
}

// Whether the compiler runs: without its download, Xcode 26 and later hold a
// `metal` that only tells how to load it.
pub(crate) fn toolchain_available(sdk: AppleSdk) -> bool {
    [["metal", "--version"], ["--find", "metallib"]]
        .iter()
        .all(|args| {
            xcrun_cmd(sdk)
                .args(args)
                .output()
                .is_ok_and(|out| out.status.success())
        })
}

#[derive(Clone, Copy)]
enum VertexInputMode {
    Pulling,
    StageIn,
}

enum BindingSlotKind {
    Buffer,
    Texture,
    Sampler,
}

pub(crate) struct ModuleMetalOutput {
    pub(crate) path: PathBuf,
    pub(crate) library_hash: u64,
    pub(crate) entry_points: Vec<Vec<(ShaderStage, String, String)>>,
}

fn next_slot(counter: &mut usize, label: &str) -> Result<u8, String> {
    let slot = u8::try_from(*counter)
        .map_err(|_| format!("MSL {label} binding index overflow at {}", *counter))?;
    *counter += 1;
    Ok(slot)
}

fn classify_binding(module: &naga::Module, var: &naga::GlobalVariable) -> Option<BindingSlotKind> {
    match var.space {
        naga::AddressSpace::Uniform | naga::AddressSpace::Storage { .. } => {
            Some(BindingSlotKind::Buffer)
        }
        naga::AddressSpace::Handle => match module.types[var.ty].inner {
            naga::TypeInner::Image { .. } => Some(BindingSlotKind::Texture),
            naga::TypeInner::Sampler { .. } => Some(BindingSlotKind::Sampler),
            _ => None,
        },
        _ => None,
    }
}

fn build_msl_options_with_map(per_entry_point_map: msl::EntryPointResourceMap) -> msl::Options {
    msl::Options {
        lang_version: (2, 4),
        per_entry_point_map,
        inline_samplers: Default::default(),
        spirv_cross_compatibility: false,
        fake_missing_bindings: false,
        bounds_check_policies: naga::proc::BoundsCheckPolicies {
            index: naga::proc::BoundsCheckPolicy::Restrict,
            buffer: naga::proc::BoundsCheckPolicy::Restrict,
            image_load: naga::proc::BoundsCheckPolicy::Restrict,
            binding_array: naga::proc::BoundsCheckPolicy::Unchecked,
        },
        zero_initialize_workgroup_memory: true,
        force_loop_bounding: false,
        task_dispatch_limits: None,
        mesh_shader_primitive_indices_clamp: false,
        emit_int_div_checks: false,
        ray_query_initialization_tracking: false,
    }
}

fn build_module_msl_options(
    module: &naga::Module,
    stage: ShaderStage,
    exported_entry: &str,
    excluded_bindings: &[(u32, u32)],
) -> Result<msl::Options, String> {
    let mut has_storage = false;
    let mut bindings: Vec<(ResourceBinding, BindingSlotKind)> = module
        .global_variables
        .iter()
        .filter_map(|(_, var)| {
            let binding = var.binding?;
            if excluded_bindings.contains(&(binding.group, binding.binding)) {
                return None;
            }
            if matches!(var.space, naga::AddressSpace::Storage { .. }) {
                has_storage = true;
            }
            Some((binding, classify_binding(module, var)?))
        })
        .collect();
    bindings.sort_by_key(|(binding, _)| (binding.group, binding.binding));
    let mut buffers = 0usize;
    let mut textures = 0usize;
    let mut samplers = 0usize;
    let mut resources = msl::BindingMap::default();
    for (binding, kind) in bindings {
        let target = match kind {
            BindingSlotKind::Buffer => msl::BindTarget {
                buffer: Some(next_slot(&mut buffers, "buffer")?),
                ..Default::default()
            },
            BindingSlotKind::Texture => msl::BindTarget {
                texture: Some(next_slot(&mut textures, "texture")?),
                ..Default::default()
            },
            BindingSlotKind::Sampler => msl::BindTarget {
                sampler: Some(msl::BindSamplerTarget::Resource(next_slot(
                    &mut samplers,
                    "sampler",
                )?)),
                ..Default::default()
            },
        };
        resources.insert(binding, target);
    }
    let sizes_buffer = if stage == ShaderStage::Vertex || has_storage {
        Some(next_slot(&mut buffers, "sizes buffer")?)
    } else {
        None
    };
    let mut per_entry_point_map = msl::EntryPointResourceMap::default();
    per_entry_point_map.insert(
        exported_entry.to_owned(),
        msl::EntryPointResources {
            resources,
            immediates_buffer: None,
            sizes_buffer,
        },
    );
    Ok(build_msl_options_with_map(per_entry_point_map))
}

fn build_msl_options(stage: ShaderStage, exported_entry: &str) -> msl::Options {
    let mut resources = msl::BindingMap::default();
    resources.insert(
        ResourceBinding {
            group: 1,
            binding: 0,
        },
        msl::BindTarget {
            buffer: Some(0),
            ..Default::default()
        },
    );
    let mut sizes_buffer = None;
    if stage == ShaderStage::Fragment {
        resources.insert(
            ResourceBinding {
                group: 0,
                binding: 0,
            },
            msl::BindTarget {
                texture: Some(0),
                ..Default::default()
            },
        );
        resources.insert(
            ResourceBinding {
                group: 0,
                binding: 1,
            },
            msl::BindTarget {
                sampler: Some(msl::BindSamplerTarget::Resource(0)),
                ..Default::default()
            },
        );
    } else {
        sizes_buffer = Some(1);
    }

    let mut per_entry_point_map = msl::EntryPointResourceMap::default();
    per_entry_point_map.insert(
        exported_entry.to_owned(),
        msl::EntryPointResources {
            resources,
            immediates_buffer: None,
            sizes_buffer,
        },
    );

    build_msl_options_with_map(per_entry_point_map)
}

// Emits MSL for one stage using Cranpose's fixed RuntimeShader Effect Pipeline
// Layout (group 0: texture(0) + sampler(0), group 1: uniform buffer(0)).
fn emit_msl_stage(
    shader: &AnalyzedShader,
    stage: ShaderStage,
    original_entry: &str,
    exported_entry: &str,
    namespace_name: &str,
) -> Result<(String, String), String> {
    let options = build_msl_options(stage, exported_entry);
    emit_msl_stage_with_options(
        shader,
        stage,
        original_entry,
        exported_entry,
        namespace_name,
        &options,
        VertexInputMode::Pulling,
    )
}

fn emit_msl_stage_with_options(
    shader: &AnalyzedShader,
    stage: ShaderStage,
    original_entry: &str,
    exported_entry: &str,
    namespace_name: &str,
    options: &msl::Options,
    vertex_input: VertexInputMode,
) -> Result<(String, String), String> {
    let mut module = shader.module.clone();
    module
        .entry_points
        .retain(|ep| ep.stage == stage && ep.name == original_entry);
    let Some(ep) = module.entry_points.first_mut() else {
        return Err(format!(
            "`{}` missing entry point `{original_entry}`",
            shader.name
        ));
    };
    exported_entry.clone_into(&mut ep.name);
    naga::compact::compact(&mut module, naga::compact::KeepUnused::No);

    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    let info = validator
        .validate(&module)
        .map_err(|err| format!("MSL re-validation failed for `{}`: {err}", shader.name))?;

    let pipeline_options = msl::PipelineOptions {
        entry_point: Some((stage, exported_entry.to_owned())),
        allow_and_force_point_size: false,
        vertex_pulling_transform: matches!(vertex_input, VertexInputMode::Pulling),
        vertex_buffer_mappings: Vec::new(),
        binding_array_length_map: Default::default(),
    };
    let (raw_msl, translation) = msl::write_string(&module, &info, options, &pipeline_options)
        .map_err(|err| format!("MSL codegen failed for `{}`: {err}", shader.name))?;
    let translated_entry = translation
        .entry_point_names
        .first()
        .ok_or_else(|| format!("MSL output missing entry point for `{}`", shader.name))?
        .as_ref()
        .map_err(|err| {
            format!(
                "MSL entry point translation failed for `{}`: {err}",
                shader.name
            )
        })?
        .clone();
    Ok((
        isolate_helpers(&raw_msl, stage, namespace_name),
        translated_entry,
    ))
}

// Wraps non-entry helper definitions in a unique namespace so `metallib` can
// link dozens of shaders that share helper names without symbol collisions.
fn isolate_helpers(msl: &str, stage: ShaderStage, namespace_name: &str) -> String {
    let header_end = msl
        .find("using metal::uint;\n")
        .map_or(0, |idx| idx + "using metal::uint;\n".len());
    let stage_marker = match stage {
        ShaderStage::Vertex => "\nvertex ",
        ShaderStage::Fragment => "\nfragment ",
        ShaderStage::Compute => "\nkernel ",
        _ => return msl.to_owned(),
    };
    let Some((header, rest)) = msl.split_at_checked(header_end) else {
        return msl.to_owned();
    };
    let Some((helpers, entry)) = rest
        .rfind(stage_marker)
        .and_then(|idx| rest.split_at_checked(idx))
    else {
        return msl.to_owned();
    };
    format!(
        "{header}\nnamespace {namespace_name} {{\n{helpers}\n}}\nusing namespace {namespace_name};\n{entry}"
    )
}

fn compile_air_cached(
    sdk: AppleSdk,
    cache_dir: &Path,
    tag: &str,
    msl_source: &str,
) -> Result<PathBuf, String> {
    let key = fnv1a_bytes(
        format!(
            "{}:{}:{}:{msl_source}",
            sdk.sdk_name(),
            sdk.metal_std(),
            sdk.min_os_flag()
        )
        .as_bytes(),
    );
    let air_path = cache_dir.join(format!("{tag}_{key:016x}.air"));
    if air_path.exists() {
        return Ok(air_path);
    }
    let metal_path = cache_dir.join(format!("{tag}_{key:016x}.metal"));
    let tmp_air = cache_dir.join(format!("{tag}_{key:016x}.air.tmp"));
    fs::write(&metal_path, msl_source)
        .map_err(|err| format!("write `{}` failed: {err}", metal_path.display()))?;
    let output = xcrun_cmd(sdk)
        .args([
            "metal",
            "-c",
            "-O2",
            sdk.metal_std(),
            sdk.min_os_flag(),
            "-fpreserve-invariance",
        ])
        .arg(&metal_path)
        .arg("-o")
        .arg(&tmp_air)
        .output()
        .map_err(|err| format!("failed to spawn `xcrun metal`: {err}"))?;
    drop(fs::remove_file(&metal_path));
    if !output.status.success() {
        drop(fs::remove_file(&tmp_air));
        return Err(format_cmd_failure(
            &format!("`xcrun metal` for `{tag}`"),
            &output,
        ));
    }
    fs::rename(&tmp_air, &air_path)
        .map_err(|err| format!("rename `{}` failed: {err}", air_path.display()))?;
    Ok(air_path)
}

fn compile_fragments_parallel(
    sdk: AppleSdk,
    cache_dir: &Path,
    jobs: &[(usize, String, String)],
) -> Result<Vec<PathBuf>, String> {
    let workers = std::thread::available_parallelism()
        .map_or(2, std::num::NonZero::get)
        .clamp(1, jobs.len().max(1));
    let chunk_size = jobs.len().div_ceil(workers);
    let results: Vec<Result<Vec<(usize, PathBuf)>, String>> = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for chunk in jobs.chunks(chunk_size) {
            handles.push(scope.spawn(move || {
                let mut built = Vec::with_capacity(chunk.len());
                for (idx, entry, msl) in chunk {
                    let air = compile_air_cached(sdk, cache_dir, entry, msl)?;
                    built.push((*idx, air));
                }
                Ok(built)
            }));
        }
        handles
            .into_iter()
            .map(|h| {
                h.join()
                    .map_err(|_| "metal compiler thread panicked".to_owned())?
            })
            .collect()
    });
    let mut air_paths: Vec<Option<PathBuf>> = vec![None; jobs.len()];
    for batch in results {
        for (idx, path) in batch? {
            air_paths[idx] = Some(path);
        }
    }
    air_paths
        .into_iter()
        .map(|path| path.ok_or_else(|| "missing compiled AIR file".to_owned()))
        .collect()
}

fn link_metallib(
    sdk: AppleSdk,
    bundle_name: &str,
    out_dir: &Path,
    link_inputs: &[PathBuf],
) -> Result<(PathBuf, u64), String> {
    let mut manifest_key = String::new();
    for path in link_inputs {
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            manifest_key.push_str(name);
            manifest_key.push('\n');
        }
    }
    let link_hash = fnv1a_bytes(manifest_key.as_bytes());
    let lib_path = out_dir.join(format!("{bundle_name}_{link_hash:016x}.metallib"));
    if !lib_path.exists() {
        let tmp_lib = out_dir.join(format!("{bundle_name}_{link_hash:016x}.metallib.tmp"));
        let mut cmd = xcrun_cmd(sdk);
        cmd.arg("metallib");
        for input in link_inputs {
            cmd.arg(input);
        }
        cmd.arg("-o").arg(&tmp_lib);
        let output = cmd
            .output()
            .map_err(|err| format!("failed to spawn `xcrun metallib`: {err}"))?;
        if !output.status.success() {
            drop(fs::remove_file(&tmp_lib));
            return Err(format_cmd_failure("`xcrun metallib`", &output));
        }
        fs::rename(&tmp_lib, &lib_path)
            .map_err(|err| format!("rename `{}` failed: {err}", lib_path.display()))?;
    }
    let bytes = fs::read(&lib_path)
        .map_err(|err| format!("read `{}` failed: {err}", lib_path.display()))?;
    Ok((lib_path, fnv1a_bytes(&bytes)))
}

pub(crate) fn compile_metallib(
    sdk: AppleSdk,
    bundle_name: &str,
    out_dir: &Path,
    shaders: &[AnalyzedShader],
) -> Result<MetalLibOutput, String> {
    let cache_dir = out_dir.join(format!("{bundle_name}_metal_cache"));
    fs::create_dir_all(&cache_dir)
        .map_err(|err| format!("create `{}` failed: {err}", cache_dir.display()))?;

    let (vs_msl, vertex_entry) = emit_msl_stage(
        &shaders[0],
        ShaderStage::Vertex,
        "fullscreen_vs",
        "cranpose_fullscreen_vs",
        "cp_vs",
    )?;
    let vs_air = compile_air_cached(sdk, &cache_dir, "vs", &vs_msl)?;

    let mut fragment_entries = Vec::with_capacity(shaders.len());
    let mut jobs = Vec::with_capacity(shaders.len());
    for (idx, shader) in shaders.iter().enumerate() {
        let requested = format!("cranpose_fs{idx}");
        let (msl, translated) = emit_msl_stage(
            shader,
            ShaderStage::Fragment,
            "effect_fs",
            &requested,
            &format!("cp_fs{idx}"),
        )?;
        fragment_entries.push(translated.clone());
        jobs.push((idx, translated, msl));
    }

    let mut link_inputs = Vec::with_capacity(shaders.len() + 1);
    link_inputs.push(vs_air);
    link_inputs.extend(compile_fragments_parallel(sdk, &cache_dir, &jobs)?);

    let (path, library_hash) = link_metallib(sdk, bundle_name, out_dir, &link_inputs)?;
    Ok(MetalLibOutput {
        path,
        library_hash,
        vertex_entry,
        fragment_entries,
    })
}

pub(crate) fn compile_modules_metallib(
    sdk: AppleSdk,
    bundle_name: &str,
    out_dir: &Path,
    shaders: &[AnalyzedShader],
    excluded_except: &[&[((u32, u32), String)]],
) -> Result<ModuleMetalOutput, String> {
    use cranpose_ui_graphics::FxHashMap;

    let cache_dir = out_dir.join(format!("{bundle_name}_module_metal_cache"));
    fs::create_dir_all(&cache_dir)
        .map_err(|err| format!("create `{}` failed: {err}", cache_dir.display()))?;
    let mut entry_points = Vec::with_capacity(shaders.len());
    let mut jobs = Vec::new();
    let mut seen_stages: FxHashMap<(u64, ShaderStage, u64), String> = FxHashMap::default();
    for (mod_idx, shader) in shaders.iter().enumerate() {
        let rules = excluded_except.get(mod_idx).copied().unwrap_or(&[]);
        let mut module_entries = Vec::with_capacity(shader.module.entry_points.len());
        for (ep_idx, ep) in shader.module.entry_points.iter().enumerate() {
            let exported = format!("cranpose_m{mod_idx}_e{ep_idx}");
            let namespace = format!("cp_m{mod_idx}_e{ep_idx}");
            let excluded: Vec<(u32, u32)> = rules
                .iter()
                .filter(|(_, keep_entry)| keep_entry != &ep.name)
                .map(|&(binding, _)| binding)
                .collect();
            let options = build_module_msl_options(&shader.module, ep.stage, &exported, &excluded)?;
            let (msl, translated) = emit_msl_stage_with_options(
                shader,
                ep.stage,
                &ep.name,
                &exported,
                &namespace,
                &options,
                VertexInputMode::StageIn,
            )?;
            let canonical_msl = msl.replace(&exported, "$EP").replace(&namespace, "$NS");
            let dedup_key = (
                shader.source_hash,
                ep.stage,
                fnv1a_bytes(canonical_msl.as_bytes()),
            );
            if let Some(existing) = seen_stages.get(&dedup_key) {
                module_entries.push((ep.stage, ep.name.clone(), existing.clone()));
                continue;
            }
            seen_stages.insert(dedup_key, translated.clone());
            module_entries.push((ep.stage, ep.name.clone(), translated.clone()));
            jobs.push((jobs.len(), translated, msl));
        }
        entry_points.push(module_entries);
    }
    let link_inputs = compile_fragments_parallel(sdk, &cache_dir, &jobs)?;
    let (path, library_hash) = link_metallib(sdk, bundle_name, out_dir, &link_inputs)?;
    Ok(ModuleMetalOutput {
        path,
        library_hash,
        entry_points,
    })
}
