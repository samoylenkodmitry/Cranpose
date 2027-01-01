//! The optics of a drop of water.

use cranpose_ui_graphics::{
    GLASS_LEAN_PLACE_UNIFORM, GLASS_LEAN_UNIFORM, GLASS_LENS_CALM_UNIFORM, GLASS_LENS_FACE_UNIFORM,
    GLASS_LENS_UNIFORM, RuntimeShader,
};

/// Makes a glass a drop of water. Its edge curves away, bends the backdrop inwards, splits its
/// colours and mirrors what lies under the other side. Lamps in the corners leave crescents of
/// light there. The lens takes the place of every other refraction, highlight and contour of the
/// material; the tint, the tone and the shadow stay.
///
/// ```
/// use cranpose_liquid::{Glass, GlassLens};
///
/// let drop = Glass {
///     lens: Some(GlassLens {
///         width_dp: 9.0,
///         thickness_dp: 15.0,
///         bulge: 0.5,
///         shine: 1.0,
///         calm: 0.4,
///     }),
///     ..Glass::clear()
/// };
/// assert!(drop.lens.is_some());
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassLens {
    /// How far the curved edge reaches into the glass in dp. Zero, a negative or a nonfinite value
    /// leaves the lens out.
    pub width_dp: f32,
    /// The way of the light through the glass in dp: a thicker glass bends the backdrop more.
    pub thickness_dp: f32,
    /// The curve of the face. Zero makes it flat, one gives it the bulge of a small drop.
    pub bulge: f32,
    /// The strength of the lamps, one for the light of an evening.
    pub shine: f32,
    /// How much the face dims what is bright behind it, from zero to one, so light words stay
    /// readable over it. What is dark stays as it is.
    pub calm: f32,
}

impl GlassLens {
    pub(crate) fn set_uniforms(self, shader: &mut RuntimeShader) {
        let values = [
            self.width_dp,
            self.thickness_dp,
            self.bulge,
            self.shine,
            self.calm,
        ];
        if self.width_dp > 0.0 && values.iter().all(|value| value.is_finite()) {
            shader.set_float2(
                GLASS_LENS_UNIFORM,
                self.width_dp,
                self.thickness_dp.max(0.0),
            );
            shader.set_float2(
                GLASS_LENS_FACE_UNIFORM,
                self.bulge.max(0.0),
                self.shine.max(0.0),
            );
            shader.set_float(GLASS_LENS_CALM_UNIFORM, self.calm.clamp(0.0, 1.0));
        }
    }
}

/// A finger anywhere in the window. A glass with a [`GlassLens`] near it swells, tilts its face and
/// turns its lamps towards it, also when the finger touches something else.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassLean {
    /// The place of the finger in the window, in dp.
    pub finger: (f32, f32),
    /// How much the glass feels the finger, from zero to one.
    pub strength: f32,
    /// How hard the finger presses, from zero to one.
    pub press: f32,
}

impl GlassLean {
    pub(crate) fn set_uniforms(self, shader: &mut RuntimeShader) {
        let (x, y) = self.finger;
        let values = [x, y, self.strength, self.press];
        if self.strength > 0.0 && values.into_iter().all(f32::is_finite) {
            shader.set_float2(GLASS_LEAN_PLACE_UNIFORM, x, y);
            shader.set_float2(
                GLASS_LEAN_UNIFORM,
                self.strength.min(1.0),
                self.press.clamp(0.0, 1.0),
            );
        }
    }

    pub(crate) fn to_bits(self) -> [u32; 4] {
        let (x, y) = self.finger;
        [x, y, self.strength, self.press].map(f32::to_bits)
    }
}
