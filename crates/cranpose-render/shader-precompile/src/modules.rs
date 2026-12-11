// Build-time precompilation for general WGSL modules with arbitrary entry points.

use std::{fs, path::Path};

use naga::ShaderStage;

use crate::{
    PrecompileTarget, ShaderInput,
    analyze::{AnalyzedShader, analyze_module},
    apple_sdk_for_target, ensure_apple_toolchain, metal, resolve_target, spirv, web_wgsl_selection,
    wgsl,
};

/// Pipeline stage kind of an entry point inside a [`CompiledModule`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompiledStageKind {
    /// Vertex shading entry point (`@vertex`).
    Vertex,
    /// Fragment shading entry point (`@fragment`).
    Fragment,
    /// Compute entry point (`@compute`).
    Compute,
}

/// Mapping from a WGSL entry point name to its symbol inside compiled bytecode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledEntryPoint {
    /// Shader pipeline stage.
    pub stage: CompiledStageKind,
    /// Entry point identifier declared in the input WGSL module.
    pub wgsl_name: String,
    /// Entry point symbol emitted into the compiled backend payload.
    pub compiled_name: String,
}

/// Precompiled representation of one arbitrary WGSL shader module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledModule {
    /// Logical shader name registered on [`ShaderModuleBundle`].
    pub name: String,
    /// Stable 64-bit FNV-1a hash of the input WGSL source text.
    pub source_hash: u64,
    /// Stable 64-bit hash of the canonicalized override constants (`0` when empty).
    pub overrides_hash: u64,
    /// Stable 64-bit hash of the emitted payload (`0` for [`PrecompileTarget::WgslOnly`]).
    pub library_hash: u64,
    /// Entry points declared by this module in source order.
    pub entry_points: Vec<CompiledEntryPoint>,
    /// Linked Apple `.metallib` archive shared across the bundle on Metal targets.
    pub metallib: Option<Vec<u8>>,
    /// Little-endian Vulkan SPIR-V bytecode bytes on SPIR-V targets.
    pub spirv: Option<Vec<u8>>,
    /// Folded and compacted WGSL text on WebGPU targets.
    pub wgsl: Option<String>,
}

/// Collects arbitrary WGSL shader modules (vertex, fragment, or compute with any
/// entry point names) and compiles them into target-native bytecode.
pub struct ShaderModuleBundle {
    name: String,
    target: PrecompileTarget,
    modules: Vec<ShaderInput>,
}

impl ShaderModuleBundle {
    /// Creates an empty module bundle identified by `name`.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            target: PrecompileTarget::Auto,
            modules: Vec::new(),
        }
    }

    /// Overrides automatic target detection.
    pub fn with_target(mut self, target: PrecompileTarget) -> Self {
        self.target = target;
        self
    }

    /// Adds a named WGSL module containing one or more entry points.
    pub fn add(&mut self, name: impl Into<String>, wgsl: impl Into<String>) -> &mut Self {
        self.add_specialized(name, wgsl, &[])
    }

    /// Adds a named WGSL module specialized with pipeline `override` constants.
    pub fn add_specialized(
        &mut self,
        name: impl Into<String>,
        wgsl: impl Into<String>,
        constants: &[(&str, f64)],
    ) -> &mut Self {
        self.modules.push(ShaderInput {
            name: name.into(),
            wgsl: wgsl.into(),
            constants: constants
                .iter()
                .map(|&(key, value)| (key.to_owned(), value))
                .collect(),
        });
        self
    }

    /// Registers every fixed rendering shader in
    /// [`cranpose_ui_graphics::framework_shaders::MODULES`].
    pub fn add_framework_fixed_shaders(&mut self) -> &mut Self {
        for (name, source) in cranpose_ui_graphics::framework_shaders::MODULES {
            self.add(name, source);
        }
        self
    }

    /// Analyzes and compiles all registered modules in memory, caching
    /// intermediate build artifacts inside `cache_dir`.
    pub fn compile_in_memory(&self, cache_dir: &Path) -> Result<Vec<CompiledModule>, String> {
        if self.modules.is_empty() {
            return Ok(Vec::new());
        }
        let analyzed = self
            .modules
            .iter()
            .map(|input| {
                let constants: Vec<(&str, f64)> = input
                    .constants
                    .iter()
                    .map(|(key, value)| (key.as_str(), *value))
                    .collect();
                analyze_module(&input.name, &input.wgsl, &constants)
            })
            .collect::<Result<Vec<_>, _>>()?;
        fs::create_dir_all(cache_dir)
            .map_err(|err| format!("create `{}` failed: {err}", cache_dir.display()))?;
        let target = resolve_target(self.target, &analyzed);
        if let Some(sdk) = apple_sdk_for_target(target) {
            ensure_apple_toolchain(sdk, target)?;
            return compile_metal(&self.name, cache_dir, sdk, &analyzed);
        }
        match target {
            PrecompileTarget::VulkanSpirV => compile_spirv(&self.name, cache_dir, &analyzed),
            PrecompileTarget::WebWgsl => {
                compile_web_wgsl(&self.name, cache_dir, &analyzed, self.target)
            }
            PrecompileTarget::WgslOnly => compile_wgsl_only(&analyzed),
            PrecompileTarget::External => {
                Err("PrecompileTarget::External requires an explicit compiler callback".to_owned())
            }
            PrecompileTarget::Auto
            | PrecompileTarget::IosMetal
            | PrecompileTarget::IosSimulatorMetal
            | PrecompileTarget::MacOsMetal => {
                unreachable!("apple and auto targets are resolved above")
            }
        }
    }
}

