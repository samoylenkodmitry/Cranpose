use cranpose_ui_layout::{AlignmentLines, Constraints, ConstraintsHold};

use super::node_cache::CompactHold;
use crate::{
    layout::MeasuredNode,
    modifier::{Point, Size},
};

// Compact encoding of `MeasuredNode` (24 B vs 36 B): containers/boxes and
// text nodes with baselines sit inline with zero allocation; only
// offset/window-root or padded-baseline nodes spill to a reused box.
pub(super) enum CompactMeasured {
    Plain {
        size: Size,
        content_offset: Point,
    },
    Baselines {
        size: Size,
        alignment_lines: AlignmentLines,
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
            Self::Full(measured) => **measured,
        }
    }

    pub(super) fn take_box(self) -> Option<Box<MeasuredNode>> {
        match self {
            Self::Full(slot) => Some(slot),
            Self::Plain { .. } | Self::Baselines { .. } => None,
        }
    }
}

pub(super) enum CachedMeasurement {
    Empty {
        epoch: u32,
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
    ValidFull {
        epoch: u32,
        constraints: Constraints,
        measured: Box<MeasuredNode>,
        hold: CompactHold,
    },
    // The measurement the cache last let go of. It is never served for a
    // measure; it still says how the node last measured and preserves any
    // boxed hold allocation for the next measure.
    Retired {
        epoch: u32,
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
            | Self::ValidFull { epoch, .. }
            | Self::Retired { epoch, .. } => *epoch = value,
        }
    }

    pub(super) fn pack_valid(
        epoch: u32,
        constraints: Constraints,
        measured: MeasuredNode,
        hold: CompactHold,
        reuse: Option<Box<MeasuredNode>>,
    ) -> Self {
        match CompactMeasured::pack(measured, reuse) {
            CompactMeasured::Plain {
                size,
                content_offset,
            } => Self::ValidPlain {
                epoch,
                constraints,
                size,
                content_offset,
                hold,
            },
            CompactMeasured::Baselines {
                size,
                alignment_lines,
            } => Self::ValidBaselines {
                epoch,
                constraints,
                size,
                alignment_lines,
                hold,
            },
            CompactMeasured::Full(measured) => Self::ValidFull {
                epoch,
                constraints,
                measured,
                hold,
            },
        }
    }

    #[inline]
    pub(super) fn valid_size_and_hold(&self) -> Option<(Constraints, Size, Size, &CompactHold)> {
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
            } => Some((*constraints, *size, *size, hold)),
            Self::ValidFull {
                constraints,
                measured,
                hold,
                ..
            } => Some((
                *constraints,
                measured.size(),
                measured.size_for_parent(),
                hold,
            )),
            Self::Empty { .. } | Self::Retired { .. } => None,
        }
    }

    pub(super) fn valid(&self) -> Option<(Constraints, MeasuredNode, &CompactHold)> {
        match self {
            Self::ValidPlain {
                constraints,
                size,
                content_offset,
                hold,
                ..
            } => Some((
                *constraints,
                CompactMeasured::Plain {
                    size: *size,
                    content_offset: *content_offset,
                }
                .unpack(),
                hold,
            )),
            Self::ValidBaselines {
                constraints,
                size,
                alignment_lines,
                hold,
                ..
            } => Some((
                *constraints,
                CompactMeasured::Baselines {
                    size: *size,
                    alignment_lines: *alignment_lines,
                }
                .unpack(),
                hold,
            )),
            Self::ValidFull {
                constraints,
                measured,
                hold,
                ..
            } => Some((*constraints, **measured, hold)),
            Self::Empty { .. } | Self::Retired { .. } => None,
        }
    }

    #[inline]
    pub(super) fn held_alignment_lines(&self) -> Option<AlignmentLines> {
        match self {
            Self::ValidBaselines {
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
            | Self::ValidFull { constraints, .. } => Some(constraints),
            Self::Empty { .. } | Self::Retired { .. } => None,
        }
    }

    pub(super) fn valid_mut(
        &mut self,
    ) -> Option<(&mut Constraints, MeasuredNode, &mut CompactHold)> {
        match self {
            Self::ValidPlain {
                constraints,
                size,
                content_offset,
                hold,
                ..
            } => Some((
                constraints,
                CompactMeasured::Plain {
                    size: *size,
                    content_offset: *content_offset,
                }
                .unpack(),
                hold,
            )),
            Self::ValidBaselines {
                constraints,
                size,
                alignment_lines,
                hold,
                ..
            } => Some((
                constraints,
                CompactMeasured::Baselines {
                    size: *size,
                    alignment_lines: *alignment_lines,
                }
                .unpack(),
                hold,
            )),
            Self::ValidFull {
                constraints,
                measured,
                hold,
                ..
            } => Some((constraints, **measured, hold)),
            Self::Empty { .. } | Self::Retired { .. } => None,
        }
    }

    pub(super) fn take_boxes(
        &mut self,
    ) -> (u32, Option<Box<ConstraintsHold>>, Option<Box<MeasuredNode>>) {
        match std::mem::take(self) {
            Self::Empty {
                epoch,
                hold_box,
                measured_box,
            } => (epoch, hold_box, measured_box),
            Self::ValidPlain {
                epoch, mut hold, ..
            }
            | Self::ValidBaselines {
                epoch, mut hold, ..
            } => (epoch, hold.take_box(), None),
            Self::ValidFull {
                epoch,
                measured,
                mut hold,
                ..
            } => (epoch, hold.take_box(), Some(measured)),
            Self::Retired {
                epoch,
                measured,
                hold_box,
            } => (epoch, hold_box, measured.take_box()),
        }
    }
    pub(super) fn held(&self) -> Option<MeasuredNode> {
        if let Some((_, measured, _)) = self.valid() {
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
            Self::ValidPlain { .. } | Self::ValidBaselines { .. } | Self::ValidFull { .. }
        ) {
            let (epoch, measured, mut hold) = match std::mem::take(self) {
                Self::ValidPlain {
                    epoch,
                    size,
                    content_offset,
                    hold,
                    ..
                } => (
                    epoch,
                    CompactMeasured::Plain {
                        size,
                        content_offset,
                    },
                    hold,
                ),
                Self::ValidBaselines {
                    epoch,
                    size,
                    alignment_lines,
                    hold,
                    ..
                } => (
                    epoch,
                    CompactMeasured::Baselines {
                        size,
                        alignment_lines,
                    },
                    hold,
                ),
                Self::ValidFull {
                    epoch,
                    measured,
                    hold,
                    ..
                } => (epoch, CompactMeasured::Full(measured), hold),
                _ => return,
            };
            let hold_box = hold.take_box();
            *self = Self::Retired {
                epoch,
                measured,
                hold_box,
            };
        }
    }
}
