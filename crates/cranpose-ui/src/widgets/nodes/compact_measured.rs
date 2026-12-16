use cranpose_ui_layout::AlignmentLines;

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
