use cranpose_ui_graphics::RuntimeShader;

use crate::material::GlassDynamics;

pub(crate) struct PaddingInput<'a> {
    pub(crate) dynamics: &'a GlassDynamics,
    pub(crate) projection: (f32, f32),
    pub(crate) refraction: (f32, f32, f32),
    pub(crate) fold_depth: f32,
    pub(crate) optical_zoom: f32,
    pub(crate) extra_pad: f32,
}

pub(crate) fn apply(shader: &mut RuntimeShader, input: &PaddingInput<'_>) {
    let (refraction_mode, refraction_reach, spectrum_reach) = input.refraction;
    let inward = (0.5..1.5).contains(&refraction_mode)
        && input.dynamics.morph.is_none()
        && input.projection == (1.0, 1.0)
        && input.fold_depth <= 0.0
        && input.optical_zoom <= 1.0;
    let outward_refraction = if inward {
        0.0
    } else if refraction_mode > 2.5 {
        refraction_reach + spectrum_reach
    } else if refraction_mode >= 1.5 {
        refraction_reach * (26.5 / 9.0) + spectrum_reach
    } else {
        refraction_reach
    };
    shader.set_inward_input_padding(if inward { refraction_reach } else { 0.0 });
    let scale = input.projection.0.max(input.projection.1).max(1.0);
    shader.set_input_padding((2.0 + outward_refraction + input.extra_pad) * scale);
}
