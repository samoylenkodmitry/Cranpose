// Built-in Cranpose framework RuntimeShader sources and the variants that the
// framework draws.

use cranpose_ui_graphics::{
    GRADIENT_BLUR_WGSL, GRADIENT_CUT_MASK_WGSL, GRADIENT_FADE_DST_OUT_WGSL,
    LIQUID_CONTROL_CONTENT_WGSL, LIQUID_FLOATING_LIGHTING_WGSL, LIQUID_GLASS_WGSL,
    LIQUID_TAB_LIGHTING_WGSL, LIQUID_VIBRANCY_WGSL, ROUNDED_ALPHA_MASK_WGSL,
    framework_shaders::GPU_TEXT_BRUSH_EFFECT_WGSL,
};

use crate::RuntimeShaderBundle;

pub(crate) fn add_framework_runtime_shaders(bundle: &mut RuntimeShaderBundle) {
    for (name, wgsl) in [
        ("gradient_blur", GRADIENT_BLUR_WGSL),
        ("gradient_cut_mask", GRADIENT_CUT_MASK_WGSL),
        ("rounded_alpha_mask", ROUNDED_ALPHA_MASK_WGSL),
        ("gradient_fade_dst_out", GRADIENT_FADE_DST_OUT_WGSL),
        ("liquid_tab_lighting", LIQUID_TAB_LIGHTING_WGSL),
        ("liquid_floating_lighting", LIQUID_FLOATING_LIGHTING_WGSL),
        ("gpu_text_brush_effect", GPU_TEXT_BRUSH_EFFECT_WGSL),
    ] {
        bundle.add(name, wgsl);
    }

    // Each draw of these sets the constants of its text. The constants of a
    // glass come from its look, which the app chooses.
    for (name, wgsl) in [
        ("liquid_vibrancy_default", LIQUID_VIBRANCY_WGSL),
        (
            "liquid_control_content_default",
            LIQUID_CONTROL_CONTENT_WGSL,
        ),
        ("liquid_glass_general", LIQUID_GLASS_WGSL),
    ] {
        bundle.add_facts(name, wgsl);
    }

    for (name, wgsl, constant) in [
        ("gradient_blur_dim", GRADIENT_BLUR_WGSL, ("HAS_DIM", 1.0)),
        (
            "gradient_blur_sharp_and_wide",
            GRADIENT_BLUR_WGSL,
            ("SHARP_AND_WIDE", 1.0),
        ),
        (
            "liquid_vibrancy_ink",
            LIQUID_VIBRANCY_WGSL,
            ("VIBRANCY_MASK", 0.0),
        ),
        (
            "liquid_vibrancy_mask",
            LIQUID_VIBRANCY_WGSL,
            ("VIBRANCY_MASK", 1.0),
        ),
        (
            "liquid_control_content_body",
            LIQUID_CONTROL_CONTENT_WGSL,
            ("CONTROL_FOREGROUND", 0.0),
        ),
        (
            "liquid_control_content_foreground",
            LIQUID_CONTROL_CONTENT_WGSL,
            ("CONTROL_FOREGROUND", 1.0),
        ),
    ] {
        bundle.add_specialized(name, wgsl, &[constant]);
    }
}
