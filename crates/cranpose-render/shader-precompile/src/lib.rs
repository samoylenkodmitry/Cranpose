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

use analyze::analyze_runtime_shader;
use cranpose_ui_graphics::FxHashSet;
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

    /// Adds a pre-configured [`cranpose_ui_graphics::RuntimeShader`] (its WGSL
    /// source and active override constants) to the bundle.
    pub fn add_runtime_shader(
        &mut self,
        name: impl Into<String>,
        shader: &cranpose_ui_graphics::RuntimeShader,
    ) -> &mut Self {
        self.add_specialized(name, shader.source(), shader.overrides())
    }

    /// Adds Cranpose's built-in framework runtime shaders and their canonical
    /// specialized variants, including Liquid Glass, vibrancy, control content,
    /// tab lighting, floating lighting, gradient masks/blur, and GPU text brush.
    pub fn add_framework_runtime_shaders(&mut self) -> &mut Self {
        framework::add_framework_runtime_shaders(self);
        self
    }

    /// Adds only the folded specialized Liquid Glass presets whose dead-code
    /// folding substantially shrinks WGSL for WebGPU targets.
    pub fn add_framework_webgpu_folded_shaders(&mut self) -> &mut Self {
        framework::add_framework_webgpu_folded_shaders(self);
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
        let resolved = resolve_target(self.target, &analyzed);
        if let Some(sdk) = apple_sdk_for_target(resolved) {
            ensure_apple_toolchain(sdk, resolved)?;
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
        external::compile_in_memory(&analyzed, &mut compile)
    }

    /// Validates, specializes, compiles each shader with `compile`, and writes
    /// `<out_dir>/<name>.rs` plus generated binary/WGSL artifacts.
    pub fn build_into_with_external(
        &self,
        out_dir: &Path,
        mut compile: impl FnMut(&ExternalShaderInput<'_>) -> Result<ExternalShaderOutput, String>,
    ) -> Result<PrecompileReport, String> {
        let analyzed = self.analyze_all()?;
        external::build_into(&self.name, out_dir, &analyzed, &mut compile)
    }

    /// Validates, precompiles, and writes `$OUT_DIR/<name>.rs`.
    #[expect(
        clippy::disallowed_methods,
        reason = "build-script crate reads Cargo OUT_DIR and PROFILE"
    )]
    #[expect(
        clippy::print_stdout,
        reason = "Cargo reads build-script directives from stdout"
    )]
    pub fn build(&self) -> Result<PrecompileReport, String> {
        let out_dir = std::env::var("OUT_DIR")
            .map(PathBuf::from)
            .map_err(|err| format!("OUT_DIR not set: {err}"))?;
        let report = self.build_into(&out_dir)?;
        if report.target == PrecompileTarget::VulkanSpirV {
            println!("cargo::rerun-if-env-changed=SPIRV_OPT");
            println!("cargo::rerun-if-env-changed=ANDROID_NDK_HOME");
            println!("cargo::rerun-if-env-changed=ANDROID_NDK_ROOT");
            if std::env::var("PROFILE").is_ok_and(|profile| profile == "release")
                && spirv::find_spirv_opt().is_none()
            {
                println!(
                    "cargo::warning=spirv-opt not found in SPIRV_OPT, PATH, ANDROID_NDK_HOME, or ANDROID_NDK_ROOT; emitting unoptimized SPIR-V"
                );
            }
        }
        Ok(report)
    }

    /// Validates, precompiles, and writes `<out_dir>/<name>.rs`.
    pub fn build_into(&self, out_dir: &Path) -> Result<PrecompileReport, String> {
        fs::create_dir_all(out_dir)
            .map_err(|err| format!("create `{}` failed: {err}", out_dir.display()))?;
        let analyzed = self.analyze_all()?;
        let generated_rs = out_dir.join(format!("{}.rs", self.name));
        let (effective, code, archive) = if analyzed.is_empty() {
            (PrecompileTarget::WgslOnly, emit_empty_rs(), None)
        } else {
            self.emit_target(resolve_target(self.target, &analyzed), out_dir, &analyzed)?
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
        fs::write(&generated_rs, code)
            .map_err(|err| format!("write `{}` failed: {err}", generated_rs.display()))?;
        Ok(PrecompileReport {
            generated_rs,
            target: effective,
            shader_count: analyzed.len(),
            binary_archive,
            binary_archive_archs,
        })
    }

    fn emit_target(
        &self,
        resolved: PrecompileTarget,
        out_dir: &Path,
        analyzed: &[analyze::AnalyzedShader],
    ) -> Result<(PrecompileTarget, String, Option<BinaryArchiveOutput>), String> {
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
                    spirv: Some(Cow::Owned(bytes)),
                    wgsl: None,
                    library_hash: entry.library_hash,
                    metal_binary_archive: false,
                    position_independent: shader.position_independent,
                    sizes_input: shader.sizes_input,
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
                },
            )
        })
        .collect()
}

