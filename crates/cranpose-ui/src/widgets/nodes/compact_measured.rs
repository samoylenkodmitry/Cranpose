use cranpose_ui_layout::AlignmentLines;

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
