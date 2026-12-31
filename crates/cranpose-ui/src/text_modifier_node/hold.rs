use cranpose_foundation::{Constraints, Size};
use cranpose_ui_graphics::float::is_finite_positive;
use cranpose_ui_layout::{AxisHold, BoundRange, ConstraintsHold, ceil_to_grid};

use super::{
    CachedTextMeasure, TextBounds,
    packed_state::{FLAG_OVERFLOW_MASK, FLAG_OVERFLOW_SHIFT, OVERFLOW_SCALE_DOWN},
};
use crate::{layout::modifier_chain_measure::LeafMeasure, widgets::nodes::MeasuredHold};

#[inline]
pub(super) fn bounds_from_flags(flags: u8, constraints: Constraints) -> TextBounds {
    let is_scale_down =
        ((flags & FLAG_OVERFLOW_MASK) >> FLAG_OVERFLOW_SHIFT) == OVERFLOW_SCALE_DOWN;
    let max_height = if is_scale_down && is_finite_positive(constraints.max_height) {
        constraints.max_height
    } else {
        f32::INFINITY
    };
    TextBounds {
        widths: (constraints.min_width.max(0.0), constraints.max_width),
        max_height,
    }
}

#[inline]
fn fit_axis(text: f32, min: f32, max: f32, density_px: f32) -> (f32, bool) {
    // A length strictly past `max` clamps to `max` and can never equal its own
    // ceiled grid size (`ceil(text) >= text > max`).
    if text > max {
        (max, false)
    } else {
        let ceiled = ceil_to_grid(text, density_px);
        if ceiled < min {
            (min, false)
        } else if ceiled > max {
            (max, false)
        } else {
            (ceiled, !ceiled.is_nan())
        }
    }
}

#[inline]
pub(super) fn finish_text_measure(
    measured: CachedTextMeasure,
    constraints: Constraints,
    bounds: TextBounds,
    density_px: f32,
    out_hold: &mut MeasuredHold,
) -> LeafMeasure {
    let (width, own_w) = fit_axis(
        measured.size.width,
        constraints.min_width,
        constraints.max_width,
        density_px,
    );
    let (height, own_h) = fit_axis(
        measured.size.height,
        constraints.min_height,
        constraints.max_height,
        density_px,
    );
    let size = Size { width, height };
    *out_hold = match measured.kept {
        None => MeasuredHold::None,
        Some((text_size, max_widths))
            if text_size.width.to_bits() == measured.size.width.to_bits()
                && text_size.height.to_bits() == measured.size.height.to_bits() =>
        {
            if !own_w || !own_h {
                MeasuredHold::None
            } else if !bounds.max_height.is_finite()
                && max_widths.low <= size.width
                && max_widths.high.to_bits() == f32::INFINITY.to_bits()
            {
                MeasuredHold::WidthAtKeyHeightSized
            } else {
                build_general_hold(constraints, bounds, size, max_widths)
            }
        }
        Some(kept) => text_measured_hold_general(constraints, bounds, size, kept, density_px),
    };
    LeafMeasure {
        size,
        alignment_lines: measured.alignment_lines,
    }
}

#[cold]
#[inline(never)]
fn build_general_hold(
    constraints: Constraints,
    bounds: TextBounds,
    size: Size,
    max_widths: BoundRange,
) -> MeasuredHold {
    let mut height = AxisHold::sized(size.height);
    // A text that scales down fits the max height it was given.
    if bounds.max_height.is_finite() {
        let Some(clamped) = height.max.intersect(BoundRange::exactly(bounds.max_height)) else {
            return MeasuredHold::None;
        };
        height.max = clamped;
    }
    let Some(width_max) = BoundRange::from(size.width).intersect(max_widths) else {
        return MeasuredHold::None;
    };
    MeasuredHold::General {
        hold: ConstraintsHold {
            width: AxisHold {
                min: BoundRange::exactly(constraints.min_width),
                max: width_max,
            },
            height,
        },
        alone: false,
    }
}

#[cold]
#[inline(never)]
pub(super) fn text_measured_hold_general(
    constraints: Constraints,
    bounds: TextBounds,
    size: Size,
    (text_size, max_widths): (Size, BoundRange),
    density_px: f32,
) -> MeasuredHold {
    let own = |size: f32, text: f32, (min, max): (f32, f32)| {
        text <= max
            && ((min < size && size < max)
                || size.to_bits() == ceil_to_grid(text, density_px).to_bits())
    };
    if !own(size.width, text_size.width, bounds.widths)
        || !own(
            size.height,
            text_size.height,
            (constraints.min_height, constraints.max_height),
        )
    {
        return MeasuredHold::None;
    }
    if !bounds.max_height.is_finite()
        && max_widths.low <= size.width
        && max_widths.high.to_bits() == f32::INFINITY.to_bits()
    {
        return MeasuredHold::WidthAtKeyHeightSized;
    }
    build_general_hold(constraints, bounds, size, max_widths)
}
