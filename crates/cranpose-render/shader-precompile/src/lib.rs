#![deny(missing_docs)]
//! Build-time WGSL to `.metallib` (Apple Metal), offline native Apple GPU
//! `MTLBinaryArchive` (`metal-tt`), and SPIR-V (Vulkan) precompiler for
//! Cranpose [`cranpose_ui_graphics::RuntimeShader`] modules.
//!
//! Call [`RuntimeShaderBundle`] from an application's `build.rs` to validate
//! WGSL shaders offline, extract static analysis facts (`position_independent`,
//! `sizes_input`), compile them into target bytecode, and generate a Rust
//! module in `OUT_DIR` whose helpers return precompiled `RuntimeShader`s.

mod analyze;
mod build_messages;
mod bundle_emit;
mod external;
mod framework;
mod inventory;
mod manifest;
mod metal;
mod metal_archive;
mod module_emit;
mod modules;
mod spirv;
mod trusted_backdrop;
mod wgsl;

use std::{
    fs,
    path::{Path, PathBuf},
};

use analyze::{analyze_facts, analyze_runtime_shader};
pub use build_messages::fail_build;
use bundle_emit::{
    GeneratedBundle, emit_metallib_rs, emit_spirv_rs, emit_web_wgsl_rs, emit_wgsl_only_rs,
};
pub use external::{
    ExternalShaderInput, ExternalShaderOutput, ExternalStageInput, ExternalStageOutput,
    ExternalStageTarget,
};
pub use inventory::{InventoryShader, WGSL_INVENTORY_MAGIC, parse_wgsl_inventory};
pub use manifest::{
    CapturedShaderVariant, ManifestBundleConfig, ManifestPrecompileReport, PreparedManifestBundles,
    SHADER_MANIFEST_VERSION, ShaderManifest, ShaderManifestModule, build_manifest,
    build_manifest_into, load_shader_manifest, parse_captured_shader_records,
    prepare_manifest_bundles,
};
use metal::AppleSdk;
pub use metal_archive::MetalPipelineDescriptor;
use metal_archive::{BinaryArchiveOutput, MetalArchiveSpec};
pub use modules::{
    CompiledEntryPoint, CompiledModule, CompiledStageKind, ModulePrecompileReport,
    ShaderModuleBundle,
};
pub use trusted_backdrop::{
    TrustedBackdropShaderFacts, TrustedBackdropSourceError, TrustedBackdropWgslError,
    TrustedBackdropWgslLimits, validate_trusted_backdrop_module, validate_trusted_backdrop_wgsl,
};

/// Default iOS Apple Silicon GPU architectures for offline `metal-tt` native
/// binary archive precompilation (iPhone 13 through iPhone 17 generations).
pub const DEFAULT_IOS_GPU_ARCHS: &[&str] = &[
    "applegpu_g14p",
    "applegpu_g15p",
    "applegpu_g16p",
    "applegpu_g17p",
    "applegpu_g18p",
];

/// Default macOS Apple Silicon GPU architectures for offline `metal-tt` native
/// binary archive precompilation (M1 through M5 generations).
pub const DEFAULT_MACOS_GPU_ARCHS: &[&str] = &[
    "applegpu_g13g",
    "applegpu_g14g",
    "applegpu_g15g",
    "applegpu_g16g",
    "applegpu_g17g",
];

/// Target shader bytecode format selected for a [`RuntimeShaderBundle`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrecompileTarget {
    /// Detect automatically from `CARGO_CFG_TARGET_OS` / `CARGO_CFG_TARGET_ENV`.
    /// An Apple target becomes [`Self::WgslOnly`] with a warning where the
    /// Metal compiler is missing.
    Auto,
    /// Apple Metal `.metallib` compiled against the iOS device SDK.
    IosMetal,
    /// Apple Metal `.metallib` compiled against the iOS Simulator SDK.
    IosSimulatorMetal,
    /// Apple Metal `.metallib` compiled against the macOS SDK.
    MacOsMetal,
    /// Vulkan SPIR-V bytecode (optimized with `spirv-opt` when available).
    VulkanSpirV,
    /// Pre-folded, compacted WGSL for WebGPU (dead branches and unused helpers
    /// pruned at build time so browser Tint/WHLSL compilers do less work).
    WebWgsl,
    /// Emit static analysis facts only (no backend bytecode; uses WGSL at runtime).
    WgslOnly,
    /// Delegate each validated, specialized shader to a caller-supplied offline compiler.
    External,
}

