//! Single-pass Snapdragon Game Super Resolution (SGSR) upscaling for streamed VR scenes.
//!
//! A streamed headset picture can be encoded below the headset's native eye resolution to stay
//! within the host encoder's frame budget, then reconstructed to the full eye swapchain in one GPU
//! fragment pass on the headset. The pass estimates local edge orientation from a 5-tap
//! neighborhood, applies a directional fast-Lanczos2 kernel aligned with the edge tangent, boosts
//! edge contrast proportionally to [`SuperResolution::sharpness`], and clamps the result to the
//! local luminance range so high-contrast text never rings or halos.

/// Default edge sharpening strength for [`SuperResolution::new`].
pub const DEFAULT_SHARPNESS: f32 = 0.75;

// Maximum accepted sharpness; higher values only clip against the anti-ringing bounds.
const MAX_SHARPNESS: f32 = 2.0;

// Luminance gradient below which pixels are treated as flat so compression noise is never amplified.
#[cfg(test)]
const EDGE_THRESHOLD: f32 = 4.0 / 255.0;

/// Single-pass Snapdragon Game Super Resolution (SGSR) upscaling and edge-directed sharpening
/// applied to a [`StreamedView`](crate::StreamedView) on the headset GPU.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SuperResolution {
    /// Target eye image size in pixels submitted to the OpenXR compositor. Must be non-zero.
    pub output_size: (u32, u32),
    /// Edge sharpening strength in `[0.0, 2.0]`. `0.0` performs edge-directed Lanczos
    /// reconstruction without extra contrast boost; [`DEFAULT_SHARPNESS`] is a balanced default.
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

// Fast polynomial approximation of the Lanczos-2 kernel over squared distance `x in [0, 4]`
// (`fastLanczos2` from Qualcomm SGSR v1).
#[cfg(test)]
pub(crate) fn fast_lanczos2(x: f32) -> f32 {
    let wa = x - 4.0;
    let wb = x * wa - wa;
    wb * wa * wa
}

// Reference CPU evaluation matching the GLSL `sgsr_sample` shader in `openxr/external_texture.rs`:
// given center color `c`, its four diagonal neighbor colors `[nw, ne, sw, se]`, sub-texel offset
// `frac_offset` in `[-0.5, 0.5]^2`, and `sharpness`, returns the reconstructed sRGB color.
#[cfg(test)]
pub(crate) fn reconstruct_pixel(
    c: [f32; 3],
    neighbors: [[f32; 3]; 4],
    frac_offset: [f32; 2],
    sharpness: f32,
) -> [f32; 3] {
    let luma = |rgb: [f32; 3]| 0.25 * rgb[0] + 0.5 * rgb[1] + 0.25 * rgb[2];
    let l_c = luma(c);
    let [l_nw, l_ne, l_sw, l_se] = neighbors.map(luma);
    let dx = (l_ne - l_sw) + (l_se - l_nw);
    let dy = (l_ne - l_sw) - (l_se - l_nw);
    let edge = (dx * dx + dy * dy).sqrt();
    let edge_factor = ((edge - EDGE_THRESHOLD) / (EDGE_THRESHOLD * 3.0)).clamp(0.0, 1.0);
    if edge_factor <= 0.0 {
        return c;
    }
    let inv_edge = 1.0 / edge.max(1e-4);
    let (nx, ny) = (dx * inv_edge, dy * inv_edge);
    let (tx, ty) = (-ny, nx);
    let [fx, fy] = frac_offset;
    let corners = [(-0.5f32, -0.5f32), (0.5, -0.5), (-0.5, 0.5), (0.5, 0.5)];
    let l_n = [l_nw, l_ne, l_sw, l_se];
    let normal_scale = 1.0 + sharpness * 0.65;
    let w_c = fast_lanczos2(((fx * fx + fy * fy) * (1.0 + sharpness * 0.5)).min(4.0));
    let mut sum_w = w_c;
    let mut sum_l = w_c * l_c;
    for (&(px, py), &ln) in corners.iter().zip(l_n.iter()) {
        let (rx, ry) = (px - fx, py - fy);
        let d_t = rx * tx + ry * ty;
        let d_n = rx * nx + ry * ny;
        let dist2 = (d_t * d_t * 0.75 + d_n * d_n * normal_scale).min(4.0);
        let w = fast_lanczos2(dist2);
        sum_w += w;
        sum_l += w * ln;
    }
    let l_dir = sum_l / sum_w.max(1e-4);
    let l_avg = 0.25 * (l_nw + l_ne + l_sw + l_se);
    let l_boost = l_dir + (l_c - l_avg) * (0.35 * sharpness * edge_factor);
    let l_min = l_c.min(l_nw.min(l_ne).min(l_sw.min(l_se)));
    let l_max = l_c.max(l_nw.max(l_ne).max(l_sw.max(l_se)));
    let l_out = l_c + (l_boost.clamp(l_min, l_max) - l_c) * edge_factor;
    let delta = l_out - l_c;
    [
        (c[0] + delta).clamp(0.0, 1.0),
        (c[1] + delta).clamp(0.0, 1.0),
        (c[2] + delta).clamp(0.0, 1.0),
    ]
}

#[cfg(test)]
#[path = "tests/super_resolution_tests.rs"]
mod tests;
