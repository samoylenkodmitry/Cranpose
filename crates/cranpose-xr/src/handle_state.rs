//! The state of a hand's pointer with respect to a panel's move or resize handle.

/// What a hand's pointer is doing with a panel's move or resize handle in a frame.
///
/// [`XrFrame::handle`](crate::XrFrame::handle) reports this state for each hand so an app knows
/// when a hand points at a handle or holds one before the panel crosses the drag slop and emits
/// a move or resize event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandleState {
    /// The hand's ray points at a move or resize handle and no press is active on it.
    Hovered,
    /// The hand pressed a move or resize handle and holds it, before the panel has moved past
    /// the drag slop.
    Pressed,
    /// The hand has moved a panel past the drag slop and is carrying it by its move handle.
    Carrying,
    /// The hand has resized a panel past the drag slop and is resizing it by its corner handle.
    Resizing,
}

impl HandleState {
    /// Whether the hand holds a handle in this frame (`Pressed`, `Carrying`, or `Resizing`),
    /// as opposed to hovering over it.
    pub const fn is_held(self) -> bool {
        !matches!(self, Self::Hovered)
    }
}