/// Summary returned by [`RuntimeShaderBundle::build`].
#[derive(Clone, Debug)]
pub struct PrecompileReport {
    /// Generated Rust file path (`$OUT_DIR/<name>.rs`).
    pub generated_rs: PathBuf,
    /// Effective target format that was produced.
    pub target: PrecompileTarget,
    /// Number of runtime shaders processed.
    pub shader_count: usize,
    /// Optional offline native Apple GPU binary archive (`<name>.binary.metallib`).
    pub binary_archive: Option<PathBuf>,
    /// Apple GPU architectures compiled into [`Self::binary_archive`].
    pub binary_archive_archs: Vec<String>,
}

/// Result of [`RuntimeShaderBundle::compile_in_memory_bundle`].
#[derive(Clone, Debug)]
pub struct CompiledBundle {
    /// Precompiled `(name, source_hash, PrecompiledShader)` tuples.
    pub shaders: Vec<(String, u64, cranpose_ui_graphics::PrecompiledShader)>,
    /// Precompiled `(name, source_hash, overrides_hash, PrecompiledShader)` tuples,
    /// including specialized override variants.
    pub variants: Vec<(String, u64, u64, cranpose_ui_graphics::PrecompiledShader)>,
    /// Optional offline native Apple GPU binary archive file on disk.
    pub binary_archive: Option<PathBuf>,
    /// Apple GPU architectures compiled into [`Self::binary_archive`].
    pub binary_archive_archs: Vec<String>,
}

impl CompiledBundle {
    fn with_facts(mut self, facts: &[analyze::AnalyzedShader]) -> Self {
        for (name, source_hash, overrides_hash, shader) in compile_in_memory_wgsl_only(facts) {
            self.shaders
                .push((name.clone(), source_hash, shader.clone()));
            self.variants
                .push((name, source_hash, overrides_hash, shader));
        }
        self
    }
}

// The target that a bundle was compiled for, its source and its archive.
type EmittedTarget = (
    PrecompileTarget,
    GeneratedBundle,
    Option<BinaryArchiveOutput>,
);

struct ShaderInput {
    name: String,
    wgsl: String,
    constants: Vec<(String, f64)>,
}

/// Collects WGSL `RuntimeShader` sources in a `build.rs` and compiles them into
/// target-native bytecode (`.metallib` + optional offline `metal-tt` binary
/// archive on Apple, `.spv` on Vulkan).
pub struct RuntimeShaderBundle {
    name: String,
    target: PrecompileTarget,
    apple_gpu_archs: Vec<String>,
    metal_pipeline_descriptors: Vec<MetalPipelineDescriptor>,
    binary_archive_out_dir: Option<PathBuf>,
    shaders: Vec<ShaderInput>,
    // the name and the text of each shader without a module of its own
    facts: Vec<(String, String)>,
}

