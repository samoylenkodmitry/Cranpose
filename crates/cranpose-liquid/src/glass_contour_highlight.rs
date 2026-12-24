/// Reflection of opposing lights across a narrow band around the surface contour.
/// The reflected environment is brightest along the light axis and darkest between the lights.
/// Nonfinite fields or nonpositive height or spread disable this treatment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassContourHighlight {
    /// Width of the reflecting band in dp.
    pub height_dp: f32,
    /// Signed distance of the band's outer edge; negative values extend outside the surface.
    pub offset_dp: f32,
    /// Reflected-light opacity, clamped to zero through one.
    pub amount: f32,
    /// Share of the amount that follows the light, zero through one. At zero the
    /// band keeps its opacity around the whole surface. At one it shows only
    /// where the light falls.
    pub light_share: f32,
    /// Additive brightness of the reflected environment, which is gray. A glass
    /// with a transmission tint reflects it in its tint.
    pub color_bias: f32,
    /// Direction of the first light in screen-space radians; the second is opposite.
    pub angle_radians: f32,
    /// Angular extent of each light in radians.
    pub spread_radians: f32,
}

impl GlassContourHighlight {
    pub(crate) fn bits(self) -> [u32; 7] {
        let Self {
            height_dp,
            offset_dp,
            amount,
            light_share,
            color_bias,
            angle_radians,
            spread_radians,
        } = self;
        [
            height_dp,
            offset_dp,
            amount,
            light_share,
            color_bias,
            angle_radians,
            spread_radians,
        ]
        .map(f32::to_bits)
    }

    // The band `progress` of the way from this one to `other`.
    pub(crate) fn toward(self, other: Self, progress: f32) -> Self {
        let mix = |from: f32, to: f32| from + (to - from) * progress;
        Self {
            height_dp: mix(self.height_dp, other.height_dp),
            offset_dp: mix(self.offset_dp, other.offset_dp),
            amount: mix(self.amount, other.amount),
            light_share: mix(self.light_share, other.light_share),
            color_bias: mix(self.color_bias, other.color_bias),
            angle_radians: mix(self.angle_radians, other.angle_radians),
            spread_radians: mix(self.spread_radians, other.spread_radians),
        }
    }

    pub(crate) fn uniforms(self) -> Option<[f32; 6]> {
        let values = [
            self.height_dp,
            self.offset_dp,
            self.amount,
            self.color_bias,
            self.angle_radians,
            self.spread_radians,
        ];
        (values.iter().all(|value| value.is_finite())
            && self.light_share.is_finite()
            && self.height_dp > 0.0
            && self.spread_radians > 0.0)
            .then_some(values)
    }
}
