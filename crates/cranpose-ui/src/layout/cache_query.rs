use cranpose_core::Node;
use cranpose_ui_layout::Constraints;

use super::MeasuredNode;
use crate::widgets::nodes::{LayoutNode, LayoutParts};

// What the measure of a node asks of the node's measurement cache before it
// measures. A parent that asked the cache for the same constraints and missed
// passes `Missed`: the cache, the size and the constraints are the same at
// the visit, so neither ask can find a measurement there.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CacheQuery {
    // Keep the measurement while only nodes below changed, else reuse one
    // that holds for the constraints.
    Ask,
    // Reuse alone: the walk over the changed children refused the keep.
    Reuse,
    Missed,
}

impl CacheQuery {
    // The measurement of a node whose own inputs did not change since it
    // measured at `constraints`, from a cache no older than `cache_floor`:
    // only nodes below it are dirty.
    pub(super) fn measurement_to_keep(
        self,
        node: &LayoutNode,
        parts: &LayoutParts,
        constraints: Constraints,
        cache_floor: u32,
    ) -> Option<MeasuredNode> {
        let dirt = parts.cache().dirt();
        if self != Self::Ask || dirt.measure || dirt.layout || node.is_virtual() {
            return None;
        }
        (parts.cache().epoch() >= cache_floor)
            .then(|| parts.cached_measurement(constraints))
            .flatten()
    }

    pub(super) fn reuses(self) -> bool {
        self != Self::Missed
    }
}