impl RuntimeShaderBundle {
    /// Creates a new bundle that will emit `$OUT_DIR/<name>.rs`.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            target: PrecompileTarget::Auto,
            apple_gpu_archs: Vec::new(),
            metal_pipeline_descriptors: Vec::new(),
            binary_archive_out_dir: None,
            shaders: Vec::new(),
            facts: Vec::new(),
        }
    }

    /// Overrides automatic target detection.
    pub fn with_target(mut self, target: PrecompileTarget) -> Self {
        self.target = target;
        self
    }

    /// Requests offline `metal-tt` native GPU machine-code precompilation for
    /// the listed Apple GPU architectures (for example [`DEFAULT_IOS_GPU_ARCHS`]
    /// or `&["applegpu_g18p"]`).
    pub fn with_apple_gpu_archs(mut self, archs: &[&str]) -> Self {
        self.apple_gpu_archs = archs
            .iter()
            .map(|arch| arch.trim())
            .filter(|arch| !arch.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        self
    }

    /// Sets the Metal render pipeline state descriptors emitted into the
    /// offline `metal-tt` binary archive for each fragment shader entry point.
    /// When omitted or empty, a single-sample premultiplied `BGRA8Unorm`
    /// descriptor is emitted.
    pub fn with_metal_pipeline_descriptors(
        mut self,
        descriptors: &[MetalPipelineDescriptor],
    ) -> Self {
        self.metal_pipeline_descriptors = descriptors.to_vec();
        self
    }

    fn apple_archive_spec(&self, sdk: AppleSdk) -> MetalArchiveSpec<'_> {
        let archs = if sdk == AppleSdk::IosSimulator {
            &[][..]
        } else {
            &self.apple_gpu_archs
        };
        MetalArchiveSpec {
            archs,
            descriptors: &self.metal_pipeline_descriptors,
        }
    }

    /// Copies the generated `<name>.binary.metallib` archive into `dir` so
    /// packaging scripts can bundle it inside an `.app` or `.appex` without
    /// searching Cargo's hashed `OUT_DIR`.
    pub fn with_binary_archive_out_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.binary_archive_out_dir = Some(dir.into());
        self
    }

    /// Adds a named WGSL `RuntimeShader` module (which must include
    /// `fullscreen_vs` and `effect_fs`, e.g. via `RUNTIME_SHADER_PRELUDE_WGSL`).
    pub fn add(&mut self, name: impl Into<String>, wgsl: impl Into<String>) -> &mut Self {
        self.add_specialized(name, wgsl, &[])
    }

    /// Adds a named WGSL `RuntimeShader` module specialized with pipeline
    /// `override` constants.
    ///
    /// Overrides are folded and compacted at build time so dead branches and
    /// unused helpers are removed before emitting SPIR-V, `.metallib`, or
    /// offline `metal-tt` native GPU archives.
    pub fn add_specialized(
        &mut self,
        name: impl Into<String>,
        wgsl: impl Into<String>,
        constants: &[(&str, f64)],
    ) -> &mut Self {
        self.shaders.push(ShaderInput {
            name: name.into(),
            wgsl: wgsl.into(),
            constants: constants
                .iter()
                .map(|&(key, value)| (key.to_owned(), value))
                .collect(),
        });
        self
    }

    /// Adds what the renderer reads of a WGSL text before it draws with it
    /// ([`cranpose_ui_graphics::PrecompiledShader::position_independent`] and
    /// `sizes_input`), without a compiled module.
    ///
    /// Use it in place of [`Self::add`] for a text whose draws all set its
    /// constants: they take the modules of [`Self::add_specialized`], and a
    /// module of the whole text is code that no draw asks for.
    pub fn add_facts(&mut self, name: impl Into<String>, wgsl: impl Into<String>) -> &mut Self {
        self.facts.push((name.into(), wgsl.into()));
        self
    }

    /// Adds a pre-configured [`cranpose_ui_graphics::RuntimeShader`] (its WGSL
    /// source and active override constants) to the bundle.
    pub fn add_runtime_shader(
        &mut self,
        name: impl Into<String>,
        shader: &cranpose_ui_graphics::RuntimeShader,
    ) -> &mut Self {
        self.add_specialized(name, shader.source(), shader.overrides())
    }

    /// Adds Cranpose's built-in framework runtime shaders and the variants of
    /// them that the framework draws: Liquid Glass, vibrancy, control content,
    /// tab lighting, floating lighting, gradient masks/blur, and GPU text brush.
    pub fn add_framework_runtime_shaders(&mut self) -> &mut Self {
        framework::add_framework_runtime_shaders(self);
        self
    }

    fn analyze_all(&self) -> Result<Vec<analyze::AnalyzedShader>, String> {
        self.shaders
            .iter()
            .map(|input| {
                let constants: Vec<(&str, f64)> = input
                    .constants
                    .iter()
                    .map(|(k, v)| (k.as_str(), *v))
                    .collect();
                analyze_runtime_shader(&input.name, &input.wgsl, &constants)
            })
            .collect()
    }

    fn analyze_facts(&self) -> Result<Vec<analyze::AnalyzedShader>, String> {
        self.facts
            .iter()
            .map(|(name, wgsl)| analyze_facts(name, wgsl))
            .collect()
    }

    /// Validates, precompiles into `cache_dir`, and returns in-memory
    /// `(name, source_hash, PrecompiledShader)` tuples for runtime/test use.
    pub fn compile_in_memory(
        &self,
        cache_dir: &Path,
    ) -> Result<Vec<(String, u64, cranpose_ui_graphics::PrecompiledShader)>, String> {
        Ok(self.compile_in_memory_bundle(cache_dir)?.shaders)
    }

    /// Validates, precompiles into `cache_dir`, and returns both in-memory
    /// shaders and any offline native Apple GPU binary archive produced.
    pub fn compile_in_memory_bundle(&self, cache_dir: &Path) -> Result<CompiledBundle, String> {
        let facts = self.analyze_facts()?;
        Ok(self
            .compile_modules_in_memory(cache_dir)?
            .with_facts(&facts))
    }

    fn compile_modules_in_memory(&self, cache_dir: &Path) -> Result<CompiledBundle, String> {
        fs::create_dir_all(cache_dir)
            .map_err(|err| format!("create `{}` failed: {err}", cache_dir.display()))?;
        let analyzed = self.analyze_all()?;
        if analyzed.is_empty() {
            return Ok(CompiledBundle {
                shaders: Vec::new(),
                variants: Vec::new(),
                binary_archive: None,
                binary_archive_archs: Vec::new(),
            });
        }
        let resolved = resolve_target(self.target, &analyzed)?;
        if let Some(sdk) = apple_sdk_for_target(resolved) {
            let spec = self.apple_archive_spec(sdk);
            return compile_in_memory_apple(sdk, &self.name, cache_dir, &analyzed, &spec);
        }
        match resolved {
            PrecompileTarget::VulkanSpirV => {
                let variants = compile_in_memory_spirv(&self.name, cache_dir, &analyzed)?;
                Ok(compiled_bundle_from_variants(variants, None, Vec::new()))
            }
            PrecompileTarget::WebWgsl => {
                let selection = web_wgsl_selection(self.target);
                let variants =
                    compile_in_memory_web_wgsl(&self.name, cache_dir, &analyzed, selection)?;
                Ok(compiled_bundle_from_variants(variants, None, Vec::new()))
            }
            _ => {
                let variants = compile_in_memory_wgsl_only(&analyzed);
                Ok(compiled_bundle_from_variants(variants, None, Vec::new()))
            }
        }
    }

    /// Validates, specializes, and compiles each shader with `compile` in memory.
    pub fn compile_with_external(
        &self,
        mut compile: impl FnMut(&ExternalShaderInput<'_>) -> Result<ExternalShaderOutput, String>,
    ) -> Result<CompiledBundle, String> {
        let analyzed = self.analyze_all()?;
        let facts = self.analyze_facts()?;
        Ok(external::compile_in_memory(&analyzed, &mut compile)?.with_facts(&facts))
    }

    /// Validates, specializes, compiles each shader with `compile`, and writes
    /// `<out_dir>/<name>.rs` plus generated binary/WGSL artifacts.
    pub fn build_into_with_external(
        &self,
        out_dir: &Path,
        mut compile: impl FnMut(&ExternalShaderInput<'_>) -> Result<ExternalShaderOutput, String>,
    ) -> Result<PrecompileReport, String> {
        let analyzed = self.analyze_all()?;
        let facts = self.analyze_facts()?;
        external::build_into(&self.name, out_dir, &analyzed, &facts, &mut compile)
    }

    /// Validates, precompiles, and writes `$OUT_DIR/<name>.rs`.
    pub fn build(&self) -> Result<PrecompileReport, String> {
        let report = self.build_into(&cargo_out_dir()?)?;
        spirv::warn_without_spirv_opt(report.target);
        Ok(report)
    }

    /// Validates, precompiles, and writes `<out_dir>/<name>.rs`.
    pub fn build_into(&self, out_dir: &Path) -> Result<PrecompileReport, String> {
        fs::create_dir_all(out_dir)
            .map_err(|err| format!("create `{}` failed: {err}", out_dir.display()))?;
        let analyzed = self.analyze_all()?;
        let facts = self.analyze_facts()?;
        let generated_rs = out_dir.join(format!("{}.rs", self.name));
        let (effective, generated, archive) = if analyzed.is_empty() {
            let empty = GeneratedBundle::without_archive(Vec::new());
            (PrecompileTarget::WgslOnly, empty, None)
        } else {
            self.emit_target(resolve_target(self.target, &analyzed)?, out_dir, &analyzed)?
        };
        let (binary_archive, binary_archive_archs) = match archive {
            Some(built) => {
                let final_path = stage_binary_archive(
                    &self.name,
                    &built.path,
                    self.binary_archive_out_dir.as_deref(),
                )?;
                (Some(final_path), built.archs)
            }
            None => (None, Vec::new()),
        };
        fs::write(&generated_rs, generated.finish(&facts))
            .map_err(|err| format!("write `{}` failed: {err}", generated_rs.display()))?;
        Ok(PrecompileReport {
            generated_rs,
            target: effective,
            shader_count: analyzed.len() + facts.len(),
            binary_archive,
            binary_archive_archs,
        })
    }

    fn emit_target(
        &self,
        resolved: PrecompileTarget,
        out_dir: &Path,
        analyzed: &[analyze::AnalyzedShader],
    ) -> Result<EmittedTarget, String> {
        match resolved {
            PrecompileTarget::IosMetal
            | PrecompileTarget::IosSimulatorMetal
            | PrecompileTarget::MacOsMetal => {
                let sdk = match resolved {
                    PrecompileTarget::IosMetal => AppleSdk::Ios,
                    PrecompileTarget::IosSimulatorMetal => AppleSdk::IosSimulator,
                    _ => AppleSdk::MacOs,
                };
                let spec = self.apple_archive_spec(sdk);
                emit_apple(sdk, resolved, &self.name, out_dir, analyzed, &spec)
            }
            PrecompileTarget::VulkanSpirV => {
                let entries = spirv::compile_spirv_bundle(&self.name, out_dir, analyzed)?;
                Ok((
                    PrecompileTarget::VulkanSpirV,
                    emit_spirv_rs(analyzed, &entries),
                    None,
                ))
            }
            PrecompileTarget::WebWgsl => {
                let selection = web_wgsl_selection(self.target);
                let entries =
                    wgsl::compile_web_wgsl_bundle(&self.name, out_dir, analyzed, selection)?;
                Ok((
                    PrecompileTarget::WebWgsl,
                    emit_web_wgsl_rs(analyzed, &entries),
                    None,
                ))
            }
            PrecompileTarget::WgslOnly | PrecompileTarget::Auto => Ok((
                PrecompileTarget::WgslOnly,
                emit_wgsl_only_rs(analyzed),
                None,
            )),
            PrecompileTarget::External => Err(
                "PrecompileTarget::External requires calling build_into_with_external or compile_with_external"
                    .to_owned(),
            ),
        }
    }
}

fn binary_archive_filename(bundle_name: &str) -> String {
    format!("{bundle_name}.binary.metallib")
}

fn stage_binary_archive(
    bundle_name: &str,
    built_path: &Path,
    out_dir: Option<&Path>,
) -> Result<PathBuf, String> {
    let Some(dir) = out_dir else {
        return Ok(built_path.to_path_buf());
    };
    fs::create_dir_all(dir).map_err(|err| format!("create `{}` failed: {err}", dir.display()))?;
    let dest = dir.join(binary_archive_filename(bundle_name));
    let tmp = dir.join(format!("{bundle_name}.binary.metallib.tmp"));
    drop(fs::remove_file(&tmp));
    fs::copy(built_path, &tmp).map_err(|err| {
        format!(
            "copy `{}` to `{}` failed: {err}",
            built_path.display(),
            tmp.display()
        )
    })?;
    fs::rename(&tmp, &dest).map_err(|err| format!("rename `{}` failed: {err}", dest.display()))?;
    Ok(dest)
}

pub(crate) fn compiled_bundle_from_variants(
    variants: Vec<(String, u64, u64, cranpose_ui_graphics::PrecompiledShader)>,
    binary_archive: Option<PathBuf>,
    binary_archive_archs: Vec<String>,
) -> CompiledBundle {
    let shaders = variants
        .iter()
        .map(|(name, source_hash, _, pre)| (name.clone(), *source_hash, pre.clone()))
        .collect();
    CompiledBundle {
        shaders,
        variants,
        binary_archive,
        binary_archive_archs,
    }
}

fn compile_in_memory_apple(
    sdk: AppleSdk,
    bundle_name: &str,
    cache_dir: &Path,
    analyzed: &[analyze::AnalyzedShader],
    archive_spec: &MetalArchiveSpec<'_>,
) -> Result<CompiledBundle, String> {
    use std::borrow::Cow;

    let lib = metal::compile_metallib(sdk, bundle_name, cache_dir, analyzed)?;
    let archive =
        metal_archive::compile_binary_archive(sdk, bundle_name, cache_dir, &lib, archive_spec)?;
    let has_binary_archive = archive.is_some();
    let bytes = fs::read(&lib.path).map_err(|err| format!("read metallib: {err}"))?;
    let variants = analyzed
        .iter()
        .zip(lib.fragment_entries)
        .map(|(shader, frag)| {
            (
                shader.name.clone(),
                shader.source_hash,
                shader.overrides_hash,
                cranpose_ui_graphics::PrecompiledShader {
                    vertex_entry: Cow::Owned(lib.vertex_entry.clone()),
                    fragment_entry: Cow::Owned(frag),
                    metallib: Some(Cow::Owned(bytes.clone())),
                    spirv: None,
                    wgsl: None,
                    library_hash: lib.library_hash,
                    metal_binary_archive: has_binary_archive,
                    position_independent: shader.position_independent,
                    sizes_input: shader.sizes_input,
                    operations: shader.operations,
                },
            )
        })
        .collect();
    let (binary_archive, binary_archive_archs) = match archive {
        Some(built) => (Some(built.path), built.archs),
        None => (None, Vec::new()),
    };
    Ok(compiled_bundle_from_variants(
        variants,
        binary_archive,
        binary_archive_archs,
    ))
}

fn compile_in_memory_spirv(
    bundle_name: &str,
    cache_dir: &Path,
    analyzed: &[analyze::AnalyzedShader],
) -> Result<Vec<(String, u64, u64, cranpose_ui_graphics::PrecompiledShader)>, String> {
    use std::borrow::Cow;

    let entries = spirv::compile_spirv_bundle(bundle_name, cache_dir, analyzed)?;
    analyzed
        .iter()
        .zip(entries)
        .map(|(shader, entry)| {
            let bytes = fs::read(&entry.path).map_err(|err| format!("read spirv: {err}"))?;
            Ok((
                shader.name.clone(),
                shader.source_hash,
                shader.overrides_hash,
                cranpose_ui_graphics::PrecompiledShader {
                    vertex_entry: Cow::Borrowed("fullscreen_vs"),
                    fragment_entry: Cow::Borrowed("effect_fs"),
                    metallib: None,
                    spirv: Some(cranpose_ui_graphics::PrecompiledWords::Plain(Cow::Owned(
                        bytes,
                    ))),
                    wgsl: None,
                    library_hash: entry.library_hash,
                    metal_binary_archive: false,
                    position_independent: shader.position_independent,
                    sizes_input: shader.sizes_input,
                    operations: shader.operations,
                },
            ))
        })
        .collect()
}

fn web_wgsl_selection(requested: PrecompileTarget) -> wgsl::WebWgslSelection {
    if requested == PrecompileTarget::Auto {
        wgsl::WebWgslSelection::SpecializedOnly
    } else {
        wgsl::WebWgslSelection::All
    }
}

fn compile_in_memory_web_wgsl(
    bundle_name: &str,
    cache_dir: &Path,
    analyzed: &[analyze::AnalyzedShader],
    selection: wgsl::WebWgslSelection,
) -> Result<Vec<(String, u64, u64, cranpose_ui_graphics::PrecompiledShader)>, String> {
    use std::borrow::Cow;

    let entries = wgsl::compile_web_wgsl_bundle(bundle_name, cache_dir, analyzed, selection)?;
    analyzed
        .iter()
        .zip(entries)
        .map(|(shader, entry)| {
            let (wgsl, library_hash) = match entry {
                Some(entry) => {
                    let text = fs::read_to_string(&entry.path)
                        .map_err(|err| format!("read wgsl: {err}"))?;
                    (Some(Cow::Owned(text)), entry.library_hash)
                }
                None => (None, 0),
            };
            Ok((
                shader.name.clone(),
                shader.source_hash,
                shader.overrides_hash,
                cranpose_ui_graphics::PrecompiledShader {
                    vertex_entry: Cow::Borrowed("fullscreen_vs"),
                    fragment_entry: Cow::Borrowed("effect_fs"),
                    metallib: None,
                    spirv: None,
                    wgsl,
                    library_hash,
                    metal_binary_archive: false,
                    position_independent: shader.position_independent,
                    sizes_input: shader.sizes_input,
                    operations: shader.operations,
                },
            ))
        })
        .collect()
}

fn compile_in_memory_wgsl_only(
    analyzed: &[analyze::AnalyzedShader],
) -> Vec<(String, u64, u64, cranpose_ui_graphics::PrecompiledShader)> {
    use std::borrow::Cow;

    analyzed
        .iter()
        .map(|shader| {
            (
                shader.name.clone(),
                shader.source_hash,
                shader.overrides_hash,
                cranpose_ui_graphics::PrecompiledShader {
                    vertex_entry: Cow::Borrowed("fullscreen_vs"),
                    fragment_entry: Cow::Borrowed("effect_fs"),
                    metallib: None,
                    spirv: None,
                    wgsl: None,
                    library_hash: 0,
                    metal_binary_archive: false,
                    position_independent: shader.position_independent,
                    sizes_input: shader.sizes_input,
                    operations: shader.operations,
                },
            )
        })
        .collect()
}

// The target that a bundle builds for `requested`.
fn resolve_target(
    requested: PrecompileTarget,
    analyzed: &[analyze::AnalyzedShader],
) -> Result<PrecompileTarget, String> {
    let target = if requested == PrecompileTarget::Auto {
        build_target(analyzed)
    } else {
        requested
    };
    let Some(sdk) = apple_sdk_for_target(target) else {
        return Ok(target);
    };
    if metal::toolchain_available(sdk) {
        return Ok(target);
    }
    let missing = format!(
        "the Apple Metal toolchain of the SDK `{}` is missing",
        sdk.sdk_name()
    );
    if requested != PrecompileTarget::Auto {
        return Err(format!(
            "{missing} for `{target:?}`: build on macOS with Xcode or select `PrecompileTarget::WgslOnly`"
        ));
    }
    build_messages::warn_once(format!(
        "{missing}, so the app compiles its shaders when it starts and its first start takes longer. Xcode brings the toolchain; Xcode 26 and later load it with `xcodebuild -downloadComponent MetalToolchain`"
    ));
    Ok(PrecompileTarget::WgslOnly)
}

// The target of the crate that the build script builds.
#[expect(
    clippy::disallowed_methods,
    reason = "build-script crate reads Cargo target cfg environment variables"
)]
fn build_target(analyzed: &[analyze::AnalyzedShader]) -> PrecompileTarget {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let target_arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if target_arch == "wasm32" {
        return if analyzed.iter().any(|shader| shader.overrides_hash != 0) {
            PrecompileTarget::WebWgsl
        } else {
            PrecompileTarget::WgslOnly
        };
    }
    match (target_os.as_str(), target_env.as_str()) {
        ("ios", "sim") => PrecompileTarget::IosSimulatorMetal,
        ("ios", _) => PrecompileTarget::IosMetal,
        ("macos", _) => PrecompileTarget::MacOsMetal,
        ("android" | "linux", _) => PrecompileTarget::VulkanSpirV,
        _ => PrecompileTarget::WgslOnly,
    }
}

