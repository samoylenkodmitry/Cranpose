//! On the web with the `gl-templates` feature, writes
//! `OUT_DIR/gl_templates.rs`: the GLSL templates of each built-in fixed and
//! runtime shader module (`cranpose_gl_templates`), which a WebGL device builds
//! pipelines from instead of running naga on the page.
//!
//! Writes `OUT_DIR/framework_runtime_shaders.rs` and
//! `OUT_DIR/manifest_runtime_shaders.rs`:
//! - On native targets: `.metallib` (Apple, plus optional `metal-tt`
//!   `MTLBinaryArchive`) or optimized SPIR-V (Vulkan) for built-in framework
//!   runtime shaders and any shaders listed in `CRANPOSE_SHADER_MANIFEST` /
//!   captured in `CRANPOSE_FIRST_SCREEN_PIPELINES`.
//! - On web (`wasm32`): pre-folded, compacted WGSL for specialized Liquid Glass
//!   presets and manifest runtime shaders so WebGPU compilers parse less code.
//!
//! Writes `OUT_DIR/framework_fixed_shaders.rs` and
//! `OUT_DIR/manifest_fixed_shaders.rs`:
//! - On native targets: `.metallib` (Apple) or optimized SPIR-V (Vulkan) for
//!   Cranpose's built-in fixed core modules, override-specialized stages, and
//!   any general WGSL modules listed in `CRANPOSE_SHADER_MANIFEST`.

#![allow(
    clippy::disallowed_methods,
    reason = "a build script reads cargo's environment"
)]

use std::path::{Path, PathBuf};

use cranpose_shader_precompile::{
    DEFAULT_IOS_GPU_ARCHS, DEFAULT_MACOS_GPU_ARCHS, ManifestBundleConfig, MetalPipelineDescriptor,
    PrecompileTarget, RuntimeShaderBundle, SHADER_MANIFEST_VERSION, ShaderManifest,
    ShaderModuleBundle, build_manifest, load_shader_manifest,
};

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed=CRANPOSE_SHADER_MANIFEST");
    println!("cargo::rerun-if-env-changed=CRANPOSE_FIRST_SCREEN_PIPELINES");
    println!("cargo::rerun-if-env-changed=CRANPOSE_APPLE_GPU_ARCHS");
    println!("cargo::rerun-if-env-changed=CRANPOSE_BINARY_ARCHIVE_DIR");
    println!("cargo::rerun-if-env-changed=CRANPOSE_STRICT_SHADERS");

    println!("cargo::rustc-check-cfg=cfg(vulkan_spirv_cache)");
    println!("cargo::rustc-check-cfg=cfg(cranos_target)");
    let target_arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_vendor = std::env::var("CARGO_CFG_TARGET_VENDOR").unwrap_or_default();
    let is_wasm = target_arch == "wasm32";
    let is_cranos = target_os == "zkvm" || (target_os == "hermit" && target_vendor == "cranos");
    if is_cranos {
        println!("cargo::rustc-cfg=cranos_target");
    }
    if !is_wasm
        && !is_cranos
        && !matches!(target_os.as_str(), "macos" | "ios" | "watchos" | "windows")
    {
        println!("cargo::rustc-cfg=vulkan_spirv_cache");
    }
    #[cfg(feature = "gl-templates")]
    if is_wasm && let Err(error) = templates::write() {
        println!("cargo::error={error}");
    }

    let manifest_path = non_empty_env_path("CRANPOSE_SHADER_MANIFEST");
    let first_screen_records = non_empty_env_path("CRANPOSE_FIRST_SCREEN_PIPELINES");
    let loaded_manifest =
        match load_effective_manifest(manifest_path.as_deref(), first_screen_records.as_deref()) {
            Ok(manifest) => manifest,
            Err(error) => {
                println!("cargo::error={error}");
                return;
            }
        };

    let apple_gpu_archs = if is_wasm {
        Vec::new()
    } else {
        resolve_apple_gpu_archs(manifest_path.is_some())
    };
    let archive_out_dir = non_empty_env_path("CRANPOSE_BINARY_ARCHIVE_DIR").or_else(|| {
        manifest_path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
    });
    let metal_descriptors = loaded_manifest
        .as_ref()
        .filter(|manifest| !manifest.metal_pipeline_descriptors.is_empty())
        .map_or_else(
            MetalPipelineDescriptor::cranpose_composition_targets,
            |manifest| manifest.metal_pipeline_descriptors.clone(),
        );

    build_framework_bundles(
        is_wasm,
        &apple_gpu_archs,
        &metal_descriptors,
        archive_out_dir.as_deref(),
    );
    build_manifest_bundles(loaded_manifest, is_wasm, apple_gpu_archs, archive_out_dir);
}

