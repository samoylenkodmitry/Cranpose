// Per-modifier registration of UI runtime shader WebGL GLSL templates on first use.

#[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
use std::sync::Once;

#[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
mod gl_templates {
    #![allow(
        dead_code,
        reason = "each shader static is linked only if its modifier is used"
    )]
    include!(concat!(env!("OUT_DIR"), "/ui_gl_templates.rs"));
}

#[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
#[inline]
fn register_once(
    once: &Once,
    name: &'static str,
    (hash, len): (u64, usize),
    templates: &'static [cranpose_ui_graphics::RuntimeGlslTemplate],
) {
    cranpose_ui_graphics::register_web_gpu_shader(|| {
        once.call_once(|| {
            cranpose_ui_graphics::register_runtime_gl_templates(name, hash, len, templates);
        });
    });
}

pub(crate) fn register_gradient_blur() {
    #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
    {
        static ONCE: Once = Once::new();
        register_once(
            &ONCE,
            "GRADIENT_BLUR",
            cranpose_ui_graphics::framework_shaders::GRADIENT_BLUR_IDENTITY,
            gl_templates::GRADIENT_BLUR,
        );
    }
}

pub(crate) fn register_gradient_cut_mask() {
    #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
    {
        static ONCE: Once = Once::new();
        register_once(
            &ONCE,
            "GRADIENT_CUT_MASK",
            cranpose_ui_graphics::framework_shaders::GRADIENT_CUT_MASK_IDENTITY,
            gl_templates::GRADIENT_CUT_MASK,
        );
    }
}

pub(crate) fn register_rounded_alpha_mask() {
    #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
    {
        static ONCE: Once = Once::new();
        register_once(
            &ONCE,
            "ROUNDED_ALPHA_MASK",
            cranpose_ui_graphics::framework_shaders::ROUNDED_ALPHA_MASK_IDENTITY,
            gl_templates::ROUNDED_ALPHA_MASK,
        );
    }
}

pub(crate) fn register_gradient_fade_dst_out() {
    #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
    {
        static ONCE: Once = Once::new();
        register_once(
            &ONCE,
            "GRADIENT_FADE_DST_OUT",
            cranpose_ui_graphics::framework_shaders::GRADIENT_FADE_DST_OUT_IDENTITY,
            gl_templates::GRADIENT_FADE_DST_OUT,
        );
    }
}