fn apple_sdk_for_target(target: PrecompileTarget) -> Option<AppleSdk> {
    match target {
        PrecompileTarget::IosMetal => Some(AppleSdk::Ios),
        PrecompileTarget::IosSimulatorMetal => Some(AppleSdk::IosSimulator),
        PrecompileTarget::MacOsMetal => Some(AppleSdk::MacOs),
        _ => None,
    }
}

fn emit_apple(
    sdk: AppleSdk,
    target: PrecompileTarget,
    bundle_name: &str,
    out_dir: &Path,
    analyzed: &[analyze::AnalyzedShader],
    archive_spec: &MetalArchiveSpec<'_>,
) -> Result<EmittedTarget, String> {
    let lib = metal::compile_metallib(sdk, bundle_name, out_dir, analyzed)?;
    let archive =
        metal_archive::compile_binary_archive(sdk, bundle_name, out_dir, &lib, archive_spec)?;
    let code = emit_metallib_rs(bundle_name, analyzed, &lib, archive.as_ref());
    Ok((target, code, archive))
}

// The directory Cargo gives a build script for its generated code.
#[expect(
    clippy::disallowed_methods,
    reason = "build-script crate reads Cargo OUT_DIR"
)]
pub(crate) fn cargo_out_dir() -> Result<PathBuf, String> {
    std::env::var("OUT_DIR")
        .map(PathBuf::from)
        .map_err(|err| format!("OUT_DIR not set: {err}"))
}

#[cfg(test)]
#[path = "tests/lib_tests.rs"]
mod tests;
