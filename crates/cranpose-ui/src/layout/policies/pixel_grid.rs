use cranpose_ui_graphics::{float::is_finite_positive, whole};

// Device pixel grid conversion shared by flex and flow layout policies.
#[derive(Clone, Copy)]
pub(super) struct PixelGrid {
    // 0.0 when unsnapped; finite positive density otherwise.
    scale: f32,
}

impl PixelGrid {
    #[inline]
    pub(super) fn new(density: f32) -> Self {
        Self {
            scale: if is_finite_positive(density) {
                density
            } else {
                0.0
            },
        }
    }

    #[inline]
    pub(super) fn is_snapped(self) -> bool {
        self.scale.to_bits() != 0
    }

    #[inline]
    pub(super) fn to_px_snapped(self, value: f32) -> f32 {
        whole::floor(value * self.scale + 0.5)
    }

    #[inline]
    pub(super) fn px_to_dp_snapped(self, pixels: f32) -> f32 {
        pixels / self.scale
    }

    #[inline]
    pub(super) fn to_px(self, value: f32) -> f32 {
        if self.is_snapped() {
            self.to_px_snapped(value)
        } else {
            value
        }
    }

    #[inline]
    pub(super) fn px_to_dp(self, pixels: f32) -> f32 {
        if self.is_snapped() {
            self.px_to_dp_snapped(pixels)
        } else {
            pixels
        }
    }
}
