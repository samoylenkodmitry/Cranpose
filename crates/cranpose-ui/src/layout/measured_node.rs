//! What the measure of a node gives to its parent.

use cranpose_ui_layout::AlignmentLines;

use super::apparent_size::Centered;
use crate::modifier::{Point, Size};

// The size of a measured node itself, beside the one that its parent sees. 32
// bits wide, as the fields of `MeasuredNode`: a copy of it has no padding to
// move on its own.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[repr(u32)]
pub(crate) enum OwnSize {
    #[default]
    AsSeen,
    // The parent sees another one: none of a window root, and the nearest one
    // that keeps the constraints of a node that breaks them.
    InLayoutState,
}

// What a parent sees of a node that it measured.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct MeasuredNode {
    pub(crate) size: Size,
    pub(crate) offset: Point,
    pub(crate) alignment_lines: AlignmentLines,
    pub(crate) own_size: OwnSize,
}

impl MeasuredNode {
    // The node on the size that its parent sees.
    pub(super) fn centered(mut self, centered: Centered) -> Self {
        self.offset.x += centered.offset.x;
        self.offset.y += centered.offset.y;
        self.alignment_lines = self.alignment_lines.translated(centered.offset.y);
        self.size = centered.size;
        self.own_size = OwnSize::InLayoutState;
        self
    }

    pub(crate) fn size(&self) -> Size {
        self.size
    }
}
