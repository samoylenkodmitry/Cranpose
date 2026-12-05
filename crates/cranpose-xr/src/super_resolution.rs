//! Single-pass contrast-adaptive upscaling and sharpening for streamed VR scenes.
//!
//! A streamed headset picture can be encoded below the headset's native eye resolution to stay
//! within the host encoder's frame budget, then upscaled and sharpened into the full eye swapchain
//! in one GPU fragment pass on the headset. The pass samples a 5-tap bilinear cross, gates out
//! flat noise below the compression floor, boosts edge contrast proportionally to
//! [`SuperResolution::sharpness`], and clamps each channel to the local neighbor range so
//! high-contrast edges tighten smoothly without staircasing, ringing, or halos.

/// Default edge sharpening strength for [`SuperResolution::new`].
pub const DEFAULT_SHARPNESS: f32 = 0.75;

// Maximum accepted sharpness; higher values only clip against the anti-ringing bounds.
const MAX_SHARPNESS: f32 = 2.0;

// Contrast below which pixels are treated as flat so compression noise is never amplified.
#[cfg(test)]
const NOISE_FLOOR: f32 = 4.0 / 255.0;

/// Single-pass upscaling and contrast-adaptive sharpening applied to a
/// [`StreamedView`](crate::StreamedView) on the headset GPU.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SuperResolution {
    /// Target eye image size in pixels submitted to the OpenXR compositor. Must be non-zero.
    pub output_size: (u32, u32),
    /// Edge sharpening strength in `[0.0, 2.0]`. `0.0` performs plain bilinear upscaling without
    /// sharpening; [`DEFAULT_SHARPNESS`] is a balanced default.
    pub sharpness: f32,
}

impl SuperResolution {
    /// Creates a super-resolution configuration targeting `output_size` pixels with
    /// [`DEFAULT_SHARPNESS`].
    pub const fn new(output_size: (u32, u32)) -> Self {
        Self {
            output_size,
            sharpness: DEFAULT_SHARPNESS,
        }
    }

    /// Returns a copy with `sharpness` set to the given strength in `[0.0, 2.0]`.
    pub const fn with_sharpness(mut self, sharpness: f32) -> Self {
        self.sharpness = sharpness;
        self
    }

    #[cfg_attr(
        all(target_arch = "wasm32", not(test)),
        expect(
            dead_code,
            reason = "a web page has no decoder, so no flat scene validates streamed views"
        )
    )]
    // Validates target dimensions and sharpness before the compositor creates swapchains for it.
    pub(crate) fn checked(self) -> Result<Self, &'static str> {
        if self.output_size.0 == 0 || self.output_size.1 == 0 {
            return Err("super resolution output size has a zero dimension");
        }
        if !self.sharpness.is_finite() || !(0.0..=MAX_SHARPNESS).contains(&self.sharpness) {
            return Err("super resolution sharpness must lie in 0.0..=2.0");
        }
        Ok(self)
    }
}

// Smooth Hermite interpolation matching GLSL `smoothstep(edge0, edge1, x)`.
#[cfg(test)]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// Reference CPU evaluation matching the GLSL `sgsr_sample` shader in `openxr/external_texture.rs`:
// given bilinear center sample `center`, its four 1-texel cardinal neighbors `[top, left, right, bottom]`,
// and `sharpness`, returns the contrast-adapted sRGB color.
#[cfg(test)]
pub(crate) fn sharpen_pixel(
    center: [f32; 3],
    neighbors: [[f32; 3]; 4],
    sharpness: f32,
) -> [f32; 3] {
    let [b, d, f, h] = neighbors;
    let mut mn = [0.0f32; 3];
    let mut mx = [0.0f32; 3];
    let mut max_contrast = 0.0f32;
    for i in 0..3 {
        mn[i] = center[i].min(b[i].min(d[i]).min(f[i].min(h[i])));
        mx[i] = center[i].max(b[i].max(d[i]).max(f[i].max(h[i])));
        max_contrast = max_contrast.max(mx[i] - mn[i]);
    }
    let gate = smoothstep(NOISE_FLOOR, NOISE_FLOOR * 3.0, max_contrast);
    let adapt = 1.0 - 0.35 * max_contrast;
    let gain = 0.65 * sharpness.clamp(0.0, MAX_SHARPNESS) * gate * adapt;
    let mut out = [0.0f32; 3];
    for i in 0..3 {
        let avg = 0.25 * (b[i] + d[i] + f[i] + h[i]);
        out[i] = (center[i] + (center[i] - avg) * gain).clamp(mn[i], mx[i]);
    }
    out
}

#[cfg(test)]
#[path = "tests/super_resolution_tests.rs"]
mod tests;
