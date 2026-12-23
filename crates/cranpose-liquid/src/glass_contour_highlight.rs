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
    /// Additive brightness of the reflected environment.
    pub color_bias: f32,
    /// Direction of the first light in screen-space radians; the second is opposite.
    pub angle_radians: f32,
    /// Angular extent of each light in radians.
    pub spread_radians: f32,
}

impl GlassContourHighlight {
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
            && self.height_dp > 0.0
            && self.spread_radians > 0.0)
            .then_some(values)
    }
}