#[expect(
    clippy::disallowed_methods,
    reason = "build-script crate reads Cargo target cfg environment variables"
)]
fn resolve_target(
    requested: PrecompileTarget,
    analyzed: &[analyze::AnalyzedShader],
) -> PrecompileTarget {
    if requested != PrecompileTarget::Auto {
        return requested;
    }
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

fn ensure_apple_toolchain(sdk: AppleSdk, target: PrecompileTarget) -> Result<(), String> {
    if metal::toolchain_available(sdk) {
        return Ok(());
    }
    Err(format!(
        "Apple Metal toolchain (`xcrun -sdk {} --find metal` / `metallib`) is unavailable for `{target:?}`; build on macOS with Xcode or select `PrecompileTarget::WgslOnly`",
        sdk.sdk_name()
    ))
}

fn emit_apple(
    sdk: AppleSdk,
    target: PrecompileTarget,
    bundle_name: &str,
    out_dir: &Path,
    analyzed: &[analyze::AnalyzedShader],
    archive_spec: &MetalArchiveSpec<'_>,
) -> Result<(PrecompileTarget, String, Option<BinaryArchiveOutput>), String> {
    ensure_apple_toolchain(sdk, target)?;
    let lib = metal::compile_metallib(sdk, bundle_name, out_dir, analyzed)?;
    let archive =
        metal_archive::compile_binary_archive(sdk, bundle_name, out_dir, &lib, archive_spec)?;
    let code = emit_metallib_rs(bundle_name, analyzed, &lib, archive.as_ref());
    Ok((target, code, archive))
}

pub(crate) fn emit_no_archive_consts(out: &mut String) {
    out.push_str(
        "#[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\n\
         pub const BINARY_ARCHIVE_FILE: Option<&str> = None;\n\
         #[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\n\
         pub const BINARY_ARCHIVE_ARCHS: &[&str] = &[];\n",
    );
}

pub(crate) fn emit_empty_rs() -> String {
    let mut out = String::new();
    emit_no_archive_consts(&mut out);
    out.push_str(
        "#[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\n\
         pub fn precompiled(_name: &str) -> Option<(u64, cranpose_ui_graphics::PrecompiledShader)> { None }\n\
         #[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\n\
         pub fn precompiled_variant(_source_hash: u64, _overrides_hash: u64) -> Option<cranpose_ui_graphics::PrecompiledShader> { None }\n\
         #[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\n\
         pub fn precompiled_variants() -> Vec<(u64, u64, cranpose_ui_graphics::PrecompiledShader)> { Vec::new() }\n",
    );
    out
}

pub(crate) struct GeneratedEntry {
    name: String,
    source_hash: u64,
    overrides_hash: u64,
    expr: String,
}

pub(crate) fn emit_lookup_fns(out: &mut String, entries: &[GeneratedEntry]) {
    out.push_str(
        "const ENTRIES: &[(&str, u64, u64, cranpose_ui_graphics::PrecompiledShader)] = &[\n",
    );
    let mut seen = FxHashSet::default();
    let mut unique_indices = Vec::with_capacity(entries.len());
    for (idx, entry) in entries.iter().enumerate() {
        out.push_str(&format!(
            "    ({:?}, 0x{:016x}u64, 0x{:016x}u64, {}),\n",
            entry.name, entry.source_hash, entry.overrides_hash, entry.expr
        ));
        if seen.insert((entry.source_hash, entry.overrides_hash)) {
            unique_indices.push(idx);
        }
    }
    out.push_str("];\nconst UNIQUE_VARIANTS: &[usize] = &[");
    for idx in unique_indices {
        out.push_str(&format!("{idx}, "));
    }
    out.push_str(
        "];\n\
         #[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\n\
         pub fn precompiled(name: &str) -> Option<(u64, cranpose_ui_graphics::PrecompiledShader)> {\n\
         \x20   ENTRIES.iter().find(|e| e.0 == name).map(|e| (e.1, e.3.clone()))\n\
         }\n\
         #[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\n\
         pub fn precompiled_variant(source_hash: u64, overrides_hash: u64) -> Option<cranpose_ui_graphics::PrecompiledShader> {\n\
         \x20   ENTRIES.iter().find(|e| e.1 == source_hash && e.2 == overrides_hash).map(|e| e.3.clone())\n\
         }\n\
         #[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\n\
         pub fn precompiled_variants() -> Vec<(u64, u64, cranpose_ui_graphics::PrecompiledShader)> {\n\
         \x20   UNIQUE_VARIANTS.iter().map(|&idx| {\n\
         \x20       let (_, source_hash, overrides_hash, ref precompiled) = ENTRIES[idx];\n\
         \x20       (source_hash, overrides_hash, precompiled.clone())\n\
         \x20   }).collect()\n\
         }\n",
    );
}

pub(crate) struct PrecompiledExpr<'a> {
    pub(crate) vertex_entry: &'a str,
    pub(crate) fragment_entry: &'a str,
    pub(crate) metallib: &'a str,
    pub(crate) spirv: &'a str,
    pub(crate) wgsl: &'a str,
    pub(crate) library_hash: u64,
    pub(crate) metal_binary_archive: bool,
}

