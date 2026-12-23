// Built-in Cranpose framework RuntimeShader sources and their canonical
// specialized override variants (including Liquid Glass).

use cranpose_ui_graphics::{
    FxHashSet, GLASS_ACTIVITY_UNIFORM, GLASS_ADAPTIVE_FROST_UNIFORM, GLASS_BLUR_RADIUS_UNIFORM,
    GLASS_DISPERSION_UNIFORM, GLASS_PANE_BLEND_UNIFORM, GLASS_PANE_STILL_UNIFORM,
    GLASS_RIM_STYLE_UNIFORM, GLASS_TAIL_UNIFORM, GRADIENT_BLUR_WGSL, GRADIENT_CUT_MASK_WGSL,
    GRADIENT_FADE_DST_OUT_WGSL, LIQUID_CONTROL_CONTENT_WGSL, LIQUID_FLOATING_LIGHTING_WGSL,
    LIQUID_GLASS_WGSL, LIQUID_TAB_LIGHTING_WGSL, LIQUID_VIBRANCY_WGSL, ROUNDED_ALPHA_MASK_WGSL,
    RuntimeShader, framework_shaders::GPU_TEXT_BRUSH_EFFECT_WGSL, runtime_shader_source_hash,
    specialize_liquid_glass_with_folds,
};

use crate::{RuntimeShaderBundle, analyze::canonicalize_overrides};

fn push_unique(
    bundle: &mut RuntimeShaderBundle,
    seen: &mut FxHashSet<(u64, u64)>,
    name: &str,
    wgsl: &str,
    constants: &[(&str, f64)],
) {
    let source_hash = runtime_shader_source_hash(wgsl);
    let (_, overrides_hash) = canonicalize_overrides(constants);
    if seen.insert((source_hash, overrides_hash)) {
        bundle.add_specialized(name, wgsl, constants);
    }
}

fn push_glass_preset(
    bundle: &mut RuntimeShaderBundle,
    seen: &mut FxHashSet<(u64, u64)>,
    name: &str,
    folds: bool,
    configure: impl FnOnce(&mut RuntimeShader),
) {
    let mut shader = RuntimeShader::new(LIQUID_GLASS_WGSL);
    shader.set_float(GLASS_ACTIVITY_UNIFORM, 1.0);
    configure(&mut shader);
    specialize_liquid_glass_with_folds(&mut shader, folds);
    push_unique(bundle, seen, name, LIQUID_GLASS_WGSL, shader.overrides());
}

fn add_folded_liquid_glass_presets(
    bundle: &mut RuntimeShaderBundle,
    seen: &mut FxHashSet<(u64, u64)>,
) {
    // Core folded Liquid Glass presets (Android/mobile-web default and >= 1080p draws):
    push_glass_preset(bundle, seen, "liquid_glass_default_folded", true, |_| {});
    push_glass_preset(
        bundle,
        seen,
        "liquid_glass_blurred_folded",
        true,
        |shader| {
            shader.set_float(GLASS_BLUR_RADIUS_UNIFORM, 1.5);
        },
    );
    push_glass_preset(
        bundle,
        seen,
        "liquid_glass_regular_folded",
        true,
        |shader| {
            shader.set_float(GLASS_ADAPTIVE_FROST_UNIFORM, 0.65);
            shader.set_float(GLASS_PANE_BLEND_UNIFORM, 8.0);
        },
    );
    push_glass_preset(bundle, seen, "liquid_glass_lens_folded", true, |shader| {
        shader.set_float(GLASS_DISPERSION_UNIFORM, 0.3);
        shader.set_float(GLASS_RIM_STYLE_UNIFORM, 1.0);
        shader.set_float(GLASS_PANE_BLEND_UNIFORM, 8.0);
    });
    push_glass_preset(
        bundle,
        seen,
        "liquid_glass_content_mask_folded",
        true,
        |shader| {
            shader.set_float(112, 1.0);
        },
    );
}

fn add_liquid_glass_presets(bundle: &mut RuntimeShaderBundle, seen: &mut FxHashSet<(u64, u64)>) {
    // Unspecialized general Liquid Glass fallback (`overrides_hash == 0`).
    push_unique(bundle, seen, "liquid_glass_general", LIQUID_GLASS_WGSL, &[]);

    // Shared non-folded Liquid Glass pipeline (default on iOS, macOS, Desktop):
    // covers virtually all standard glass surfaces without a popover
    // tail or the still pane of a panel.
    push_glass_preset(bundle, seen, "liquid_glass_shared", false, |_| {});
    push_glass_preset(bundle, seen, "liquid_glass_popover", false, |shader| {
        shader.set_float(GLASS_TAIL_UNIFORM, 12.0);
    });
    push_glass_preset(bundle, seen, "liquid_glass_panel", false, |shader| {
        shader.set_float(GLASS_PANE_STILL_UNIFORM, 1.0);
    });

    add_folded_liquid_glass_presets(bundle, seen);
}

pub(crate) fn add_framework_webgpu_folded_shaders(bundle: &mut RuntimeShaderBundle) {
    let mut seen = FxHashSet::default();
    add_folded_liquid_glass_presets(bundle, &mut seen);
}

pub(crate) fn add_framework_runtime_shaders(bundle: &mut RuntimeShaderBundle) {
    let mut seen = FxHashSet::default();

    for (name, wgsl) in [
        ("gradient_blur", GRADIENT_BLUR_WGSL),
        ("gradient_cut_mask", GRADIENT_CUT_MASK_WGSL),
        ("rounded_alpha_mask", ROUNDED_ALPHA_MASK_WGSL),
        ("gradient_fade_dst_out", GRADIENT_FADE_DST_OUT_WGSL),
        ("liquid_tab_lighting", LIQUID_TAB_LIGHTING_WGSL),
        ("liquid_floating_lighting", LIQUID_FLOATING_LIGHTING_WGSL),
        ("gpu_text_brush_effect", GPU_TEXT_BRUSH_EFFECT_WGSL),
    ] {
        push_unique(bundle, &mut seen, name, wgsl, &[]);
    }

    for (name, wgsl, constants) in [
        (
            "gradient_blur_dim",
            GRADIENT_BLUR_WGSL,
            &[("HAS_DIM", 1.0)][..],
        ),
        (
            "gradient_blur_sharp_and_wide",
            GRADIENT_BLUR_WGSL,
            &[("SHARP_AND_WIDE", 1.0)][..],
        ),
        ("liquid_vibrancy_default", LIQUID_VIBRANCY_WGSL, &[][..]),
        (
            "liquid_vibrancy_ink",
            LIQUID_VIBRANCY_WGSL,
            &[("VIBRANCY_MASK", 0.0)][..],
        ),
        (
            "liquid_vibrancy_mask",
            LIQUID_VIBRANCY_WGSL,
            &[("VIBRANCY_MASK", 1.0)][..],
        ),
        (
            "liquid_control_content_default",
            LIQUID_CONTROL_CONTENT_WGSL,
            &[][..],
        ),
        (
            "liquid_control_content_body",
            LIQUID_CONTROL_CONTENT_WGSL,
            &[("CONTROL_FOREGROUND", 0.0)][..],
        ),
        (
            "liquid_control_content_foreground",
            LIQUID_CONTROL_CONTENT_WGSL,
            &[("CONTROL_FOREGROUND", 1.0)][..],
        ),
    ] {
        push_unique(bundle, &mut seen, name, wgsl, constants);
    }

    add_liquid_glass_presets(bundle, &mut seen);
}
