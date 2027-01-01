//! The waves on the outline of a glass.

use std::f32::consts::TAU;

use cranpose_ui_graphics::{
    GLASS_DROP_SEED_UNIFORM, GLASS_DROP_UNIFORM, GLASS_RIPPLE_PHASE_UNIFORM, GLASS_RIPPLE_UNIFORM,
    GLASS_SLOSH_UNIFORMS, RuntimeShader,
};

/// The water that runs inside a drop which something moves. The side that it runs to swells and
/// the one that it leaves draws in, so the drop keeps its volume. Still water has zeros.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GlassSlosh {
    /// How far the water ran from the middle along x and y. One is as far as it goes.
    pub offset: (f32, f32),
    /// How fast it runs, in the same measure.
    pub speed: (f32, f32),
}

/// Waves that run along the outline of a glass, as on the rim of a drop of water. The rim, the lens
/// and the shadow follow them. The waves take from the glass, so it stays within its shape. A
/// finger on the glass sends rings through its outline. Only water that runs swells past the shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassRipple {
    /// The distance in dp between a crest and a trough, a sixth of the thinner half of the glass at
    /// most and a third of a drop. Zero, a negative or a nonfinite value gives a still outline.
    pub height_dp: f32,
    /// The length of a wave in dp.
    pub length_dp: f32,
    /// The place of the waves, in radians. A whole turn brings every wave back.
    pub phase: f32,
    /// How much the glass takes the shape of a drop, from zero to one. The round ends of a drop
    /// grow long, and it draws in between them, on each side at another place.
    pub drop: f32,
    /// What sets the outline of this drop apart, from zero to one. Two drops with one seed and one
    /// size look the same.
    pub seed: f32,
    /// The water that runs inside a drop. A glass that is no drop has none.
    pub slosh: GlassSlosh,
}

impl GlassRipple {
    pub(crate) fn set_uniforms(self, shader: &mut RuntimeShader) {
        let valid = self.height_dp > 0.0
            && self.length_dp > 0.0
            && self.values().into_iter().all(f32::is_finite);
        if valid {
            shader.set_float2(GLASS_RIPPLE_UNIFORM, self.height_dp, TAU / self.length_dp);
            shader.set_float(GLASS_RIPPLE_PHASE_UNIFORM, self.phase);
            shader.set_float(GLASS_DROP_UNIFORM, self.drop.clamp(0.0, 1.0));
            shader.set_float(GLASS_DROP_SEED_UNIFORM, self.seed);
            let GlassSlosh { offset, speed } = self.slosh;
            let values = [offset.0, offset.1, speed.0, speed.1];
            for (slot, value) in GLASS_SLOSH_UNIFORMS.into_iter().zip(values) {
                shader.set_float(slot, value);
            }
        }
    }

    /// How far water that runs may push the outline past the shape, in dp.
    pub(crate) fn reach(self) -> f32 {
        let reach = self.height_dp * self.drop.clamp(0.0, 1.0);
        if reach.is_finite() {
            reach.max(0.0)
        } else {
            0.0
        }
    }

    pub(crate) fn to_bits(self) -> [u32; 9] {
        self.values().map(f32::to_bits)
    }

    fn values(self) -> [f32; 9] {
        [
            self.height_dp,
            self.length_dp,
            self.phase,
            self.drop,
            self.seed,
            self.slosh.offset.0,
            self.slosh.offset.1,
            self.slosh.speed.0,
            self.slosh.speed.1,
        ]
    }
}