fn format_precompiled_expr(
    fields: &PrecompiledExpr<'_>,
    shader: &analyze::AnalyzedShader,
) -> String {
    format!(
        "cranpose_ui_graphics::PrecompiledShader {{\n\
         \x20           vertex_entry: std::borrow::Cow::Borrowed({:?}),\n\
         \x20           fragment_entry: std::borrow::Cow::Borrowed({:?}),\n\
         \x20           metallib: {},\n\
         \x20           spirv: {},\n\
         \x20           wgsl: {},\n\
         \x20           library_hash: 0x{:016x}u64,\n\
         \x20           metal_binary_archive: {},\n\
         \x20           position_independent: {},\n\
         \x20           sizes_input: {},\n\
         \x20       }}",
        fields.vertex_entry,
        fields.fragment_entry,
        fields.metallib,
        fields.spirv,
        fields.wgsl,
        fields.library_hash,
        fields.metal_binary_archive,
        shader.position_independent,
        shader.sizes_input,
    )
}

pub(crate) fn generated_entry(
    shader: &analyze::AnalyzedShader,
    fields: &PrecompiledExpr<'_>,
) -> GeneratedEntry {
    GeneratedEntry {
        name: shader.name.clone(),
        source_hash: shader.source_hash,
        overrides_hash: shader.overrides_hash,
        expr: format_precompiled_expr(fields, shader),
    }
}

fn emit_wgsl_only_rs(analyzed: &[analyze::AnalyzedShader]) -> String {
    let mut out = String::new();
    emit_no_archive_consts(&mut out);
    let fields = PrecompiledExpr {
        vertex_entry: "fullscreen_vs",
        fragment_entry: "effect_fs",
        metallib: "None",
        spirv: "None",
        wgsl: "None",
        library_hash: 0,
        metal_binary_archive: false,
    };
    let entries: Vec<GeneratedEntry> = analyzed
        .iter()
        .map(|shader| generated_entry(shader, &fields))
        .collect();
    emit_lookup_fns(&mut out, &entries);
    out
}

