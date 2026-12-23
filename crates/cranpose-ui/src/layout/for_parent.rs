use cranpose_ui_layout::AlignmentLines;

use super::MeasuredNode;
use crate::modifier::{Point, Size};

// What a parent's policy reads of a child's measurement under constraints that
// stay the same: the size and the baselines, and the offset it places the
// child by.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ForParent {
    size: Size,
    offset: Point,
    alignment_lines: AlignmentLines,
}

impl ForParent {
    pub(super) fn of(measured: &MeasuredNode) -> Self {
        Self {
            size: measured.own_size_for_parent(),
            offset: measured.offset,
            alignment_lines: measured.alignment_lines_for_parent(),
        }
    }

    /// Whether a parent's policy, reading `other` in place of this, would
    /// lay its children out the same.
    pub(super) fn same_as(&self, other: &Self) -> bool {
        self.size == other.size && self.same_but_size(other)
    }

    /// Whether `other` reads the same as this but for its size.
    pub(super) fn same_but_size(&self, other: &Self) -> bool {
        self.offset == other.offset
            && self.alignment_lines.first_baseline() == other.alignment_lines.first_baseline()
            && self.alignment_lines.last_baseline() == other.alignment_lines.last_baseline()
    }
}
