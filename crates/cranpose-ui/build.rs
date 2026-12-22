//! Writes build-time WebGL GLSL templates for UI modifier shaders on `wasm32`.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    #[cfg(feature = "gl-templates")]
    {
        use cranpose_ui_graphics as ui;

        if let Err(error) = cranpose_gl_templates::write_wasm_graphics_templates(
            "ui_gl_templates.rs",
            &[
                ("GRADIENT_BLUR", ui::GRADIENT_BLUR_WGSL),
                ("GRADIENT_CUT_MASK", ui::GRADIENT_CUT_MASK_WGSL),
                ("ROUNDED_ALPHA_MASK", ui::ROUNDED_ALPHA_MASK_WGSL),
                ("GRADIENT_FADE_DST_OUT", ui::GRADIENT_FADE_DST_OUT_WGSL),
            ],
        ) {
            println!("cargo::error={error}");
        }
    }
}
