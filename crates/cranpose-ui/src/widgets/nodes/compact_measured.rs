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
        coordinator_rect::{decode_inset_q16, encode_inset_q16},
    },
};

// Compact encoding of `MeasuredNode` (24 B vs 36 B): containers/boxes, text
// nodes with baselines, and uniformly padded containers with baselines sit
// inline with zero allocation; only offset/window-root or asymmetric-padded
// baseline nodes spill to a reused box.
pub(super) enum CompactMeasured {
    Plain {
        size: Size,
        content_offset: Point,
    },
    Baselines {
        size: Size,
        alignment_lines: AlignmentLines,
    },
    UniformPaddedBaselines {
        size: Size,
        alignment_lines: AlignmentLines,
        uniform_offset: f32,
    },
    PaddedBaselines {
        size: Size,
        alignment_lines: AlignmentLines,
        offset_x_q16: u16,
        offset_y_q16: u16,
    },
    Full(Box<MeasuredNode>),
}

const _: () = assert!(
    size_of::<CompactMeasured>() <= 24,
    "CompactMeasured stays at most 24 B"
);

impl CompactMeasured {
    pub(super) fn pack(measured: MeasuredNode, reuse: Option<Box<MeasuredNode>>) -> Self {
        if !measured.window_root
            && measured.offset.x.to_bits() == 0
            && measured.offset.y.to_bits() == 0
        {
            if measured.alignment_lines.first_baseline().is_none()
                && measured.alignment_lines.last_baseline().is_none()
            {
                return Self::Plain {
                    size: measured.size,
                    content_offset: measured.content_offset,
                };
            }
            if measured.content_offset.x.to_bits() == 0 && measured.content_offset.y.to_bits() == 0
            {
                return Self::Baselines {
                    size: measured.size,
                    alignment_lines: measured.alignment_lines,
                };
            }
            if measured.content_offset.x.to_bits() == measured.content_offset.y.to_bits() {
                return Self::UniformPaddedBaselines {
                    size: measured.size,
                    alignment_lines: measured.alignment_lines,
                    uniform_offset: measured.content_offset.x,
                };
            }
            if let (Some(offset_x_q16), Some(offset_y_q16)) = (
                encode_inset_q16(measured.content_offset.x),
                encode_inset_q16(measured.content_offset.y),
            ) {
                return Self::PaddedBaselines {
                    size: measured.size,
                    alignment_lines: measured.alignment_lines,
                    offset_x_q16,
                    offset_y_q16,
                };
            }
        }
        let mut slot = reuse.unwrap_or_else(|| Box::new(measured));
        *slot = measured;
        Self::Full(slot)
    }

    #[inline]
    pub(super) fn unpack(&self) -> MeasuredNode {
        match self {
            Self::Plain {
                size,
                content_offset,
            } => measured_with(*size, *content_offset, AlignmentLines::default()),
            Self::Baselines {
                size,
                alignment_lines,
            } => measured_with(*size, Point::default(), *alignment_lines),
            Self::UniformPaddedBaselines {
                size,
                alignment_lines,
                uniform_offset,
            } => measured_with(
                *size,
                Point {
                    x: *uniform_offset,
                    y: *uniform_offset,
                },
                *alignment_lines,
            ),
            Self::PaddedBaselines {
                size,
                alignment_lines,
                offset_x_q16,
                offset_y_q16,
            } => measured_with(
                *size,
                decode_offset_q16(*offset_x_q16, *offset_y_q16),
                *alignment_lines,
            ),
            Self::Full(measured) => **measured,
        }
    }
}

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
// root flag or hold cannot fit in the 40 B inline variants. Reused across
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
pub(super) fn is_plain_measured(measured: &MeasuredNode) -> bool {
    !measured.window_root
        && measured.offset.x.to_bits() == 0
        && measured.offset.y.to_bits() == 0
        && measured.alignment_lines.first_baseline().is_none()
        && measured.alignment_lines.last_baseline().is_none()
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
