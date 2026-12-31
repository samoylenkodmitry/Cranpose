//! The second line of light inside the rim of a drop.

use cranpose_ui_graphics::{GLASS_INNER_RIM_GLINT_UNIFORM, GLASS_INNER_RIM_UNIFORM, RuntimeShader};

/// The light that the far wall of a drop returns: a line inside the rim that swells into crescents
/// where it faces the light, and glints where a bright backdrop meets the rim. The line moves with
/// the waves of a [`GlassRipple`](crate::GlassRipple).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassInnerRim {
    /// The distance of the line from the edge in dp. Zero, a negative or a nonfinite value turns
    /// the light off.
    pub depth_dp: f32,
    /// The opacity of the line, from zero to one.
    pub amount: f32,
    /// The side of the glass with the crescents, in screen-space radians. Its mirror image on the
    /// left has them too.
    pub angle_radians: f32,
    /// The gain of the light that a bright backdrop adds to the rim. Zero leaves the glints out.
    pub glint: f32,
}

impl GlassInnerRim {
    pub(crate) fn set_uniforms(self, shader: &mut RuntimeShader) {
        let values = [self.depth_dp, self.amount, self.angle_radians, self.glint];
        if self.depth_dp > 0.0 && values.iter().all(|value| value.is_finite()) {
            shader.set_float2(
                GLASS_INNER_RIM_UNIFORM,
                self.depth_dp,
                self.amount.clamp(0.0, 1.0),
            );
            shader.set_float2(
                GLASS_INNER_RIM_GLINT_UNIFORM,
                self.angle_radians,
                self.glint.max(0.0),
            );
        }
    }
}
