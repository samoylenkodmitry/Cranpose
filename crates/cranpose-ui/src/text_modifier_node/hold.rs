use cranpose_foundation::{Constraints, Size};
use cranpose_text::TextLayoutBody;
use cranpose_ui_graphics::float::is_finite_positive;
use cranpose_ui_layout::{AxisHold, BoundRange, ConstraintsHold, ceil_to_grid};

use super::{
    CachedTextMeasure, TextBounds,
    cache::{BODY_FLAG_EXACT_CONTENT, BODY_FLAG_EXACT_MAX, HoldLookup, compact_widths},
    packed_state::{FLAG_OVERFLOW_MASK, FLAG_OVERFLOW_SHIFT, OVERFLOW_SCALE_DOWN},
};
use crate::{layout::modifier_chain_measure::LeafMeasure, widgets::nodes::MeasuredHold};

// Compact representation of the width range over which a measured text layout
// keeps its lines and size.
#[derive(Clone, Copy)]
pub(super) enum KeptMeasure {
    None,
    // Measured size equals text size, height is unconstrained, and kept max
    // widths span `[measured.size.width, +inf)`.
    ExactFromSelf,
    SameSize(BoundRange),
    DifferentSize(Size, BoundRange),
}

#[inline]
pub(super) fn kept_from_found(size: Size, found: Option<(Size, BoundRange)>) -> KeptMeasure {
    match found {
        None => KeptMeasure::None,
        Some((text_size, max_widths))
            if text_size.width.to_bits() == size.width.to_bits()
                && text_size.height.to_bits() == size.height.to_bits() =>
        {
            KeptMeasure::SameSize(max_widths)
        }
        Some((text_size, max_widths)) => KeptMeasure::DifferentSize(text_size, max_widths),
    }
}

#[cfg_attr(not(target_arch = "wasm32"), inline)]
pub(super) fn compact_kept_size_and_widths(
    body: &TextLayoutBody,
    flags: u8,
    max_width: f32,
    bounds: TextBounds,
) -> Option<(Size, BoundRange)> {
    if bounds.max_height.to_bits() != f32::INFINITY.to_bits() {
        return None;
    }
    if (flags & BODY_FLAG_EXACT_CONTENT) != 0 {
        if bounds.widths.0.to_bits() != 0 {
            return None;
        }
        let width = body.content_width();
        return (bounds.widths.1 >= width)
            .then_some((Size::new(width, body.height()), BoundRange::from(width)));
    }
    if (flags & BODY_FLAG_EXACT_MAX) != 0 {
        return (bounds.widths.0.to_bits() == max_width.to_bits() && bounds.widths.1 >= max_width)
            .then_some((
                Size::new(max_width, body.height()),
                BoundRange::from(max_width),
            ));
    }
    let (min_width, max_width) = compact_widths(flags, max_width);
    if bounds.widths.0.to_bits() != min_width.to_bits() {
        return None;
    }
    let (width, (low, high)) = body.kept_width_range((min_width, max_width));
    let max_widths = if max_width < width {
        BoundRange::exactly(max_width)
    } else {
        BoundRange {
            low: low.max(width),
            high,
        }
    };
    max_widths
        .contains(bounds.widths.1)
        .then_some((Size::new(width.min(max_width), body.height()), max_widths))
}

#[cfg_attr(not(target_arch = "wasm32"), inline)]
pub(super) fn kept_if_requested(
    body: &TextLayoutBody,
    flags: u8,
    max_width: f32,
    bounds: TextBounds,
    lookup: HoldLookup,
    size: Size,
) -> KeptMeasure {
    if lookup != HoldLookup::Find {
        return KeptMeasure::None;
    }
    kept_from_found(
        size,
        compact_kept_size_and_widths(body, flags, max_width, bounds),
    )
}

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
    match measured.kept {
        KeptMeasure::None => *out_hold = MeasuredHold::None,
        KeptMeasure::ExactFromSelf => {
            *out_hold = if own_w && own_h && measured.size.width <= size.width {
                MeasuredHold::WidthAtKeyHeightSized
            } else {
                MeasuredHold::None
            };
        }
        KeptMeasure::SameSize(max_widths) => {
            *out_hold = if !own_w || !own_h {
                MeasuredHold::None
            } else {
                finish_same_size_hold(constraints, bounds, size, max_widths)
            };
        }
        KeptMeasure::DifferentSize(text_size, max_widths) => {
            *out_hold = text_measured_hold_general(
                constraints,
                bounds,
                size,
                (text_size, max_widths),
                density_px,
            );
        }
    }
    LeafMeasure {
        size,
        alignment_lines: measured.alignment_lines,
    }
}

#[cold]
#[inline(never)]
fn finish_same_size_hold(
    constraints: Constraints,
    bounds: TextBounds,
    size: Size,
    max_widths: BoundRange,
) -> MeasuredHold {
    if !bounds.max_height.is_finite()
        && max_widths.low <= size.width
        && max_widths.high.to_bits() == f32::INFINITY.to_bits()
    {
        MeasuredHold::WidthAtKeyHeightSized
    } else {
        build_general_hold(constraints, bounds, size, max_widths)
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
