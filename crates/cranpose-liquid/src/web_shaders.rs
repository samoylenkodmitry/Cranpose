// The runtime shaders of the Liquid widgets, each with the GLSL templates that
// the build wrote for a WebGL page.

use cranpose_ui_graphics::{FrameworkShader, RuntimeShader, runtime_shader_registry::LIQUID_GLASS};

#[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
mod gl_templates {
    #![allow(
        dead_code,
        reason = "each shader static is linked only if its widget is used"
    )]
    include!(concat!(env!("OUT_DIR"), "/liquid_gl_templates.rs"));
}

macro_rules! widget_shaders {
    ($($name:ident = $wgsl:ident;)+) => {$(
        pub(crate) static $name: FrameworkShader = FrameworkShader::new(
            stringify!($name),
            cranpose_ui_graphics::$wgsl,
            {
                #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
                {
                    gl_templates::$name
                }
                #[cfg(not(all(target_arch = "wasm32", feature = "gl-templates")))]
                {
                    &[]
                }
            },
        );
    )+};
}

widget_shaders! {
    LIQUID_VIBRANCY = LIQUID_VIBRANCY_WGSL;
    LIQUID_TAB_LIGHTING = LIQUID_TAB_LIGHTING_WGSL;
    LIQUID_CONTROL_CONTENT = LIQUID_CONTROL_CONTENT_WGSL;
    LIQUID_FLOATING_LIGHTING = LIQUID_FLOATING_LIGHTING_WGSL;
}

pub(crate) fn cached_liquid_glass_shader(init: fn(&mut RuntimeShader)) -> RuntimeShader {
    static SHADER: std::sync::OnceLock<RuntimeShader> = std::sync::OnceLock::new();
    SHADER
        .get_or_init(|| {
            let mut shader = RuntimeShader::of_framework(&LIQUID_GLASS);
            init(&mut shader);
            shader
        })
        .clone()
}
