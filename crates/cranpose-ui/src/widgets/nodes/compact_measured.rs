use cranpose_ui_layout::{AlignmentLines, Constraints, ConstraintsHold};

use super::node_cache::CompactHold;
use crate::{
    layout::MeasuredNode,
    modifier::{
        Point, Size,
        coordinator_rect::{decode_inset_q16, encode_inset_q16},
    },
};

#[inline]
fn can_pack_padded_baselines_inline(content_offset: Point) -> bool {
    content_offset.x.to_bits() == content_offset.y.to_bits()
        || (encode_inset_q16(content_offset.x).is_some()
            && encode_inset_q16(content_offset.y).is_some())
}

const INLINE_HOLD_NONE: u8 = u8::MAX;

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
            } => MeasuredNode {
                size: *size,
                offset: Point::default(),
                content_offset: *content_offset,
                alignment_lines: AlignmentLines::default(),
                window_root: false,
            },
            Self::Baselines {
                size,
                alignment_lines,
            } => MeasuredNode {
                size: *size,
                offset: Point::default(),
                content_offset: Point::default(),
                alignment_lines: *alignment_lines,
                window_root: false,
            },
            Self::UniformPaddedBaselines {
                size,
                alignment_lines,
                uniform_offset,
            } => MeasuredNode {
                size: *size,
                offset: Point::default(),
                content_offset: Point {
                    x: *uniform_offset,
                    y: *uniform_offset,
                },
                alignment_lines: *alignment_lines,
                window_root: false,
            },
            Self::PaddedBaselines {
                size,
                alignment_lines,
                offset_x_q16,
                offset_y_q16,
            } => MeasuredNode {
                size: *size,
                offset: Point::default(),
                content_offset: Point {
                    x: decode_inset_q16(*offset_x_q16),
                    y: decode_inset_q16(*offset_y_q16),
                },
                alignment_lines: *alignment_lines,
                window_root: false,
            },
            Self::Full(measured) => **measured,
        }
    }

    pub(super) fn take_box(self) -> Option<Box<MeasuredNode>> {
        match self {
            Self::Full(slot) => Some(slot),
            Self::Plain { .. }
            | Self::Baselines { .. }
            | Self::UniformPaddedBaselines { .. }
            | Self::PaddedBaselines { .. } => None,
        }
    }
}

