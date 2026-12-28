/// Backdrop-dependent reflections from opposing lights, with a sharp rim and a softer inward lobe.
/// Invalid dimensions or nonfinite fields disable the reflection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassSpecularHighlight {
    /// Width of the sharp reflection in dp.
    pub height_dp: f32,
    /// Direction of the first light in screen-space radians; the second is opposite.
    pub angle_radians: f32,
    /// Angular extent of each sharp reflection, in radians.
    pub spread_radians: f32,
    /// Exponent of the angular response; must be positive.
    pub curvature: f32,
    /// Opacity of the diffuse reflection, clamped to zero through one.
    pub diffuse_amount: f32,
    /// Inward extent of the diffuse reflection, in dp.
    pub diffuse_height_dp: f32,
    /// Angular extent of each diffuse reflection, in radians.
    pub diffuse_spread_radians: f32,
    /// Gain applied to the transmitted surface's chroma in the reflected color.
    pub saturation: f32,
    /// Gain applied to the transmitted surface's luminance in the reflected color.
    pub luma_gain: f32,
    /// Additive brightness of the reflected color.
    pub color_bias: f32,
}

impl GlassSpecularHighlight {
    pub(crate) fn uniforms(self) -> Option<[f32; 10]> {
        let values = [
            self.height_dp,
            self.angle_radians,
            self.spread_radians,
            self.curvature,
            self.diffuse_amount,
            self.diffuse_height_dp,
            self.diffuse_spread_radians,
            self.saturation,
            self.luma_gain,
            self.color_bias,
        ];
        (values.iter().all(|value| value.is_finite())
            && self.height_dp > 0.0
            && self.spread_radians > 0.0
            && self.curvature > 0.0
            && self.diffuse_height_dp > 0.0
            && self.diffuse_spread_radians > 0.0)
            .then_some(values)
    }
}

/// Opposing edge lights whose color responds to the backdrop.
/// Nonfinite fields or nonpositive height or curvature disable this treatment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassKeyFill {
    /// Inward extent of the highlight, in dp.
    pub height_dp: f32,
    /// Linear reduction in brightness across the highlight's inward extent.
    pub curvature: f32,
    /// Direction of the first light in screen-space radians; the second is opposite.
    pub angle_radians: f32,
    /// Gain applied to the backdrop's chroma in the reflected color.
    pub saturation: f32,
    /// Gain applied to the backdrop's luminance in the reflected color.
    pub luma_gain: f32,
    /// Additive contribution to each reflected color channel.
    pub offset: f32,
    /// Whether the highlight width follows the surface transform or stays fixed on screen.
    pub scale_with_surface: bool,
}

impl GlassKeyFill {
    pub(crate) fn uniforms(self) -> Option<[f32; 7]> {
        let values = [
            self.height_dp,
            self.curvature,
            self.angle_radians,
            self.saturation,
            self.luma_gain,
            self.offset,
            f32::from(self.scale_with_surface),
        ];
        (values.iter().all(|value| value.is_finite())
            && self.height_dp > 0.0
            && self.curvature > 0.0)
            .then_some(values)
    }
}
