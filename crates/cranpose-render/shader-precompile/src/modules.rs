// Build-time precompilation for general WGSL modules with arbitrary entry points.

use std::{
    borrow::Cow,
    fs,
    path::{Path, PathBuf},
};

use cranpose_ui_graphics::{
    PrecompiledStage, PrecompiledStageKey, PrecompiledStagePayload, framework_shaders,
};
use naga::ShaderStage;

use crate::{
    PrecompileTarget,
    analyze::{AnalyzedShader, analyze_module_entries},
    apple_sdk_for_target, ensure_apple_toolchain,
    external::{
        ExternalStageInput, ExternalStageOutput, ExternalStageTarget, build_module_stages_into,
        compile_module_stages,
    },
    metal, module_emit, resolve_target, spirv, web_wgsl_selection, wgsl,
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

impl CompiledModule {
    /// Expands this compiled module into per-entry `(PrecompiledStageKey, PrecompiledStage)`
    /// tuples stamped with `compiler_id` and `target`.
    pub fn into_precompiled_stages(
        self,
        compiler_id: impl Into<Cow<'static, str>>,
        target: impl Into<Cow<'static, str>>,
    ) -> Vec<(PrecompiledStageKey, PrecompiledStage)> {
        let payload = if let Some(bytes) = self.metallib {
            PrecompiledStagePayload::MetalLib(Cow::Owned(bytes))
        } else if let Some(bytes) = self.spirv {
            PrecompiledStagePayload::BinaryWords(Cow::Owned(bytes))
        } else if let Some(source) = self.wgsl {
            PrecompiledStagePayload::Wgsl(Cow::Owned(source))
        } else {
            return Vec::new();
        };
        let compiler_id = compiler_id.into();
        let target = target.into();
        self.entry_points
            .into_iter()
            .map(|ep| {
                let key = PrecompiledStageKey::new(
                    self.source_hash,
                    self.overrides_hash,
                    ep.wgsl_name,
                    compiler_id.clone(),
                    target.clone(),
                );
                let stage = PrecompiledStage {
                    compiled_entry: Cow::Owned(ep.compiled_name),
                    library_hash: self.library_hash,
                    payload: payload.clone(),
                };
                (key, stage)
            })
            .collect()
    }
}

/// Summary returned by [`ShaderModuleBundle::build`] and
/// [`ShaderModuleBundle::build_into`].
#[derive(Clone, Debug)]
pub struct ModulePrecompileReport {
    /// Generated Rust file path (`$OUT_DIR/<name>.rs`).
    pub generated_rs: PathBuf,
    /// Effective target format that was produced.
    pub target: PrecompileTarget,
    /// Number of shader modules processed.
    pub module_count: usize,
    /// Number of precompiled stage entries emitted.
    pub stage_count: usize,
}

struct ModuleInput {
    name: String,
    wgsl: String,
    constants: Vec<(String, f64)>,
    entries: Vec<String>,
    metal_excluded_except: Vec<((u32, u32), String)>,
}

/// Collects arbitrary WGSL shader modules (vertex, fragment, or compute with any
/// entry point names) and compiles them into target-native bytecode.
pub struct ShaderModuleBundle {
    name: String,
    target: PrecompileTarget,
    modules: Vec<ModuleInput>,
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
        self.add_specialized_entries(name, wgsl, constants, &[])
    }

    /// Adds a named WGSL module specialized with `constants`, retaining only
    /// `entries` (or every entry point when `entries` is empty) so unused entry
    /// points and their helpers are pruned before codegen.
    pub fn add_specialized_entries(
        &mut self,
        name: impl Into<String>,
        wgsl: impl Into<String>,
        constants: &[(&str, f64)],
        entries: &[&str],
    ) -> &mut Self {
        self.modules.push(ModuleInput {
            name: name.into(),
            wgsl: wgsl.into(),
            constants: constants
                .iter()
                .map(|&(key, value)| (key.to_owned(), value))
                .collect(),
            entries: entries.iter().map(|&entry| entry.to_owned()).collect(),
            metal_excluded_except: Vec::new(),
        });
        self
    }

    /// Registers every fixed rendering shader in
    /// [`cranpose_ui_graphics::framework_shaders::MODULES`].
    pub fn add_framework_fixed_shaders(&mut self) -> &mut Self {
        for (name, source) in framework_shaders::MODULES {
            self.add(name, source);
        }
        self
    }

    /// Registers Cranpose's built-in fixed core modules and their finite
    /// override-specialized stages (`IMAGE`, `GLYPH_ATLAS`, `RRECT_SHADOW`,
    /// `LIQUID_GLASS_INTERIOR`, `OFFSET`, `OUTPUT_CONVERSION`, `MESH_FALLBACK`,
    /// `INSTANT`, `MESH_SURFACE`, `BLIT`, `PROJECTIVE_BLIT`, and `BLUR`
    /// kernel/downsample/mean variants).
    pub fn add_framework_fixed_core_shaders(&mut self) -> &mut Self {
        for (name, source) in [
            ("IMAGE", framework_shaders::IMAGE_WGSL),
            ("GLYPH_ATLAS", framework_shaders::GLYPH_ATLAS_WGSL),
            ("RRECT_SHADOW", framework_shaders::RRECT_SHADOW_WGSL),
            ("OFFSET", framework_shaders::OFFSET_WGSL),
            (
                "OUTPUT_CONVERSION",
                framework_shaders::OUTPUT_CONVERSION_WGSL,
            ),
            ("MESH_FALLBACK", framework_shaders::MESH_FALLBACK_WGSL),
        ] {
            self.add(name, source);
        }

        self.add_specialized_entries(
            "INSTANT",
            framework_shaders::instant_wgsl(),
            &[],
            &["image_vs_main", "instant_fs_main"],
        );

        // `MESH_SURFACE` binds group 2 binding 4 (`shadow_mask`) only in
        // `ShadowLayoutKind::WithHalfMask` (`mesh_surface_shadowed_soft_masked_fs`);
        // all other entries use `ShadowLayoutKind::Base` where group 3 starts at
        // texture(3) on Metal.
        self.modules.push(ModuleInput {
            name: "MESH_SURFACE".to_owned(),
            wgsl: framework_shaders::MESH_SURFACE_WGSL.to_owned(),
            constants: Vec::new(),
            entries: Vec::new(),
            metal_excluded_except: vec![(
                (2, 4),
                "mesh_surface_shadowed_soft_masked_fs".to_owned(),
            )],
        });

        for (name, value) in [
            ("LIQUID_GLASS_INTERIOR", 0.0),
            ("LIQUID_GLASS_INTERIOR_PANE", 1.0),
        ] {
            self.add_specialized(
                name,
                framework_shaders::LIQUID_GLASS_INTERIOR_WGSL,
                &[("INTERIOR_PANE", value)],
            );
        }

        for (name, value) in [("BLIT_GENERAL", 0.0), ("BLIT_UNMASKED_NEAREST", 1.0)] {
            self.add_specialized_entries(
                name,
                framework_shaders::BLIT_WGSL,
                &[("BLIT_UNMASKED_NEAREST", value)],
                &["blit_vs", "blit_fs"],
            );
        }

        for (name, value) in [
            ("PROJECTIVE_BLIT_FILTERED", 0.0),
            ("PROJECTIVE_BLIT_TEXELS", 1.0),
        ] {
            self.add_specialized(
                name,
                framework_shaders::PROJECTIVE_BLIT_WGSL,
                &[("PROJECTIVE_TEXELS", value)],
            );
        }

        self.add_specialized_entries(
            "BLUR_MEAN",
            framework_shaders::BLUR_WGSL,
            &[],
            &["fullscreen_vs", "blur_mean_fs"],
        );
        self.add_specialized_entries(
            "BLUR_TAIL",
            framework_shaders::BLUR_WGSL,
            &[("BLUR_TILE_MODE", 0.0)],
            &["fullscreen_vs", "blur_tail_fs"],
        );
        self.add_specialized_entries(
            "BLUR_KERNEL_WITH_TAIL",
            framework_shaders::BLUR_WGSL,
            &[("BLUR_TILE_MODE", 0.0), ("BLUR_HAS_TAIL", 1.0)],
            &["fullscreen_vs", "blur_fs"],
        );
        for tile_mode in 0..4u32 {
            self.add_specialized_entries(
                format!("BLUR_KERNEL_{tile_mode}"),
                framework_shaders::BLUR_WGSL,
                &[("BLUR_TILE_MODE", f64::from(tile_mode))],
                &["fullscreen_vs", "blur_fs"],
            );
            for block in [2u32, 4u32] {
                self.add_specialized_entries(
                    format!("BLUR_DOWNSAMPLE_{block}_{tile_mode}"),
                    framework_shaders::BLUR_WGSL,
                    &[
                        ("BLUR_BLOCK", f64::from(block)),
                        ("BLUR_TILE_MODE", f64::from(tile_mode)),
                    ],
                    &["fullscreen_vs", "blur_downsample_fs"],
                );
            }
        }
        self
    }

    fn analyze_all(&self) -> Result<Vec<AnalyzedShader>, String> {
        self.modules
            .iter()
            .map(|input| {
                let constants: Vec<(&str, f64)> = input
                    .constants
                    .iter()
                    .map(|(key, value)| (key.as_str(), *value))
                    .collect();
                let entries: Vec<&str> = input.entries.iter().map(String::as_str).collect();
                analyze_module_entries(&input.name, &input.wgsl, &constants, &entries)
            })
            .collect()
    }

    fn metal_excluded_rules(&self) -> Vec<&[((u32, u32), String)]> {
        self.modules
            .iter()
            .map(|input| input.metal_excluded_except.as_slice())
            .collect()
    }

    /// Analyzes and compiles all registered modules in memory, caching
    /// intermediate build artifacts inside `cache_dir`.
    pub fn compile_in_memory(&self, cache_dir: &Path) -> Result<Vec<CompiledModule>, String> {
        if self.modules.is_empty() {
            return Ok(Vec::new());
        }
        let analyzed = self.analyze_all()?;
        fs::create_dir_all(cache_dir)
            .map_err(|err| format!("create `{}` failed: {err}", cache_dir.display()))?;
        let target = resolve_target(self.target, &analyzed);
        let excluded = self.metal_excluded_rules();
        if let Some(sdk) = apple_sdk_for_target(target) {
            ensure_apple_toolchain(sdk, target)?;
            return compile_metal(&self.name, cache_dir, sdk, &analyzed, &excluded);
        }
        match target {
            PrecompileTarget::VulkanSpirV => compile_spirv(&self.name, cache_dir, &analyzed),
            PrecompileTarget::WebWgsl => {
                compile_web_wgsl(&self.name, cache_dir, &analyzed, self.target)
            }
            PrecompileTarget::WgslOnly => compile_wgsl_only(&analyzed),
            PrecompileTarget::External => Err(
                "PrecompileTarget::External requires calling compile_with_external or build_into_with_external"
                    .to_owned(),
            ),
            PrecompileTarget::Auto
            | PrecompileTarget::IosMetal
            | PrecompileTarget::IosSimulatorMetal
            | PrecompileTarget::MacOsMetal => {
                unreachable!("apple and auto targets are resolved above")
            }
        }
    }

    /// Validates, specializes, and compiles every stage with `compile` in
    /// memory, stamping each key with `target`.
    pub fn compile_with_external(
        &self,
        target: &ExternalStageTarget,
        mut compile: impl FnMut(&ExternalStageInput<'_>) -> Result<ExternalStageOutput, String>,
    ) -> Result<Vec<(PrecompiledStageKey, PrecompiledStage)>, String> {
        let analyzed = self.analyze_all()?;
        compile_module_stages(&analyzed, target, &mut compile)
    }

    /// Validates, specializes, compiles every stage with `compile`, and writes
    /// `<out_dir>/<name>.rs` plus generated binary/WGSL artifacts.
    pub fn build_into_with_external(
        &self,
        out_dir: &Path,
        target: &ExternalStageTarget,
        mut compile: impl FnMut(&ExternalStageInput<'_>) -> Result<ExternalStageOutput, String>,
    ) -> Result<ModulePrecompileReport, String> {
        let analyzed = self.analyze_all()?;
        build_module_stages_into(&self.name, out_dir, &analyzed, target, &mut compile)
    }

    /// Validates, precompiles, and writes `$OUT_DIR/<name>.rs`.
    pub fn build(&self) -> Result<ModulePrecompileReport, String> {
        let report = self.build_into(&crate::cargo_out_dir()?)?;
        spirv::check_spirv_opt_policy(report.target)?;
        Ok(report)
    }

    /// Validates, precompiles, and writes `<out_dir>/<name>.rs`.
    pub fn build_into(&self, out_dir: &Path) -> Result<ModulePrecompileReport, String> {
        fs::create_dir_all(out_dir)
            .map_err(|err| format!("create `{}` failed: {err}", out_dir.display()))?;
        let analyzed = self.analyze_all()?;
        let generated_rs = out_dir.join(format!("{}.rs", self.name));
        if analyzed.is_empty() {
            fs::write(&generated_rs, module_emit::emit_empty_stages_rs())
                .map_err(|err| format!("write `{}` failed: {err}", generated_rs.display()))?;
            return Ok(ModulePrecompileReport {
                generated_rs,
                target: PrecompileTarget::WgslOnly,
                module_count: 0,
                stage_count: 0,
            });
        }
        let target = resolve_target(self.target, &analyzed);
        let excluded = self.metal_excluded_rules();
        let (effective, code, stage_count) = if let Some(sdk) = apple_sdk_for_target(target) {
            ensure_apple_toolchain(sdk, target)?;
            let output =
                metal::compile_modules_metallib(sdk, &self.name, out_dir, &analyzed, &excluded)?;
            let (code, count) = module_emit::emit_metallib_stages_rs(target, &analyzed, &output);
            (target, code, count)
        } else {
            match target {
                PrecompileTarget::VulkanSpirV => {
                    let entries = spirv::compile_spirv_bundle(&self.name, out_dir, &analyzed)?;
                    let (code, count) = module_emit::emit_spirv_stages_rs(&analyzed, &entries);
                    (PrecompileTarget::VulkanSpirV, code, count)
                }
                PrecompileTarget::WebWgsl => {
                    let selection = web_wgsl_selection(self.target);
                    let entries =
                        wgsl::compile_web_wgsl_bundle(&self.name, out_dir, &analyzed, selection)?;
                    let (code, count) = module_emit::emit_web_wgsl_stages_rs(&analyzed, &entries);
                    (PrecompileTarget::WebWgsl, code, count)
                }
                PrecompileTarget::WgslOnly | PrecompileTarget::Auto => (
                    PrecompileTarget::WgslOnly,
                    module_emit::emit_empty_stages_rs(),
                    0,
                ),
                PrecompileTarget::External => {
                    return Err(
                        "PrecompileTarget::External requires calling compile_with_external or build_into_with_external"
                            .to_owned(),
                    );
                }
                PrecompileTarget::IosMetal
                | PrecompileTarget::IosSimulatorMetal
                | PrecompileTarget::MacOsMetal => {
                    unreachable!("apple targets are handled above")
                }
            }
        };
        fs::write(&generated_rs, code)
            .map_err(|err| format!("write `{}` failed: {err}", generated_rs.display()))?;
        Ok(ModulePrecompileReport {
            generated_rs,
            target: effective,
            module_count: analyzed.len(),
            stage_count,
        })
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
    excluded_except: &[&[((u32, u32), String)]],
) -> Result<Vec<CompiledModule>, String> {
    let output =
        metal::compile_modules_metallib(sdk, bundle_name, cache_dir, analyzed, excluded_except)?;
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
