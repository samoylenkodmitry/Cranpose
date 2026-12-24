use cranpose_ui_layout::AlignmentLines;

use super::MeasuredNode;
use crate::{
    modifier::{Point, Size},
    widgets::nodes::{HoldUse, LayoutParts, NodeCache, WatchedHold},
};

// What a parent's policy reads of a child's measurement under constraints that
// stay the same: the size, the offset it places the child by, and the
// baselines once somebody has read them.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ForParent {
    size: Size,
    offset: Point,
    alignment_lines: Option<AlignmentLines>,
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
        let cache = child.cache();
        cache.watch_hold(parent);
        Some(Self {
            size: measured.size,
            offset: measured.offset,
            alignment_lines: cache.holds_all_lines().then_some(measured.alignment_lines),
        })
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
        let same_size = self.size == measured.size;
        let reads_the_same = (same_size || !parent.size)
            && self.offset == measured.offset
            && self
                .alignment_lines
                .is_none_or(|lines| lines == measured.alignment_lines);
        if !reads_the_same {
            KeptFor::Nothing
        } else if !parent.hold || (same_size && hold == WatchedHold::Stays) {
            KeptFor::Held
        } else {
            KeptFor::Own
        }
    }
}