fn map_stage(name: &str, stage: ShaderStage) -> Result<CompiledStageKind, String> {
    match stage {
        ShaderStage::Vertex => Ok(CompiledStageKind::Vertex),
        ShaderStage::Fragment => Ok(CompiledStageKind::Fragment),
        ShaderStage::Compute => Ok(CompiledStageKind::Compute),
        other => Err(format!("`{name}` uses unsupported shader stage {other:?}")),
    }
}

fn identity_entries(shader: &AnalyzedShader) -> Result<Vec<CompiledEntryPoint>, String> {
    shader
        .module
        .entry_points
        .iter()
        .map(|ep| {
            Ok(CompiledEntryPoint {
                stage: map_stage(&shader.name, ep.stage)?,
                wgsl_name: ep.name.clone(),
                compiled_name: ep.name.clone(),
            })
        })
        .collect()
}

fn compile_metal(
    bundle_name: &str,
    cache_dir: &Path,
    sdk: metal::AppleSdk,
    analyzed: &[AnalyzedShader],
) -> Result<Vec<CompiledModule>, String> {
    let output = metal::compile_modules_metallib(sdk, bundle_name, cache_dir, analyzed)?;
    let bytes = fs::read(&output.path).map_err(|err| format!("read metallib: {err}"))?;
    analyzed
        .iter()
        .zip(output.entry_points)
        .map(|(shader, entries)| {
            let entry_points = entries
                .into_iter()
                .map(|(stage, wgsl_name, compiled_name)| {
                    Ok(CompiledEntryPoint {
                        stage: map_stage(&shader.name, stage)?,
                        wgsl_name,
                        compiled_name,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            Ok(CompiledModule {
                name: shader.name.clone(),
                source_hash: shader.source_hash,
                overrides_hash: shader.overrides_hash,
                library_hash: output.library_hash,
                entry_points,
                metallib: Some(bytes.clone()),
                spirv: None,
                wgsl: None,
            })
        })
        .collect()
}

fn compile_spirv(
    bundle_name: &str,
    cache_dir: &Path,
    analyzed: &[AnalyzedShader],
) -> Result<Vec<CompiledModule>, String> {
    let entries = spirv::compile_spirv_bundle(bundle_name, cache_dir, analyzed)?;
    analyzed
        .iter()
        .zip(entries)
        .map(|(shader, entry)| {
            let bytes = fs::read(&entry.path).map_err(|err| format!("read spirv: {err}"))?;
            Ok(CompiledModule {
                name: shader.name.clone(),
                source_hash: shader.source_hash,
                overrides_hash: shader.overrides_hash,
                library_hash: entry.library_hash,
                entry_points: identity_entries(shader)?,
                metallib: None,
                spirv: Some(bytes),
                wgsl: None,
            })
        })
        .collect()
}

fn compile_web_wgsl(
    bundle_name: &str,
    cache_dir: &Path,
    analyzed: &[AnalyzedShader],
    requested: PrecompileTarget,
) -> Result<Vec<CompiledModule>, String> {
    let selection = web_wgsl_selection(requested);
    let entries = wgsl::compile_web_wgsl_bundle(bundle_name, cache_dir, analyzed, selection)?;
    analyzed
        .iter()
        .zip(entries)
        .map(|(shader, entry)| {
            let (wgsl, library_hash) = match entry {
                Some(item) => {
                    let text = fs::read_to_string(&item.path)
                        .map_err(|err| format!("read wgsl: {err}"))?;
                    (Some(text), item.library_hash)
                }
                None => (None, 0),
            };
            Ok(CompiledModule {
                name: shader.name.clone(),
                source_hash: shader.source_hash,
                overrides_hash: shader.overrides_hash,
                library_hash,
                entry_points: identity_entries(shader)?,
                metallib: None,
                spirv: None,
                wgsl,
            })
        })
        .collect()
}

fn compile_wgsl_only(analyzed: &[AnalyzedShader]) -> Result<Vec<CompiledModule>, String> {
    analyzed
        .iter()
        .map(|shader| {
            Ok(CompiledModule {
                name: shader.name.clone(),
                source_hash: shader.source_hash,
                overrides_hash: shader.overrides_hash,
                library_hash: 0,
                entry_points: identity_entries(shader)?,
                metallib: None,
                spirv: None,
                wgsl: None,
            })
        })
        .collect()
}