#[inline]
fn inline_hold_unpack_for_size(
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

pub(super) enum CachedMeasurement {
    Empty {
        epoch: u32,
        constraints: Constraints,
        hold_box: Option<Box<ConstraintsHold>>,
        measured_box: Option<Box<MeasuredNode>>,
    },
    ValidPlain {
        epoch: u32,
        constraints: Constraints,
        size: Size,
        content_offset: Point,
        hold: CompactHold,
    },
    ValidBaselines {
        epoch: u32,
        constraints: Constraints,
        size: Size,
        alignment_lines: AlignmentLines,
        hold: CompactHold,
    },
    // Padded containers with baselines and either no hold (`hold_width_kind == INLINE_HOLD_NONE`)
    // or a `CompactHold::Compact` hold fit inline in 56 B without boxing `MeasuredNode`.
    ValidPaddedBaselines {
        epoch: u32,
        constraints: Constraints,
        size: Size,
        content_offset: Point,
        alignment_lines: AlignmentLines,
        hold_width_val: f32,
        hold_height_val: f32,
        hold_width_kind: u8,
        hold_height_kind: u8,
    },
    ValidFull {
        epoch: u32,
        constraints: Constraints,
        measured: Box<MeasuredNode>,
        hold: CompactHold,
    },
    // The measurement the cache last let go of. It is never served for a
    // measure; it still says how the node last measured, keeps its last
    // constraints for parent records, and preserves any boxed hold allocation.
    Retired {
        epoch: u32,
        constraints: Constraints,
        measured: CompactMeasured,
        hold_box: Option<Box<ConstraintsHold>>,
    },
}

const _: () = assert!(
    size_of::<CachedMeasurement>() <= 56,
    "CachedMeasurement stays at most 56 B"
);

impl Default for CachedMeasurement {
    fn default() -> Self {
        Self::Empty {
            epoch: 0,
            constraints: Constraints::tight(0.0, 0.0),
            hold_box: None,
            measured_box: None,
        }
    }
}

impl CachedMeasurement {
    #[inline]
    pub(super) fn epoch(&self) -> u32 {
        match *self {
            Self::Empty { epoch, .. }
            | Self::ValidPlain { epoch, .. }
            | Self::ValidBaselines { epoch, .. }
            | Self::ValidPaddedBaselines { epoch, .. }
            | Self::ValidFull { epoch, .. }
            | Self::Retired { epoch, .. } => epoch,
        }
    }

    #[inline]
    pub(super) fn set_epoch(&mut self, value: u32) {
        match self {
            Self::Empty { epoch, .. }
            | Self::ValidPlain { epoch, .. }
            | Self::ValidBaselines { epoch, .. }
            | Self::ValidPaddedBaselines { epoch, .. }
            | Self::ValidFull { epoch, .. }
            | Self::Retired { epoch, .. } => *epoch = value,
        }
    }

    #[inline]
    pub(super) fn last_constraints(&self) -> Constraints {
        match *self {
            Self::Empty { constraints, .. }
            | Self::ValidPlain { constraints, .. }
            | Self::ValidBaselines { constraints, .. }
            | Self::ValidPaddedBaselines { constraints, .. }
            | Self::ValidFull { constraints, .. }
            | Self::Retired { constraints, .. } => constraints,
        }
    }

    pub(super) fn pack_valid(
        epoch: u32,
        constraints: Constraints,
        measured: MeasuredNode,
        hold: CompactHold,
        reuse: Option<Box<MeasuredNode>>,
    ) -> Self {
        if !measured.window_root
            && measured.offset.x.to_bits() == 0
            && measured.offset.y.to_bits() == 0
        {
            if measured.alignment_lines.first_baseline().is_none()
                && measured.alignment_lines.last_baseline().is_none()
            {
                return Self::ValidPlain {
                    epoch,
                    constraints,
                    size: measured.size,
                    content_offset: measured.content_offset,
                    hold,
                };
            }
            if measured.content_offset.x.to_bits() == 0 && measured.content_offset.y.to_bits() == 0
            {
                return Self::ValidBaselines {
                    epoch,
                    constraints,
                    size: measured.size,
                    alignment_lines: measured.alignment_lines,
                    hold,
                };
            }
            if can_pack_padded_baselines_inline(measured.content_offset) {
                match hold {
                    CompactHold::None => {
                        return Self::ValidPaddedBaselines {
                            epoch,
                            constraints,
                            size: measured.size,
                            content_offset: measured.content_offset,
                            alignment_lines: measured.alignment_lines,
                            hold_width_val: 0.0,
                            hold_height_val: 0.0,
                            hold_width_kind: INLINE_HOLD_NONE,
                            hold_height_kind: 0,
                        };
                    }
                    CompactHold::Compact {
                        width_kind,
                        height_kind,
                        width_val,
                        height_val,
                    } => {
                        return Self::ValidPaddedBaselines {
                            epoch,
                            constraints,
                            size: measured.size,
                            content_offset: measured.content_offset,
                            alignment_lines: measured.alignment_lines,
                            hold_width_val: width_val,
                            hold_height_val: height_val,
                            hold_width_kind: width_kind,
                            hold_height_kind: height_kind,
                        };
                    }
                    other => {
                        let mut slot = reuse.unwrap_or_else(|| Box::new(measured));
                        *slot = measured;
                        return Self::ValidFull {
                            epoch,
                            constraints,
                            measured: slot,
                            hold: other,
                        };
                    }
                }
            }
        }
        let mut slot = reuse.unwrap_or_else(|| Box::new(measured));
        *slot = measured;
        Self::ValidFull {
            epoch,
            constraints,
            measured: slot,
            hold,
        }
    }

    #[inline]
    pub(super) fn valid_size_and_hold(&self) -> Option<(Size, ConstraintsHold)> {
        match self {
            Self::ValidPlain {
                constraints,
                size,
                hold,
                ..
            }
            | Self::ValidBaselines {
                constraints,
                size,
                hold,
                ..
            } => Some((*size, hold.unpack_for_size(*constraints, *size)?)),
            Self::ValidPaddedBaselines {
                constraints,
                size,
                hold_width_val,
                hold_height_val,
                hold_width_kind,
                hold_height_kind,
                ..
            } => Some((
                *size,
                inline_hold_unpack_for_size(
                    *hold_width_kind,
                    *hold_height_kind,
                    *hold_width_val,
                    *hold_height_val,
                    *constraints,
                    *size,
                )?,
            )),
            Self::ValidFull {
                constraints,
                measured,
                hold,
                ..
            } => Some((
                measured.size_for_parent(),
                hold.unpack_for_size(*constraints, measured.size())?,
            )),
            Self::Empty { .. } | Self::Retired { .. } => None,
        }
    }

    pub(super) fn valid_measured(&self) -> Option<MeasuredNode> {
        match self {
            Self::ValidPlain {
                size,
                content_offset,
                ..
            } => Some(
                CompactMeasured::Plain {
                    size: *size,
                    content_offset: *content_offset,
                }
                .unpack(),
            ),
            Self::ValidBaselines {
                size,
                alignment_lines,
                ..
            } => Some(
                CompactMeasured::Baselines {
                    size: *size,
                    alignment_lines: *alignment_lines,
                }
                .unpack(),
            ),
            Self::ValidPaddedBaselines {
                size,
                content_offset,
                alignment_lines,
                ..
            } => Some(MeasuredNode {
                size: *size,
                offset: Point::default(),
                content_offset: *content_offset,
                alignment_lines: *alignment_lines,
                window_root: false,
            }),
            Self::ValidFull { measured, .. } => Some(**measured),
            Self::Empty { .. } | Self::Retired { .. } => None,
        }
    }

    pub(super) fn matches_constraints(&self, query: Constraints) -> Option<MeasuredNode> {
        match self {
            Self::ValidPlain {
                constraints,
                size,
                content_offset,
                hold,
                ..
            } => {
                if *constraints == query
                    || hold
                        .unpack_for_size(*constraints, *size)
                        .is_some_and(|hold| hold.contains(query))
                {
                    Some(
                        CompactMeasured::Plain {
                            size: *size,
                            content_offset: *content_offset,
                        }
                        .unpack(),
                    )
                } else {
                    None
                }
            }
            Self::ValidBaselines {
                constraints,
                size,
                alignment_lines,
                hold,
                ..
            } => {
                if *constraints == query
                    || hold
                        .unpack_for_size(*constraints, *size)
                        .is_some_and(|hold| hold.contains(query))
                {
                    Some(
                        CompactMeasured::Baselines {
                            size: *size,
                            alignment_lines: *alignment_lines,
                        }
                        .unpack(),
                    )
                } else {
                    None
                }
            }
            Self::ValidPaddedBaselines {
                constraints,
                size,
                content_offset,
                alignment_lines,
                hold_width_val,
                hold_height_val,
                hold_width_kind,
                hold_height_kind,
                ..
            } => {
                if *constraints == query
                    || inline_hold_unpack_for_size(
                        *hold_width_kind,
                        *hold_height_kind,
                        *hold_width_val,
                        *hold_height_val,
                        *constraints,
                        *size,
                    )
                    .is_some_and(|hold| hold.contains(query))
                {
                    Some(MeasuredNode {
                        size: *size,
                        offset: Point::default(),
                        content_offset: *content_offset,
                        alignment_lines: *alignment_lines,
                        window_root: false,
                    })
                } else {
                    None
                }
            }
            Self::ValidFull {
                constraints,
                measured,
                hold,
                ..
            } => {
                if *constraints == query
                    || hold
                        .unpack_for_size(*constraints, measured.size())
                        .is_some_and(|hold| hold.contains(query))
                {
                    Some(**measured)
                } else {
                    None
                }
            }
            Self::Empty { .. } | Self::Retired { .. } => None,
        }
    }

    #[inline]
    pub(super) fn held_alignment_lines(&self) -> Option<AlignmentLines> {
        match self {
            Self::ValidBaselines {
                alignment_lines, ..
            }
            | Self::ValidPaddedBaselines {
                alignment_lines, ..
            } => Some(*alignment_lines),
            Self::ValidFull { measured, .. } => Some(measured.alignment_lines_for_parent()),
            Self::ValidPlain { .. } | Self::Empty { .. } | Self::Retired { .. } => None,
        }
    }

    pub(super) fn valid_constraints(&self) -> Option<Constraints> {
        match *self {
            Self::ValidPlain { constraints, .. }
            | Self::ValidBaselines { constraints, .. }
            | Self::ValidPaddedBaselines { constraints, .. }
            | Self::ValidFull { constraints, .. } => Some(constraints),
            Self::Empty { .. } | Self::Retired { .. } => None,
        }
    }

    // Updates the stored constraints of a valid measurement to `next` while
    // keeping its `ConstraintsHold` equivalent. Returns `true` when the entry
    // was valid and matched `expected` (when `Some`).
    pub(super) fn rekey_valid(
        &mut self,
        next: Constraints,
        expected: Option<MeasuredNode>,
    ) -> bool {
        let Some(measured) = self.valid_measured() else {
            return false;
        };
        if expected.is_some_and(|expected| expected != measured) {
            return false;
        }
        if self.last_constraints() == next {
            return true;
        }
        match self {
            Self::ValidPlain {
                constraints, hold, ..
            }
            | Self::ValidBaselines {
                constraints, hold, ..
            }
            | Self::ValidFull {
                constraints, hold, ..
            } => {
                let unpacked = hold.unpack(*constraints, measured);
                let reuse = hold.take_box();
                *constraints = next;
                *hold = CompactHold::pack(unpacked, next, measured, reuse);
            }
            Self::ValidPaddedBaselines {
                epoch,
                constraints,
                size,
                hold_width_val,
                hold_height_val,
                hold_width_kind,
                hold_height_kind,
                ..
            } => {
                let unpacked = inline_hold_unpack_for_size(
                    *hold_width_kind,
                    *hold_height_kind,
                    *hold_width_val,
                    *hold_height_val,
                    *constraints,
                    *size,
                );
                match CompactHold::pack(unpacked, next, measured, None) {
                    CompactHold::None => {
                        *constraints = next;
                        *hold_width_kind = INLINE_HOLD_NONE;
                        *hold_height_kind = 0;
                        *hold_width_val = 0.0;
                        *hold_height_val = 0.0;
                    }
                    CompactHold::Compact {
                        width_kind,
                        height_kind,
                        width_val,
                        height_val,
                    } => {
                        *constraints = next;
                        *hold_width_kind = width_kind;
                        *hold_height_kind = height_kind;
                        *hold_width_val = width_val;
                        *hold_height_val = height_val;
                    }
                    other => {
                        let epoch = *epoch;
                        *self = Self::ValidFull {
                            epoch,
                            constraints: next,
                            measured: Box::new(measured),
                            hold: other,
                        };
                    }
                }
            }
            Self::Empty { .. } | Self::Retired { .. } => return false,
        }
        true
    }

    pub(super) fn set_empty_constraints(&mut self, value: Constraints) {
        if let Self::Empty { constraints, .. } = self {
            *constraints = value;
        }
    }

    pub(super) fn take_boxes(
        &mut self,
    ) -> (
        u32,
        Constraints,
        Option<Box<ConstraintsHold>>,
        Option<Box<MeasuredNode>>,
    ) {
        match std::mem::take(self) {
            Self::Empty {
                epoch,
                constraints,
                hold_box,
                measured_box,
            } => (epoch, constraints, hold_box, measured_box),
            Self::ValidPlain {
                epoch,
                constraints,
                mut hold,
                ..
            }
            | Self::ValidBaselines {
                epoch,
                constraints,
                mut hold,
                ..
            } => (epoch, constraints, hold.take_box(), None),
            Self::ValidPaddedBaselines {
                epoch, constraints, ..
            } => (epoch, constraints, None, None),
            Self::ValidFull {
                epoch,
                constraints,
                measured,
                mut hold,
            } => (epoch, constraints, hold.take_box(), Some(measured)),
            Self::Retired {
                epoch,
                constraints,
                measured,
                hold_box,
            } => (epoch, constraints, hold_box, measured.take_box()),
        }
    }

    pub(super) fn held(&self) -> Option<MeasuredNode> {
        if let Some(measured) = self.valid_measured() {
            return Some(measured);
        }
        match self {
            Self::Retired { measured, .. } => Some(measured.unpack()),
            _ => None,
        }
    }

    pub(super) fn retire(&mut self) {
        if matches!(
            self,
            Self::ValidPlain { .. }
                | Self::ValidBaselines { .. }
                | Self::ValidPaddedBaselines { .. }
                | Self::ValidFull { .. }
        ) {
            let (epoch, constraints, measured, mut hold) = match std::mem::take(self) {
                Self::ValidPlain {
                    epoch,
                    constraints,
                    size,
                    content_offset,
                    hold,
                } => (
                    epoch,
                    constraints,
                    CompactMeasured::Plain {
                        size,
                        content_offset,
                    },
                    hold,
                ),
                Self::ValidBaselines {
                    epoch,
                    constraints,
                    size,
                    alignment_lines,
                    hold,
                } => (
                    epoch,
                    constraints,
                    CompactMeasured::Baselines {
                        size,
                        alignment_lines,
                    },
                    hold,
                ),
                Self::ValidPaddedBaselines {
                    epoch,
                    constraints,
                    size,
                    content_offset,
                    alignment_lines,
                    ..
                } => (
                    epoch,
                    constraints,
                    CompactMeasured::pack(
                        MeasuredNode {
                            size,
                            offset: Point::default(),
                            content_offset,
                            alignment_lines,
                            window_root: false,
                        },
                        None,
                    ),
                    CompactHold::None,
                ),
                Self::ValidFull {
                    epoch,
                    constraints,
                    measured,
                    hold,
                } => (epoch, constraints, CompactMeasured::Full(measured), hold),
                _ => return,
            };
            let hold_box = hold.take_box();
            *self = Self::Retired {
                epoch,
                constraints,
                measured,
                hold_box,
            };
        }
    }
}
