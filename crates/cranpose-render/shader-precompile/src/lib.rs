#![deny(missing_docs)]
//! Build-time WGSL to `.metallib` (Apple Metal) and SPIR-V (Vulkan)
//! precompiler for Cranpose [`cranpose_ui_graphics::RuntimeShader`] modules.
//!
//! Call [`RuntimeShaderBundle`] from an application's `build.rs` to validate
//! WGSL shaders offline, extract static analysis facts (`position_independent`,
//! `sizes_input`), compile them into target bytecode, and generate a Rust
//! module in `OUT_DIR` whose helpers return precompiled `RuntimeShader`s.

mod analyze;
mod metal;
mod spirv;

use std::{
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

use analyze::analyze_runtime_shader;
use metal::AppleSdk;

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
}

/// Collects WGSL `RuntimeShader` sources in a `build.rs` and compiles them into
/// target-native bytecode (`.metallib` on Apple, `.spv` on Vulkan).
pub struct RuntimeShaderBundle {
    name: String,
    target: PrecompileTarget,
    shaders: Vec<(String, String)>,
}

impl RuntimeShaderBundle {
    /// Creates a new bundle that will emit `$OUT_DIR/<name>.rs`.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            target: PrecompileTarget::Auto,
            shaders: Vec::new(),
        }
    }

    /// Overrides automatic target detection.
    pub fn with_target(mut self, target: PrecompileTarget) -> Self {
        self.target = target;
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
        fs::create_dir_all(cache_dir)
            .map_err(|err| format!("create `{}` failed: {err}", cache_dir.display()))?;
        let analyzed: Vec<_> = self
            .shaders
            .iter()
            .map(|(name, wgsl)| analyze_runtime_shader(name, wgsl))
            .collect::<Result<Vec<_>, String>>()?;
        if analyzed.is_empty() {
            return Ok(Vec::new());
        }
        match resolve_target(self.target) {
            PrecompileTarget::IosMetal if metal::toolchain_available(AppleSdk::Ios) => {
                compile_in_memory_apple(AppleSdk::Ios, &self.name, cache_dir, &analyzed)
            }
            PrecompileTarget::MacOsMetal if metal::toolchain_available(AppleSdk::MacOs) => {
                compile_in_memory_apple(AppleSdk::MacOs, &self.name, cache_dir, &analyzed)
            }
            PrecompileTarget::VulkanSpirV => {
                compile_in_memory_spirv(&self.name, cache_dir, &analyzed)
            }
            _ => Ok(compile_in_memory_wgsl_only(&analyzed)),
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
        let (effective, code) = if analyzed.is_empty() {
            (PrecompileTarget::WgslOnly, emit_empty_rs())
        } else {
            match resolved {
                PrecompileTarget::IosMetal => emit_apple(
                    AppleSdk::Ios,
                    PrecompileTarget::IosMetal,
                    &self.name,
                    out_dir,
                    &analyzed,
                )?,
                PrecompileTarget::IosSimulatorMetal => emit_apple(
                    AppleSdk::IosSimulator,
                    PrecompileTarget::IosSimulatorMetal,
                    &self.name,
                    out_dir,
                    &analyzed,
                )?,
                PrecompileTarget::MacOsMetal => emit_apple(
                    AppleSdk::MacOs,
                    PrecompileTarget::MacOsMetal,
                    &self.name,
                    out_dir,
                    &analyzed,
                )?,
                PrecompileTarget::VulkanSpirV => {
                    let entries = spirv::compile_spirv_bundle(&self.name, out_dir, &analyzed)?;
                    (
                        PrecompileTarget::VulkanSpirV,
                        emit_spirv_rs(&analyzed, &entries),
                    )
                }
                PrecompileTarget::WgslOnly | PrecompileTarget::Auto => {
                    (PrecompileTarget::WgslOnly, emit_wgsl_only_rs(&analyzed))
                }
            }
        };

        fs::write(&generated_rs, code)
            .map_err(|err| format!("write `{}` failed: {err}", generated_rs.display()))?;
        Ok(PrecompileReport {
            generated_rs,
            target: effective,
            shader_count: analyzed.len(),
        })
    }
}

fn compile_in_memory_apple(
    sdk: AppleSdk,
    bundle_name: &str,
    cache_dir: &Path,
    analyzed: &[analyze::AnalyzedShader],
) -> Result<Vec<(String, u64, cranpose_ui_graphics::PrecompiledShader)>, String> {
    use std::borrow::Cow;

    let lib = metal::compile_metallib(sdk, bundle_name, cache_dir, analyzed)?;
    let bytes = fs::read(&lib.path).map_err(|err| format!("read metallib: {err}"))?;
    Ok(analyzed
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
                    position_independent: shader.position_independent,
                    sizes_input: shader.sizes_input,
                },
            )
        })
        .collect())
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
) -> Result<(PrecompileTarget, String), String> {
    if !metal::toolchain_available(sdk) {
        return Ok((PrecompileTarget::WgslOnly, emit_wgsl_only_rs(analyzed)));
    }
    let lib = metal::compile_metallib(sdk, bundle_name, out_dir, analyzed)?;
    Ok((target, emit_metallib_rs(analyzed, &lib)))
}

fn emit_empty_rs() -> String {
    "#[allow(dead_code)]\n\
     pub fn precompiled(_name: &str) -> Option<(u64, cranpose_ui_graphics::PrecompiledShader)> { None }\n"
        .to_owned()
}

fn emit_wgsl_only_rs(analyzed: &[analyze::AnalyzedShader]) -> String {
    let mut out = String::from(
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
             \x20           position_independent: {},\n\
             \x20           sizes_input: {},\n\
             \x20       }})),",
            shader.name, shader.source_hash, shader.position_independent, shader.sizes_input,
        );
    }
    out.push_str("        _ => None,\n    }\n}\n");
    out
}

fn emit_metallib_rs(analyzed: &[analyze::AnalyzedShader], lib: &metal::MetalLibOutput) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "const METALLIB: &[u8] = include_bytes!({:?});",
        lib.path.to_string_lossy()
    );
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
             \x20           position_independent: {},\n\
             \x20           sizes_input: {},\n\
             \x20       }})),",
            shader.name,
            shader.source_hash,
            lib.vertex_entry,
            frag,
            lib.library_hash,
            shader.position_independent,
            shader.sizes_input,
        );
    }
    out.push_str("        _ => None,\n    }\n}\n");
    out
}

fn emit_spirv_rs(analyzed: &[analyze::AnalyzedShader], entries: &[spirv::SpirvEntry]) -> String {
    let mut out = String::from(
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