fn emit_metallib_rs(
    bundle_name: &str,
    analyzed: &[analyze::AnalyzedShader],
    lib: &metal::MetalLibOutput,
    archive: Option<&BinaryArchiveOutput>,
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "const METALLIB: &[u8] = include_bytes!({:?});\n",
        lib.path.to_string_lossy()
    ));
    match archive {
        Some(built) => {
            let filename = binary_archive_filename(bundle_name);
            out.push_str(&format!(
                "#[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\npub const BINARY_ARCHIVE_FILE: Option<&str> = Some({filename:?});\n"
            ));
            out.push_str(&format!(
                "#[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\npub const BINARY_ARCHIVE_ARCHS: &[&str] = &{:?};\n",
                built.archs
            ));
        }
        None => emit_no_archive_consts(&mut out),
    }
    let has_binary_archive = archive.is_some();
    let entries: Vec<GeneratedEntry> = analyzed
        .iter()
        .zip(&lib.fragment_entries)
        .map(|(shader, frag)| {
            let fields = PrecompiledExpr {
                vertex_entry: &lib.vertex_entry,
                fragment_entry: frag,
                metallib: "Some(std::borrow::Cow::Borrowed(METALLIB))",
                spirv: "None",
                wgsl: "None",
                library_hash: lib.library_hash,
                metal_binary_archive: has_binary_archive,
            };
            generated_entry(shader, &fields)
        })
        .collect();
    emit_lookup_fns(&mut out, &entries);
    out
}

#[derive(Clone, Copy)]
enum PayloadField {
    SpirV,
    WebWgsl,
}

fn emit_per_shader_rs(
    analyzed: &[analyze::AnalyzedShader],
    files: &[Option<(&Path, u64)>],
    payload: PayloadField,
) -> String {
    let mut out = String::new();
    emit_no_archive_consts(&mut out);
    let include_macro = match payload {
        PayloadField::SpirV => "include_bytes!",
        PayloadField::WebWgsl => "include_str!",
    };
    let generated: Vec<GeneratedEntry> = analyzed
        .iter()
        .zip(files)
        .map(|(shader, file)| {
            let expr = file.map(|(path, _)| {
                format!(
                    "Some(std::borrow::Cow::Borrowed({include_macro}({:?})))",
                    path.to_string_lossy()
                )
            });
            let (spirv, wgsl) = match (payload, expr.as_deref()) {
                (PayloadField::SpirV, Some(expr)) => (expr, "None"),
                (PayloadField::WebWgsl, Some(expr)) => ("None", expr),
                (_, None) => ("None", "None"),
            };
            let fields = PrecompiledExpr {
                vertex_entry: "fullscreen_vs",
                fragment_entry: "effect_fs",
                metallib: "None",
                spirv,
                wgsl,
                library_hash: file.map_or(0, |(_, hash)| hash),
                metal_binary_archive: false,
            };
            generated_entry(shader, &fields)
        })
        .collect();
    emit_lookup_fns(&mut out, &generated);
    out
}

fn emit_spirv_rs(analyzed: &[analyze::AnalyzedShader], entries: &[spirv::SpirvEntry]) -> String {
    let files: Vec<Option<(&Path, u64)>> = entries
        .iter()
        .map(|e| Some((e.path.as_path(), e.library_hash)))
        .collect();
    emit_per_shader_rs(analyzed, &files, PayloadField::SpirV)
}

fn emit_web_wgsl_rs(
    analyzed: &[analyze::AnalyzedShader],
    entries: &[Option<wgsl::WebWgslEntry>],
) -> String {
    let files: Vec<Option<(&Path, u64)>> = entries
        .iter()
        .map(|entry| entry.as_ref().map(|e| (e.path.as_path(), e.library_hash)))
        .collect();
    emit_per_shader_rs(analyzed, &files, PayloadField::WebWgsl)
}

#[cfg(test)]
#[path = "tests/lib_tests.rs"]
mod tests;
