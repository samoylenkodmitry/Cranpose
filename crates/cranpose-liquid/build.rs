//! Writes build-time WebGL GLSL templates for Liquid widget shaders on `wasm32`
//! when `gl-templates` is active.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    #[cfg(feature = "gl-templates")]
    {
        use cranpose_ui_graphics as ui;

        if let Err(error) = cranpose_gl_templates::write_wasm_graphics_templates(
            "liquid_gl_templates.rs",
            &[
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
    }
}
