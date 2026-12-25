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
    #[inline]
    pub(super) fn reuses(self) -> bool {
        self != Self::Missed
    }
}
