use cranpose_ui_graphics::{float::is_finite_positive, whole};

// Device pixel grid conversion shared by flex and flow layout policies.
#[derive(Clone, Copy)]
pub(super) enum PixelGrid {
    Unsnapped,
    Unit,
    Scaled(f32),
}

impl PixelGrid {
    #[inline]
    pub(super) fn new(density: f32) -> Self {
        if !is_finite_positive(density) {
            Self::Unsnapped
        } else if density.to_bits() == 1.0_f32.to_bits() {
            Self::Unit
        } else {
            Self::Scaled(density)
        }
    }

    #[inline]
    pub(super) fn is_snapped(self) -> bool {
        !matches!(self, Self::Unsnapped)
    }

    #[inline]
    pub(super) fn to_px(self, value: f32) -> f32 {
        match self {
            Self::Unsnapped => value,
            Self::Unit => whole::floor(value + 0.5),
            Self::Scaled(density) => whole::floor(value * density + 0.5),
        }
    }

    #[inline]
    pub(super) fn px_to_dp(self, pixels: f32) -> f32 {
        match self {
            Self::Unsnapped | Self::Unit => pixels,
            Self::Scaled(density) => pixels / density,
        }
    }
}