fn build_framework_bundles(
    is_wasm: bool,
    apple_gpu_archs: &[String],
    metal_descriptors: &[MetalPipelineDescriptor],
    archive_out_dir: Option<&Path>,
) {
    let mut bundle = RuntimeShaderBundle::new("framework_runtime_shaders");
    if is_wasm {
        // WebGPU pre-folded Liquid Glass presets are emitted by `cranpose-liquid`
        // and registered on first use so apps without Liquid Glass dead-strip them.
        bundle = bundle.with_target(PrecompileTarget::WebWgsl);
    } else {
        let arch_refs: Vec<&str> = apple_gpu_archs.iter().map(String::as_str).collect();
        bundle = bundle
            .with_apple_gpu_archs(&arch_refs)
            .with_metal_pipeline_descriptors(metal_descriptors);
        if let Some(dir) = archive_out_dir {
            bundle = bundle.with_binary_archive_out_dir(dir);
        }
        bundle.add_framework_runtime_shaders();
    }
    if let Err(error) = bundle.build() {
        println!("cargo::error=precompile framework runtime shaders failed: {error}");
    }

    let mut fixed_bundle = ShaderModuleBundle::new("framework_fixed_shaders");
    if !is_wasm {
        fixed_bundle.add_framework_fixed_core_shaders();
    }
    if let Err(error) = fixed_bundle.build() {
        println!("cargo::error=precompile framework fixed shaders failed: {error}");
    }
}

fn build_manifest_bundles(
    loaded_manifest: Option<ShaderManifest>,
    is_wasm: bool,
    apple_gpu_archs: Vec<String>,
    binary_archive_out_dir: Option<PathBuf>,
) {
    let Some(manifest) = loaded_manifest else {
        if let Err(error) = RuntimeShaderBundle::new("manifest_runtime_shaders").build() {
            println!("cargo::error=emit empty manifest runtime shaders failed: {error}");
        }
        if let Err(error) = ShaderModuleBundle::new("manifest_fixed_shaders").build() {
            println!("cargo::error=emit empty manifest fixed shaders failed: {error}");
        }
        return;
    };
    let strict = std::env::var("CRANPOSE_STRICT_SHADERS").is_ok_and(|value| value == "1");
    let config = ManifestBundleConfig {
        target: if is_wasm {
            PrecompileTarget::WebWgsl
        } else {
            PrecompileTarget::Auto
        },
        strict,
        apple_gpu_archs,
        binary_archive_out_dir,
    };
    if let Err(error) = build_manifest(
        &manifest,
        "manifest_runtime_shaders",
        "manifest_fixed_shaders",
        &config,
    ) {
        println!("cargo::error=precompile manifest shaders failed: {error}");
    }
}

fn non_empty_env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn load_effective_manifest(
    manifest_path: Option<&Path>,
    first_screen_records: Option<&Path>,
) -> Result<Option<ShaderManifest>, String> {
    if let Some(path) = manifest_path {
        println!("cargo::rerun-if-changed={}", path.display());
        let mut manifest = load_shader_manifest(path)?;
        if manifest.pipeline_records.is_none()
            && let Some(records) = first_screen_records
        {
            manifest.pipeline_records = Some(records.to_path_buf());
        }
        if let Some(records) = &manifest.pipeline_records {
            println!("cargo::rerun-if-changed={}", records.display());
        }
        return Ok(Some(manifest));
    }
    if let Some(records) = first_screen_records {
        println!("cargo::rerun-if-changed={}", records.display());
        return Ok(Some(ShaderManifest {
            version: SHADER_MANIFEST_VERSION,
            modules: Vec::new(),
            pipeline_records: Some(records.to_path_buf()),
            metal_pipeline_descriptors: Vec::new(),
        }));
    }
    Ok(None)
}

fn resolve_apple_gpu_archs(has_manifest: bool) -> Vec<String> {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let default_archs: &[&str] = match (target_os.as_str(), target_env.as_str()) {
        ("ios", "sim") => return Vec::new(),
        ("ios", _) => DEFAULT_IOS_GPU_ARCHS,
        ("macos", _) => DEFAULT_MACOS_GPU_ARCHS,
        _ => return Vec::new(),
    };
    if let Ok(explicit) = std::env::var("CRANPOSE_APPLE_GPU_ARCHS") {
        let trimmed = explicit.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("none")
            || trimmed == "0"
            || trimmed.eq_ignore_ascii_case("false")
        {
            return Vec::new();
        }
        if trimmed.eq_ignore_ascii_case("default") {
            return default_archs.iter().map(|&arch| arch.to_owned()).collect();
        }
        return trimmed
            .split(',')
            .map(str::trim)
            .filter(|arch| !arch.is_empty())
            .map(ToOwned::to_owned)
            .collect();
    }
    let is_release = std::env::var("PROFILE").is_ok_and(|profile| profile == "release");
    if has_manifest || is_release {
        default_archs.iter().map(|&arch| arch.to_owned()).collect()
    } else {
        Vec::new()
    }
}

#[cfg(feature = "gl-templates")]
mod templates {
    use cranpose_ui_graphics::framework_shaders::{GPU_TEXT_BRUSH_EFFECT_WGSL, MODULES};

    pub(super) fn write() -> Result<(), String> {
        let out = std::env::var_os("OUT_DIR").ok_or("OUT_DIR unset")?;
        // UI and Liquid runtime shader GLSL templates are emitted and
        // registered by their owning crates (`cranpose-ui-graphics`, `cranpose-liquid`)
        // so apps that never construct those effects dead-strip them.
        let modules = MODULES
            .into_iter()
            .chain([("GPU_TEXT_BRUSH_EFFECT", GPU_TEXT_BRUSH_EFFECT_WGSL)])
            .map(|(name, wgsl)| {
                cranpose_gl_templates::module_templates(wgsl)
                    .map(|templates| (name, templates))
                    .map_err(|error| format!("{name}: {error}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        std::fs::write(
            std::path::Path::new(&out).join("gl_templates.rs"),
            cranpose_gl_templates::rust_source(&modules),
        )
        .map_err(|error| error.to_string())
    }
}
