use cranpose_ui_layout::{AlignmentLines, Constraints};

#[derive(Clone, Copy, Default)]
#[repr(u8)]
pub(super) enum CompactConstraintsKind {
    ZeroMin = 0,
    #[default]
    Tight = 1,
    FixedWidthZeroMinHeight = 2,
    ZeroMinWidthFixedHeight = 3,
}

#[inline]
pub(super) fn pack_compact_constraints(
    constraints: Constraints,
) -> Option<(CompactConstraintsKind, [f32; 2])> {
    let min_w_zero = constraints.min_width.to_bits() == 0;
    let min_h_zero = constraints.min_height.to_bits() == 0;
    if min_w_zero && min_h_zero {
        return Some((
            CompactConstraintsKind::ZeroMin,
            [constraints.max_width, constraints.max_height],
        ));
    }
    let tight_w = constraints.min_width.to_bits() == constraints.max_width.to_bits();
    let tight_h = constraints.min_height.to_bits() == constraints.max_height.to_bits();
    if tight_w && tight_h {
        return Some((
            CompactConstraintsKind::Tight,
            [constraints.min_width, constraints.min_height],
        ));
    }
    if tight_w && min_h_zero {
        return Some((
            CompactConstraintsKind::FixedWidthZeroMinHeight,
            [constraints.min_width, constraints.max_height],
        ));
    }
    if min_w_zero && tight_h {
        return Some((
            CompactConstraintsKind::ZeroMinWidthFixedHeight,
            [constraints.max_width, constraints.min_height],
        ));
    }
    None
}

#[inline]
pub(super) fn unpack_compact_constraints(
    kind: CompactConstraintsKind,
    [a, b]: [f32; 2],
) -> Constraints {
    match kind {
        CompactConstraintsKind::ZeroMin => Constraints {
            min_width: 0.0,
            max_width: a,
            min_height: 0.0,
            max_height: b,
        },
        CompactConstraintsKind::Tight => Constraints {
            min_width: a,
            max_width: a,
            min_height: b,
            max_height: b,
        },
        CompactConstraintsKind::FixedWidthZeroMinHeight => Constraints {
            min_width: a,
            max_width: a,
            min_height: 0.0,
            max_height: b,
        },
        CompactConstraintsKind::ZeroMinWidthFixedHeight => Constraints {
            min_width: 0.0,
            max_width: a,
            min_height: b,
            max_height: b,
        },
    }
}

use crate::{
    layout::MeasuredNode,
    modifier::{
        Point, Size,
        coordinator_rect::decode_inset_q16,
    },
};

#[inline]
pub(super) fn decode_offset_q16(x: u16, y: u16) -> Point {
    Point {
        x: decode_inset_q16(x),
        y: decode_inset_q16(y),
    }
}

#[inline]
pub(super) fn measured_with(
    size: Size,
    content_offset: Point,
    alignment_lines: AlignmentLines,
) -> MeasuredNode {
    MeasuredNode {
        size,
        offset: Point::default(),
        content_offset,
        alignment_lines,
        window_root: false,
    }
}

use cranpose_ui_layout::{BoundRange, ConstraintsHold};

use super::node_cache::{CompactHold, CompactMin};

pub(super) const INLINE_HOLD_NONE: u8 = u8::MAX;

// Cold heap payload for general measurements whose constraints, offset, window
// root flag or hold cannot fit in the 32 B inline variants. Reused across
// valid -> retired -> valid transitions without reallocating.
pub(super) struct FullMeasurement {
    pub(super) constraints: Constraints,
    pub(super) measured: MeasuredNode,
    pub(super) hold: CompactHold,
}

impl FullMeasurement {
    pub(super) fn reuse_or_alloc(
        reuse: Option<Box<Self>>,
        constraints: Constraints,
        measured: MeasuredNode,
        hold: CompactHold,
    ) -> Box<Self> {
        let mut slot = reuse.unwrap_or_else(|| {
            Box::new(Self {
                constraints,
                measured,
                hold: CompactHold::None,
            })
        });
        slot.constraints = constraints;
        slot.measured = measured;
        slot.hold = hold;
        slot
    }
}

pub(super) struct EmptyFullState {
    pub(super) constraints: Constraints,
    pub(super) hold_box: Option<Box<ConstraintsHold>>,
    pub(super) full_box: Option<Box<FullMeasurement>>,
}

#[inline]
pub(super) fn inline_hold_unpack_for_size(
    width_kind: u8,
    height_kind: u8,
    width_val: f32,
    height_val: f32,
    constraints: Constraints,
    size: Size,
) -> Option<ConstraintsHold> {
    if width_kind == INLINE_HOLD_NONE {
        return None;
    }
    CompactHold::Compact {
        width_kind,
        height_kind,
        width_val,
        height_val,
    }
    .unpack_for_size(constraints, size)
}

#[inline]
pub(super) fn inline_bounded_width_unpack_for_size(
    min: CompactMin,
    height_kind: u8,
    max: BoundRange,
    height_val: f32,
    constraints: Constraints,
    size: Size,
) -> Option<ConstraintsHold> {
    CompactHold::BoundedWidth {
        min,
        height_kind,
        max,
        height_val,
    }
    .unpack_for_size(constraints, size)
}

#[inline]
pub(super) fn single_baseline_of(lines: AlignmentLines) -> Option<f32> {
    match (lines.first_baseline(), lines.last_baseline()) {
        (Some(first), Some(last)) if first.to_bits() == last.to_bits() => Some(first),
        _ => None,
    }
}

#[inline]
pub(super) fn pack_inline_compact_hold(hold: &CompactHold) -> Option<(u8, u8, f32, f32)> {
    match *hold {
        CompactHold::None => Some((INLINE_HOLD_NONE, 0, 0.0, 0.0)),
        CompactHold::Compact {
            width_kind,
            height_kind,
            width_val,
            height_val,
        } => Some((width_kind, height_kind, width_val, height_val)),
        _ => None,
    }
}
