//! Writes build-time WebGL GLSL templates and WebGPU pre-folded Liquid Glass
//! variants on `wasm32` when `gl-templates` is active.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    #[cfg(feature = "gl-templates")]
    {
        use cranpose_shader_precompile::{PrecompileTarget, RuntimeShaderBundle};
        use cranpose_ui_graphics as ui;

        if let Err(error) = cranpose_gl_templates::write_wasm_graphics_templates(
            "liquid_gl_templates.rs",
            &[
                ("LIQUID_GLASS", ui::LIQUID_GLASS_WGSL),
                ("LIQUID_VIBRANCY", ui::LIQUID_VIBRANCY_WGSL),
                ("LIQUID_TAB_LIGHTING", ui::LIQUID_TAB_LIGHTING_WGSL),
                ("LIQUID_CONTROL_CONTENT", ui::LIQUID_CONTROL_CONTENT_WGSL),
                (
                    "LIQUID_FLOATING_LIGHTING",
                    ui::LIQUID_FLOATING_LIGHTING_WGSL,
                ),
            ],
        ) {
            println!("cargo::error={error}");
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "build script checks cargo target arch"
        )]
        if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("wasm32") {
            let mut bundle = RuntimeShaderBundle::new("liquid_webgpu_folded")
                .with_target(PrecompileTarget::WebWgsl);
            bundle.add_framework_webgpu_folded_shaders();
            if let Err(error) = bundle.build() {
                println!("cargo::error=precompile liquid_webgpu_folded failed: {error}");
            }
        }
    }
}
