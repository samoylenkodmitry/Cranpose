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
mod metal;
mod metal_archive;
mod spirv;

use std::{
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

use analyze::analyze_runtime_shader;
use metal::AppleSdk;
use metal_archive::BinaryArchiveOutput;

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
    /// Emit static analysis facts only (no backend bytecode; uses WGSL at runtime).
    WgslOnly,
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
    /// Optional offline native Apple GPU binary archive file on disk.
    pub binary_archive: Option<PathBuf>,
    /// Apple GPU architectures compiled into [`Self::binary_archive`].
    pub binary_archive_archs: Vec<String>,
}

/// Collects WGSL `RuntimeShader` sources in a `build.rs` and compiles them into
/// target-native bytecode (`.metallib` + optional offline `metal-tt` binary
/// archive on Apple, `.spv` on Vulkan).
pub struct RuntimeShaderBundle {
    name: String,
    target: PrecompileTarget,
    apple_gpu_archs: Vec<String>,
    binary_archive_out_dir: Option<PathBuf>,
    shaders: Vec<(String, String)>,
}

impl RuntimeShaderBundle {
    /// Creates a new bundle that will emit `$OUT_DIR/<name>.rs`.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            target: PrecompileTarget::Auto,
            apple_gpu_archs: Vec::new(),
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
        self.shaders.push((name.into(), wgsl.into()));
        self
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
        let analyzed: Vec<_> = self
            .shaders
            .iter()
            .map(|(name, wgsl)| analyze_runtime_shader(name, wgsl))
            .collect::<Result<Vec<_>, String>>()?;
        if analyzed.is_empty() {
            return Ok(CompiledBundle {
                shaders: Vec::new(),
                binary_archive: None,
                binary_archive_archs: Vec::new(),
            });
        }
        match resolve_target(self.target) {
            PrecompileTarget::IosMetal if metal::toolchain_available(AppleSdk::Ios) => {
                compile_in_memory_apple(
                    AppleSdk::Ios,
                    &self.name,
                    cache_dir,
                    &analyzed,
                    &self.apple_gpu_archs,
                )
            }
            PrecompileTarget::MacOsMetal if metal::toolchain_available(AppleSdk::MacOs) => {
                compile_in_memory_apple(
                    AppleSdk::MacOs,
                    &self.name,
                    cache_dir,
                    &analyzed,
                    &self.apple_gpu_archs,
                )
            }
            PrecompileTarget::VulkanSpirV => Ok(CompiledBundle {
                shaders: compile_in_memory_spirv(&self.name, cache_dir, &analyzed)?,
                binary_archive: None,
                binary_archive_archs: Vec::new(),
            }),
            _ => Ok(CompiledBundle {
                shaders: compile_in_memory_wgsl_only(&analyzed),
                binary_archive: None,
                binary_archive_archs: Vec::new(),
            }),
        }
    }

    /// Validates, precompiles, and writes `$OUT_DIR/<name>.rs`.
    pub fn build(&self) -> Result<PrecompileReport, String> {
        let out_dir = std::env::var("OUT_DIR")
            .map(PathBuf::from)
            .map_err(|err| format!("OUT_DIR not set: {err}"))?;
        self.build_into(&out_dir)
    }

    /// Validates, precompiles, and writes `<out_dir>/<name>.rs`.
    pub fn build_into(&self, out_dir: &Path) -> Result<PrecompileReport, String> {
        fs::create_dir_all(out_dir)
            .map_err(|err| format!("create `{}` failed: {err}", out_dir.display()))?;
        let analyzed: Vec<_> = self
            .shaders
            .iter()
            .map(|(name, wgsl)| analyze_runtime_shader(name, wgsl))
            .collect::<Result<Vec<_>, String>>()?;

        let resolved = resolve_target(self.target);
        let generated_rs = out_dir.join(format!("{}.rs", self.name));
        let (effective, code, archive) = if analyzed.is_empty() {
            (PrecompileTarget::WgslOnly, emit_empty_rs(), None)
        } else {
            match resolved {
                PrecompileTarget::IosMetal => emit_apple(
                    AppleSdk::Ios,
                    PrecompileTarget::IosMetal,
                    &self.name,
                    out_dir,
                    &analyzed,
                    &self.apple_gpu_archs,
                )?,
                PrecompileTarget::IosSimulatorMetal => emit_apple(
                    AppleSdk::IosSimulator,
                    PrecompileTarget::IosSimulatorMetal,
                    &self.name,
                    out_dir,
                    &analyzed,
                    &[],
                )?,
                PrecompileTarget::MacOsMetal => emit_apple(
                    AppleSdk::MacOs,
                    PrecompileTarget::MacOsMetal,
                    &self.name,
                    out_dir,
                    &analyzed,
                    &self.apple_gpu_archs,
                )?,
                PrecompileTarget::VulkanSpirV => {
                    let entries = spirv::compile_spirv_bundle(&self.name, out_dir, &analyzed)?;
                    (
                        PrecompileTarget::VulkanSpirV,
                        emit_spirv_rs(&analyzed, &entries),
                        None,
                    )
                }
                PrecompileTarget::WgslOnly | PrecompileTarget::Auto => (
                    PrecompileTarget::WgslOnly,
                    emit_wgsl_only_rs(&analyzed),
                    None,
                ),
            }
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
    let _ = fs::remove_file(&tmp);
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

fn compile_in_memory_apple(
    sdk: AppleSdk,
    bundle_name: &str,
    cache_dir: &Path,
    analyzed: &[analyze::AnalyzedShader],
    apple_gpu_archs: &[String],
) -> Result<CompiledBundle, String> {
    use std::borrow::Cow;

    let lib = metal::compile_metallib(sdk, bundle_name, cache_dir, analyzed)?;
    let archive =
        metal_archive::compile_binary_archive(sdk, bundle_name, cache_dir, &lib, apple_gpu_archs)?;
    let has_binary_archive = archive.is_some();
    let bytes = fs::read(&lib.path).map_err(|err| format!("read metallib: {err}"))?;
    let shaders = analyzed
        .iter()
        .zip(lib.fragment_entries)
        .map(|(shader, frag)| {
            (
                shader.name.clone(),
                shader.source_hash,
                cranpose_ui_graphics::PrecompiledShader {
                    vertex_entry: Cow::Owned(lib.vertex_entry.clone()),
                    fragment_entry: Cow::Owned(frag),
                    metallib: Some(Cow::Owned(bytes.clone())),
                    spirv: None,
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
    Ok(CompiledBundle {
        shaders,
        binary_archive,
        binary_archive_archs,
    })
}

fn compile_in_memory_spirv(
    bundle_name: &str,
    cache_dir: &Path,
    analyzed: &[analyze::AnalyzedShader],
) -> Result<Vec<(String, u64, cranpose_ui_graphics::PrecompiledShader)>, String> {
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
                cranpose_ui_graphics::PrecompiledShader {
                    vertex_entry: Cow::Borrowed("fullscreen_vs"),
                    fragment_entry: Cow::Borrowed("effect_fs"),
                    metallib: None,
                    spirv: Some(Cow::Owned(bytes)),
                    library_hash: entry.library_hash,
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
) -> Vec<(String, u64, cranpose_ui_graphics::PrecompiledShader)> {
    use std::borrow::Cow;

    analyzed
        .iter()
        .map(|shader| {
            (
                shader.name.clone(),
                shader.source_hash,
                cranpose_ui_graphics::PrecompiledShader {
                    vertex_entry: Cow::Borrowed("fullscreen_vs"),
                    fragment_entry: Cow::Borrowed("effect_fs"),
                    metallib: None,
                    spirv: None,
                    library_hash: 0,
                    metal_binary_archive: false,
                    position_independent: shader.position_independent,
                    sizes_input: shader.sizes_input,
                },
            )
        })
        .collect()
}

fn resolve_target(requested: PrecompileTarget) -> PrecompileTarget {
    if requested != PrecompileTarget::Auto {
        return requested;
    }
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let target_arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if target_arch == "wasm32" {
        return PrecompileTarget::WgslOnly;
    }
    match (target_os.as_str(), target_env.as_str()) {
        ("ios", "sim") => PrecompileTarget::IosSimulatorMetal,
        ("ios", _) => PrecompileTarget::IosMetal,
        ("macos", _) => PrecompileTarget::MacOsMetal,
        ("android" | "linux" | "windows", _) => PrecompileTarget::VulkanSpirV,
        _ => PrecompileTarget::WgslOnly,
    }
}

fn emit_apple(
    sdk: AppleSdk,
    target: PrecompileTarget,
    bundle_name: &str,
    out_dir: &Path,
    analyzed: &[analyze::AnalyzedShader],
    apple_gpu_archs: &[String],
) -> Result<(PrecompileTarget, String, Option<BinaryArchiveOutput>), String> {
    if !metal::toolchain_available(sdk) {
        return Ok((
            PrecompileTarget::WgslOnly,
            emit_wgsl_only_rs(analyzed),
            None,
        ));
    }
    let lib = metal::compile_metallib(sdk, bundle_name, out_dir, analyzed)?;
    let archive =
        metal_archive::compile_binary_archive(sdk, bundle_name, out_dir, &lib, apple_gpu_archs)?;
    let code = emit_metallib_rs(bundle_name, analyzed, &lib, archive.as_ref());
    Ok((target, code, archive))
}

fn emit_no_archive_consts(out: &mut String) {
    out.push_str(
        "#[allow(dead_code)]\n\
         pub const BINARY_ARCHIVE_FILE: Option<&str> = None;\n\
         #[allow(dead_code)]\n\
         pub const BINARY_ARCHIVE_ARCHS: &[&str] = &[];\n",
    );
}

fn emit_empty_rs() -> String {
    let mut out = String::new();
    emit_no_archive_consts(&mut out);
    out.push_str(
        "#[allow(dead_code)]\n\
         pub fn precompiled(_name: &str) -> Option<(u64, cranpose_ui_graphics::PrecompiledShader)> { None }\n",
    );
    out
}

fn emit_wgsl_only_rs(analyzed: &[analyze::AnalyzedShader]) -> String {
    let mut out = String::new();
    emit_no_archive_consts(&mut out);
    out.push_str(
        "#[allow(dead_code)]\n\
         pub fn precompiled(name: &str) -> Option<(u64, cranpose_ui_graphics::PrecompiledShader)> {\n\
         \x20   match name {\n",
    );
    for shader in analyzed {
        let _ = writeln!(
            out,
            "        {:?} => Some((0x{:016x}u64, cranpose_ui_graphics::PrecompiledShader {{\n\
             \x20           vertex_entry: std::borrow::Cow::Borrowed(\"fullscreen_vs\"),\n\
             \x20           fragment_entry: std::borrow::Cow::Borrowed(\"effect_fs\"),\n\
             \x20           metallib: None,\n\
             \x20           spirv: None,\n\
             \x20           library_hash: 0,\n\
             \x20           metal_binary_archive: false,\n\
             \x20           position_independent: {},\n\
             \x20           sizes_input: {},\n\
             \x20       }})),",
            shader.name, shader.source_hash, shader.position_independent, shader.sizes_input,
        );
    }
    out.push_str("        _ => None,\n    }\n}\n");
    out
}

fn emit_metallib_rs(
    bundle_name: &str,
    analyzed: &[analyze::AnalyzedShader],
    lib: &metal::MetalLibOutput,
    archive: Option<&BinaryArchiveOutput>,
) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "const METALLIB: &[u8] = include_bytes!({:?});",
        lib.path.to_string_lossy()
    );
    match archive {
        Some(built) => {
            let filename = binary_archive_filename(bundle_name);
            let _ = writeln!(
                out,
                "#[allow(dead_code)]\npub const BINARY_ARCHIVE_FILE: Option<&str> = Some({filename:?});"
            );
            let _ = writeln!(
                out,
                "#[allow(dead_code)]\npub const BINARY_ARCHIVE_ARCHS: &[&str] = &{:?};",
                built.archs
            );
        }
        None => emit_no_archive_consts(&mut out),
    }
    let has_binary_archive = archive.is_some();
    out.push_str(
        "#[allow(dead_code)]\n\
         pub fn precompiled(name: &str) -> Option<(u64, cranpose_ui_graphics::PrecompiledShader)> {\n\
         \x20   match name {\n",
    );
    for (shader, frag) in analyzed.iter().zip(&lib.fragment_entries) {
        let _ = writeln!(
            out,
            "        {:?} => Some((0x{:016x}u64, cranpose_ui_graphics::PrecompiledShader {{\n\
             \x20           vertex_entry: std::borrow::Cow::Borrowed({:?}),\n\
             \x20           fragment_entry: std::borrow::Cow::Borrowed({:?}),\n\
             \x20           metallib: Some(std::borrow::Cow::Borrowed(METALLIB)),\n\
             \x20           spirv: None,\n\
             \x20           library_hash: 0x{:016x}u64,\n\
             \x20           metal_binary_archive: {},\n\
             \x20           position_independent: {},\n\
             \x20           sizes_input: {},\n\
             \x20       }})),",
            shader.name,
            shader.source_hash,
            lib.vertex_entry,
            frag,
            lib.library_hash,
            has_binary_archive,
            shader.position_independent,
            shader.sizes_input,
        );
    }
    out.push_str("        _ => None,\n    }\n}\n");
    out
}

fn emit_spirv_rs(analyzed: &[analyze::AnalyzedShader], entries: &[spirv::SpirvEntry]) -> String {
    let mut out = String::new();
    emit_no_archive_consts(&mut out);
    out.push_str(
        "#[allow(dead_code)]\n\
         pub fn precompiled(name: &str) -> Option<(u64, cranpose_ui_graphics::PrecompiledShader)> {\n\
         \x20   match name {\n",
    );
    for (shader, entry) in analyzed.iter().zip(entries) {
        let _ = writeln!(
            out,
            "        {:?} => Some((0x{:016x}u64, cranpose_ui_graphics::PrecompiledShader {{\n\
             \x20           vertex_entry: std::borrow::Cow::Borrowed(\"fullscreen_vs\"),\n\
             \x20           fragment_entry: std::borrow::Cow::Borrowed(\"effect_fs\"),\n\
             \x20           metallib: None,\n\
             \x20           spirv: Some(std::borrow::Cow::Borrowed(include_bytes!({:?}))),\n\
             \x20           library_hash: 0x{:016x}u64,\n\
             \x20           metal_binary_archive: false,\n\
             \x20           position_independent: {},\n\
             \x20           sizes_input: {},\n\
             \x20       }})),",
            shader.name,
            shader.source_hash,
            entry.path.to_string_lossy(),
            entry.library_hash,
            shader.position_independent,
            shader.sizes_input,
        );
    }
    out.push_str("        _ => None,\n    }\n}\n");
    out
}
