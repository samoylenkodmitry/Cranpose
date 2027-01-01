//! Snapping lengths to the device pixel grid the way Compose does.
use cranpose_ui_graphics::{float::is_finite_positive, whole};

/// A length moved onto the whole device pixel Compose would give it.
///
/// Compose's layout is integral — `Dp.roundToPx()` runs before anything is
/// measured and children are placed at an `IntOffset` — and Kotlin's
/// `roundToInt` sends an exact half **up**, not away from zero. Rust's
/// `f32::round` disagrees on exactly the negative halves, which is the case a
/// scroll offset reaches.
#[inline]
pub fn round_to_px(value: f32, density: f32) -> f32 {
    if !is_finite_positive(density) {
        return value;
    }
    round_to_grid(value, density)
}

/// [`round_to_px`] at a density known to be finite and positive.
#[inline]
pub fn round_to_grid(value: f32, density: f32) -> f32 {
    from_px(to_whole_px(value, density), density)
}

const UNIT_DENSITY_BITS: u32 = 1.0_f32.to_bits();

// `value` in whole device pixels at a finite positive `density`, exact halves
// up as Kotlin's `roundToInt` rounds them. An infinite or NaN length comes out
// as it went in, with no test of its own; at density 1 the scale changes no bit.
#[inline]
pub(crate) fn to_whole_px(value: f32, density: f32) -> f32 {
    if density.to_bits() == UNIT_DENSITY_BITS {
        whole::floor(value + 0.5)
    } else {
        whole::floor(value * density + 0.5)
    }
}

// Device pixels back in layout points at a finite positive `density`.
#[inline]
pub(crate) fn from_px(pixels: f32, density: f32) -> f32 {
    if density.to_bits() == UNIT_DENSITY_BITS {
        pixels
    } else {
        pixels / density
    }
}

/// A length moved up onto the next whole device pixel, as Compose sizes
/// text: a layout's size is its paragraph's, `ceil`ed, so it never clips.
pub fn ceil_to_px(value: f32, density: f32) -> f32 {
    if !is_finite_positive(density) {
        return value;
    }
    ceil_to_grid(value, density)
}

/// [`ceil_to_px`] at a density known to be finite and positive.
#[inline]
pub fn ceil_to_grid(value: f32, density: f32) -> f32 {
    if density.to_bits() == UNIT_DENSITY_BITS {
        return whole::ceil(value);
    }
    let scaled = value * density;
    let pixels = whole::ceil(scaled);
    // A length the ceiling leaves where it was is on the grid already, as an
    // infinite one is; a NaN stays NaN below.
    if scaled >= pixels {
        return value;
    }
    // A finite positive power-of-two density scales by an exact exponent shift,
    // so `(pixels - 1) / density` is strictly below `value`.
    if (density.to_bits() & 0x007F_FFFF) == 0 {
        return pixels / density;
    }
    // A length on the grid, `n / density`, scales back to a hair over `n` at
    // most fractional densities; the pixel below still covers it.
    let below = (pixels - 1.0) / density;
    if below >= value {
        below
    } else {
        pixels / density
    }
}

#[cfg(test)]
#[path = "tests/pixels_tests.rs"]
mod tests;
