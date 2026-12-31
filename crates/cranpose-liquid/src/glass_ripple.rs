//! The waves on the outline of a glass.

use std::f32::consts::TAU;

use cranpose_ui_graphics::{
    GLASS_DROP_UNIFORM, GLASS_RIPPLE_PHASE_UNIFORM, GLASS_RIPPLE_UNIFORM, RuntimeShader,
};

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
    /// How much the glass takes the shape of a drop, from zero to one. The round ends of a drop
    /// grow long, and it draws in between them.
    pub drop: f32,
}

impl GlassRipple {
    pub(crate) fn set_uniforms(self, shader: &mut RuntimeShader) {
        let valid = self.height_dp > 0.0
            && self.length_dp > 0.0
            && [self.height_dp, self.length_dp, self.phase, self.drop]
                .into_iter()
                .all(f32::is_finite);
        if valid {
            shader.set_float2(GLASS_RIPPLE_UNIFORM, self.height_dp, TAU / self.length_dp);
            shader.set_float(GLASS_RIPPLE_PHASE_UNIFORM, self.phase);
            shader.set_float(GLASS_DROP_UNIFORM, self.drop.clamp(0.0, 1.0));
        }
    }

    pub(crate) fn to_bits(self) -> [u32; 4] {
        [self.height_dp, self.length_dp, self.phase, self.drop].map(f32::to_bits)
    }
}
