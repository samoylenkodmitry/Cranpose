//! The waves on the outline of a glass.

use std::f32::consts::TAU;

use cranpose_ui_graphics::{GLASS_RIPPLE_PHASE_UNIFORM, GLASS_RIPPLE_UNIFORM, RuntimeShader};

/// Waves that run along the outline of a glass, as on the rim of a drop of water. The rim, the lens
/// and the shadow follow them. The waves take from the glass, so it stays within its shape. A
/// finger on the glass sends rings through its outline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassRipple {
    /// The distance in dp between a crest and a trough, a sixth of the thinner half of the glass at
    /// most. Zero, a negative or a nonfinite value gives a still outline.
    pub height_dp: f32,
    /// The length of a wave in dp.
    pub length_dp: f32,
    /// The place of the waves, in radians. A whole turn brings every wave back.
    pub phase: f32,
}

impl GlassRipple {
    pub(crate) fn set_uniforms(self, shader: &mut RuntimeShader) {
        let valid = self.height_dp > 0.0
            && self.length_dp > 0.0
            && [self.height_dp, self.length_dp, self.phase]
                .into_iter()
                .all(f32::is_finite);
        if valid {
            shader.set_float2(GLASS_RIPPLE_UNIFORM, self.height_dp, TAU / self.length_dp);
            shader.set_float(GLASS_RIPPLE_PHASE_UNIFORM, self.phase);
        }
    }

    pub(crate) fn to_bits(self) -> [u32; 3] {
        [self.height_dp, self.length_dp, self.phase].map(f32::to_bits)
    }
}
