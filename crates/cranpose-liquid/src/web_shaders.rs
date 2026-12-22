// Per-shader registration of Liquid runtime shader sources and web build-time
// GLSL/WebGPU accelerators on first use.

#[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
mod gl_templates {
    #![allow(
        dead_code,
        reason = "each shader static is linked only if its widget is used"
    )]
    include!(concat!(env!("OUT_DIR"), "/liquid_gl_templates.rs"));
}

#[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
mod webgpu_folded {
    #![allow(
        dead_code,
        reason = "linked only when Liquid Glass materials are constructed"
    )]
    include!(concat!(env!("OUT_DIR"), "/liquid_webgpu_folded.rs"));
}

#[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
#[inline]
fn register_shader_template(
    name: &'static str,
    (hash, len): (u64, usize),
    templates: &'static [cranpose_ui_graphics::RuntimeGlslTemplate],
) {
    cranpose_ui_graphics::register_web_gpu_shader(|| {
        cranpose_ui_graphics::register_runtime_gl_templates(name, hash, len, templates);
    });
}

pub(crate) fn register_liquid_glass() {
    #[cfg(target_arch = "wasm32")]
    cranpose_ui_graphics::register_runtime_shader_source(cranpose_ui_graphics::LIQUID_GLASS_WGSL);
    #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
    cranpose_ui_graphics::register_web_gpu_shader(|| {
        let (hash, len) = cranpose_ui_graphics::framework_shaders::LIQUID_GLASS_IDENTITY;
        cranpose_ui_graphics::register_runtime_gl_templates(
            "LIQUID_GLASS",
            hash,
            len,
            gl_templates::LIQUID_GLASS,
        );
        cranpose_ui_graphics::register_runtime_precompiled_provider(
            webgpu_folded::precompiled_variant,
        );
    });
}

pub(crate) fn register_liquid_vibrancy() {
    #[cfg(target_arch = "wasm32")]
    cranpose_ui_graphics::register_runtime_shader_source(
        cranpose_ui_graphics::LIQUID_VIBRANCY_WGSL,
    );
    #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
    register_shader_template(
        "LIQUID_VIBRANCY",
        cranpose_ui_graphics::framework_shaders::LIQUID_VIBRANCY_IDENTITY,
        gl_templates::LIQUID_VIBRANCY,
    );
}

pub(crate) fn register_liquid_tab_lighting() {
    #[cfg(target_arch = "wasm32")]
    cranpose_ui_graphics::register_runtime_shader_source(
        cranpose_ui_graphics::LIQUID_TAB_LIGHTING_WGSL,
    );
    #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
    register_shader_template(
        "LIQUID_TAB_LIGHTING",
        cranpose_ui_graphics::framework_shaders::LIQUID_TAB_LIGHTING_IDENTITY,
        gl_templates::LIQUID_TAB_LIGHTING,
    );
}

pub(crate) fn register_liquid_control_content() {
    #[cfg(target_arch = "wasm32")]
    cranpose_ui_graphics::register_runtime_shader_source(
        cranpose_ui_graphics::LIQUID_CONTROL_CONTENT_WGSL,
    );
    #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
    register_shader_template(
        "LIQUID_CONTROL_CONTENT",
        cranpose_ui_graphics::framework_shaders::LIQUID_CONTROL_CONTENT_IDENTITY,
        gl_templates::LIQUID_CONTROL_CONTENT,
    );
}

pub(crate) fn register_liquid_floating_lighting() {
    #[cfg(target_arch = "wasm32")]
    cranpose_ui_graphics::register_runtime_shader_source(
        cranpose_ui_graphics::LIQUID_FLOATING_LIGHTING_WGSL,
    );
    #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
    register_shader_template(
        "LIQUID_FLOATING_LIGHTING",
        cranpose_ui_graphics::framework_shaders::LIQUID_FLOATING_LIGHTING_IDENTITY,
        gl_templates::LIQUID_FLOATING_LIGHTING,
    );
}

pub(crate) fn cached_liquid_glass_shader(
    init: fn(&mut cranpose_ui_graphics::RuntimeShader),
) -> cranpose_ui_graphics::RuntimeShader {
    static SHADER: std::sync::OnceLock<cranpose_ui_graphics::RuntimeShader> =
        std::sync::OnceLock::new();
    SHADER
        .get_or_init(|| {
            register_liquid_glass();
            let mut shader =
                cranpose_ui_graphics::RuntimeShader::new(cranpose_ui_graphics::LIQUID_GLASS_WGSL);
            init(&mut shader);
            shader
        })
        .clone()
}
