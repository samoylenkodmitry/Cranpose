//! What the measure of a node left: its size, and where it and its content go.

use cranpose_ui_layout::{AlignmentLines, Constraints};

use super::apparent_size::{Centered, apparent_size};
use crate::modifier::{Point, Size};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct MeasuredNode {
    pub(crate) size: Size,
    pub(crate) offset: Point,
    pub(crate) content_offset: Point,
    pub(crate) alignment_lines: AlignmentLines,
    pub(crate) window_root: bool,
}

impl MeasuredNode {
    pub(super) fn new(size: Size, offset: Point, content_offset: Point) -> Self {
        Self {
            size,
            offset,
            content_offset,
            alignment_lines: AlignmentLines::default(),
            window_root: false,
        }
    }

    pub(super) fn with_window_root(mut self, window_root: bool) -> Self {
        self.window_root = window_root;
        self
    }

    pub(super) fn with_alignment_lines(mut self, alignment_lines: AlignmentLines) -> Self {
        self.alignment_lines = alignment_lines;
        self
    }

    pub(super) fn centered(mut self, centered: Centered) -> Self {
        self.offset.x += centered.offset.x;
        self.offset.y += centered.offset.y;
        self.alignment_lines = self.alignment_lines.translated(centered.offset.y);
        self
    }

    pub(crate) fn alignment_lines_for_parent(&self) -> AlignmentLines {
        if self.window_root {
            AlignmentLines::default()
        } else {
            self.alignment_lines
        }
    }

    // The size that a parent sees of the node measured under `constraints`.
    #[inline]
    pub(super) fn size_for_parent(&self, constraints: Constraints) -> Size {
        if self.window_root {
            Size::new(0.0, 0.0)
        } else {
            apparent_size(self.size, constraints)
        }
    }

    pub(crate) fn own_size_for_parent(&self) -> Size {
        if self.window_root {
            Size::new(0.0, 0.0)
        } else {
            self.size
        }
    }

    pub(crate) fn size(&self) -> Size {
        self.size
    }
}
