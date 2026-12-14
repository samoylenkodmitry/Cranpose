//! On the web with the `gl-templates` feature, writes
//! `OUT_DIR/gl_templates.rs`: the GLSL templates of each built-in fixed and
//! runtime shader module (`cranpose_gl_templates`), which a WebGL device builds
//! pipelines from instead of running naga on the page.
//!
//! Writes `OUT_DIR/framework_runtime_shaders.rs`:
//! - On native targets: `.metallib` (Apple) or optimized SPIR-V (Vulkan) for
//!   all built-in framework runtime shaders (including Liquid Glass).
//! - On web (`wasm32`): pre-folded, compacted WGSL for specialized Liquid Glass
//!   presets so WebGPU compilers parse and optimize far less code.
//!
//! Writes `OUT_DIR/framework_fixed_shaders.rs`:
//! - On native targets: `.metallib` (Apple) or optimized SPIR-V (Vulkan) for
//!   Cranpose's built-in fixed core modules and override-specialized stages.

#![allow(
    clippy::disallowed_methods,
    reason = "a build script reads cargo's environment"
)]

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let is_wasm = std::env::var("CARGO_CFG_TARGET_ARCH").is_ok_and(|arch| arch == "wasm32");
    #[cfg(feature = "gl-templates")]
    if is_wasm && let Err(error) = templates::write() {
        println!("cargo::error={error}");
    }
    let mut bundle =
        cranpose_shader_precompile::RuntimeShaderBundle::new("framework_runtime_shaders");
    if is_wasm {
        bundle = bundle.with_target(cranpose_shader_precompile::PrecompileTarget::WebWgsl);
        bundle.add_framework_webgpu_folded_shaders();
    } else {
        bundle.add_framework_runtime_shaders();
    }
    if let Err(error) = bundle.build() {
        println!("cargo::error=precompile framework runtime shaders failed: {error}");
    }
    let mut fixed_bundle =
        cranpose_shader_precompile::ShaderModuleBundle::new("framework_fixed_shaders");
    if !is_wasm {
        fixed_bundle.add_framework_fixed_core_shaders();
    }
    if let Err(error) = fixed_bundle.build() {
        println!("cargo::error=precompile framework fixed shaders failed: {error}");
    }
}

#[cfg(feature = "gl-templates")]
mod templates {
    use cranpose_ui_graphics::framework_shaders::{MODULES, RUNTIME_MODULES};

    pub(super) fn write() -> Result<(), String> {
        let out = std::env::var_os("OUT_DIR").ok_or("OUT_DIR unset")?;
        let modules = MODULES
            .into_iter()
            .chain(RUNTIME_MODULES)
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
