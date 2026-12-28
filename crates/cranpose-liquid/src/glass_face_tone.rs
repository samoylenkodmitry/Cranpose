/// A fixed luminance transfer with an independent chroma gain.
/// Luminance `y` becomes `black + (white - black) * y - (1 - max_luminance) * y²`;
/// chroma is scaled by `saturation` and the combined RGB is clamped to zero–one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassFaceTone {
    /// Black input's output, from zero to one.
    pub black: f32,
    /// White endpoint before quadratic highlight compression; greater than black.
    pub white: f32,
    /// Chroma gain independent of the luminance transfer; finite and nonnegative.
    pub saturation: f32,
    /// Highlight compression endpoint, from zero to one. One disables compression.
    pub max_luminance: f32,
}

impl GlassFaceTone {
    pub(crate) fn uniforms(self) -> Option<[f32; 5]> {
        let values = [
            self.black,
            self.white,
            self.saturation,
            self.max_luminance,
            1.0,
        ];
        (values.iter().all(|value| value.is_finite())
            && (0.0..=1.0).contains(&self.black)
            && self.white > self.black
            && self.saturation >= 0.0
            && (0.0..=1.0).contains(&self.max_luminance))
        .then_some(values)
    }
}
