use cranpose_ui_layout::AlignmentLines;

use super::MeasuredNode;
use crate::{
    modifier::{Point, Size},
    widgets::nodes::{HoldUse, LayoutParts, NodeCache, WatchedHold},
};

// What a parent's policy reads of a child's measurement under constraints that
// stay the same: the size and the baselines, and the offset it places the
// child by.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ForParent {
    size: Size,
    offset: Point,
    alignment_lines: AlignmentLines,
}

// What of a parent's measurement comes from its children.
#[derive(Clone, Copy)]
pub(super) struct FromChildren {
    // A child of another size changes the measurement.
    size: bool,
    // The other constraints for which it holds come from theirs.
    hold: bool,
}

impl FromChildren {
    pub(super) const ALL: Self = Self {
        size: true,
        hold: true,
    };

    #[inline]
    pub(super) fn of(parent: &NodeCache) -> Self {
        Self {
            size: !parent.ignores_child_sizes(),
            hold: !parent.holds_alone(),
        }
    }
}

// The constraints for which a parent's measurement stays good once a changed
// child measured again, the fewest first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum KeptFor {
    Nothing,
    // The ones it was made under. Under others, for which it held, the child
    // may measure differently now.
    Own,
    // All those for which it held.
    Held,
}

impl ForParent {
    // What the last measurement of `child` gave its parent. The child's cache
    // tells from here on whether it still holds for the same constraints, if
    // the parent has use for that.
    #[inline]
    pub(super) fn watch(child: &LayoutParts, parent: HoldUse) -> Option<Self> {
        let measured = child.held_measurement()?;
        child.cache().watch_hold(parent);
        Some(Self::of(&measured))
    }

    #[inline]
    fn of(measured: &MeasuredNode) -> Self {
        Self {
            size: measured.size,
            offset: measured.offset,
            alignment_lines: measured.alignment_lines,
        }
    }

    // What stays of the parent's measurement with `measured` in place of
    // this and `hold` of what the child held for.
    #[inline]
    pub(super) fn keeps(
        &self,
        measured: &MeasuredNode,
        hold: WatchedHold,
        parent: FromChildren,
    ) -> KeptFor {
        let now = Self::of(measured);
        let same_size = self.size == now.size;
        let reads_the_same = (same_size || !parent.size)
            && self.offset == now.offset
            && self.alignment_lines.first_baseline() == now.alignment_lines.first_baseline()
            && self.alignment_lines.last_baseline() == now.alignment_lines.last_baseline();
        if !reads_the_same {
            KeptFor::Nothing
        } else if !parent.hold || (same_size && hold == WatchedHold::Stays) {
            KeptFor::Held
        } else {
            KeptFor::Own
        }
    }
}
