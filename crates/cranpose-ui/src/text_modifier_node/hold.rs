use cranpose_foundation::{Constraints, Size};
use cranpose_ui_layout::{AxisHold, BoundRange, ConstraintsHold, ceil_to_grid};

use super::TextBounds;

#[inline]
pub(super) fn fit_text_axis(text: f32, min: f32, max: f32, density_px: f32) -> (f32, Option<f32>) {
    // A length strictly past `max` clamps to `max` and can never equal its own
    // ceiled grid size (`ceil(text) >= text > max`).
    if text > max {
        (max, None)
    } else {
        let ceiled = ceil_to_grid(text, density_px);
        (ceiled.clamp(min, max), Some(ceiled))
    }
}

#[cold]
#[inline(never)]
fn matches_ceiled_grid(size: f32, text: f32, density_px: f32) -> bool {
    size.to_bits() == ceil_to_grid(text, density_px).to_bits()
}

#[cfg_attr(not(target_arch = "wasm32"), inline)]
pub(super) fn text_constraints_hold(
    constraints: Constraints,
    bounds: TextBounds,
    size: Size,
    (text_size, max_widths): (Size, BoundRange),
    density_px: f32,
    (ceiled_w, ceiled_h): (Option<f32>, Option<f32>),
) -> Option<ConstraintsHold> {
    // Constraints that neither end the measured size cut leave the text
    // its own; at an end of theirs the size may be cut.
    let own = |size: f32, text: f32, ceiled: Option<f32>, (min, max): (f32, f32)| match ceiled {
        Some(ceiled) => size.to_bits() == ceiled.to_bits() || (min < size && size < max),
        None => {
            text <= max
                && ((min < size && size < max) || matches_ceiled_grid(size, text, density_px))
        }
    };
    if !own(size.width, text_size.width, ceiled_w, bounds.widths)
        || !own(
            size.height,
            text_size.height,
            ceiled_h,
            (constraints.min_height, constraints.max_height),
        )
    {
        return None;
    }
    let mut height = AxisHold::sized(size.height);
    // A text that scales down fits the max height it was given.
    if bounds.max_height.is_finite() {
        height.max = height
            .max
            .intersect(BoundRange::exactly(bounds.max_height))?;
    }
    Some(ConstraintsHold {
        width: AxisHold {
            min: BoundRange::exactly(constraints.min_width),
            max: BoundRange::from(size.width).intersect(max_widths)?,
        },
        height,
    })
}
