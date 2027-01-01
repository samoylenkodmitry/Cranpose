use cranpose_ui_graphics::RuntimeShader;

use crate::{glass_morph::GlassMorph, glass_ripple::GlassRipple, material::GlassDynamics};

// What decides how far a glass reads and draws past its rect, in dp.
pub(crate) struct PaddingInput<'a> {
    pub(crate) dynamics: &'a GlassDynamics,
    pub(crate) projection: (f32, f32),
    // The mode of the bend, its reach and the reach of its colours.
    pub(crate) refraction: (f32, f32, f32),
    pub(crate) fold_depth: f32,
    pub(crate) optical_zoom: f32,
    pub(crate) blur_reach: f32,
    pub(crate) shadow_reach: f32,
    pub(crate) is_drop: bool,
}

impl PaddingInput<'_> {
    pub(crate) fn apply(&self, shader: &mut RuntimeShader) {
        let morph_reach = self
            .dynamics
            .morph
            .as_ref()
            .map_or(0.0, GlassMorph::field_reach);
        let water_reach = self.dynamics.ripple.map_or(0.0, GlassRipple::reach);
        let (refraction_mode, refraction_reach, spectrum_reach) = self.refraction;
        let inward = (0.5..1.5).contains(&refraction_mode)
            && !self.is_drop
            && self.dynamics.morph.is_none()
            && self.projection == (1.0, 1.0)
            && self.fold_depth <= 0.0
            && self.optical_zoom <= 1.0;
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
        let scale = self.projection.0.max(self.projection.1).max(1.0);
        // A drop bends what lies under it inwards, so it reads no more than it covers.
        let bent = if self.is_drop {
            0.0
        } else {
            outward_refraction + morph_reach + water_reach + self.blur_reach
        };
        shader.set_input_padding((2.0 + bent) * scale);
        if water_reach > 0.0 {
            shader.set_output_padding(self.shadow_reach + water_reach);
        }
        if self.dynamics.morph.is_none() {
            // Glass beside this one need not see its shadow or the crest of its waves.
            shader.set_output_fringe(shader.output_padding());
        }
    }
}
