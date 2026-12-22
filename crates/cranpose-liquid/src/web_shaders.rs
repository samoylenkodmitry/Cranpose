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

#[cfg(target_arch = "wasm32")]
macro_rules! register_widget_shader_once {
    ($name:literal, $wgsl:expr, $tmpl:ident) => {{
        static REGISTERED: std::sync::Once = std::sync::Once::new();
        REGISTERED.call_once(|| {
            #[cfg(feature = "gl-templates")]
            cranpose_ui_graphics::runtime_shader_registry::register_web_gpu_shader(|| {
                let (hash, len) = const {
                    cranpose_ui_graphics::framework_shaders::runtime_module_identity($name)
                };
                cranpose_ui_graphics::runtime_shader_registry::register_runtime_gl_templates(
                    $name,
                    hash,
                    len,
                    gl_templates::$tmpl,
                );
            });
            cranpose_ui_graphics::runtime_shader_registry::register_runtime_shader_source($wgsl);
        });
    }};
}

pub(crate) fn register_liquid_glass() {
    #[cfg(target_arch = "wasm32")]
    {
        static REGISTERED: std::sync::Once = std::sync::Once::new();
        REGISTERED.call_once(|| {
            // Register pre-folded WebGPU presets before registering the WGSL source so
            // any pending first-screen flush observes both together.
            #[cfg(feature = "gl-templates")]
            cranpose_ui_graphics::runtime_shader_registry::register_web_gpu_shader(|| {
                cranpose_ui_graphics::runtime_shader_registry::register_runtime_precompiled_provider(
                    webgpu_folded::precompiled_variant,
                );
            });
            cranpose_ui_graphics::runtime_shader_registry::register_liquid_glass_shader();
        });
    }
}

pub(crate) fn register_liquid_vibrancy() {
    #[cfg(target_arch = "wasm32")]
    register_widget_shader_once!(
        "LIQUID_VIBRANCY",
        cranpose_ui_graphics::LIQUID_VIBRANCY_WGSL,
        LIQUID_VIBRANCY
    );
}

pub(crate) fn register_liquid_tab_lighting() {
    #[cfg(target_arch = "wasm32")]
    register_widget_shader_once!(
        "LIQUID_TAB_LIGHTING",
        cranpose_ui_graphics::LIQUID_TAB_LIGHTING_WGSL,
        LIQUID_TAB_LIGHTING
    );
}

pub(crate) fn register_liquid_control_content() {
    #[cfg(target_arch = "wasm32")]
    register_widget_shader_once!(
        "LIQUID_CONTROL_CONTENT",
        cranpose_ui_graphics::LIQUID_CONTROL_CONTENT_WGSL,
        LIQUID_CONTROL_CONTENT
    );
}

pub(crate) fn register_liquid_floating_lighting() {
    #[cfg(target_arch = "wasm32")]
    register_widget_shader_once!(
        "LIQUID_FLOATING_LIGHTING",
        cranpose_ui_graphics::LIQUID_FLOATING_LIGHTING_WGSL,
        LIQUID_FLOATING_LIGHTING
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
