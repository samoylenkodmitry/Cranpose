//! Where a layout node's parent placed it and what size it measured, and
//! the placement bookkeeping of a layout pass.

use std::cell::{Cell, RefCell};

use cranpose_core::{NodeId, collections::growth_slack::GrowthSlack};

use crate::modifier::{Point, Size};

/// The running layout pass and how many placed nodes it has cleared and not
/// placed again yet: the nodes it unplaces, unless their parents place them
/// before it ends. Ids start past 0, the pass a node no pass cleared names.
pub(super) const PLACEMENT_PASS_MASK: u32 = (1 << 28) - 1;
pub(super) const STATE_PLACED_BIT: u32 = 1 << 31;
pub(super) const STATE_Z_INDEX_PLACER_BIT: u32 = 1 << 30;
pub(super) const STATE_RARE_CELLS_BIT: u32 = 1 << 29;
pub(super) const STATE_ORDINAL1_FILLS_NODE_BIT: u32 = 1 << 28;

pub(crate) struct PlacementPass {
    id: Cell<u32>,
    unplaced: Cell<usize>,
    // The placed nodes the pass cleared, placed again or not: its end looks
    // for the unplaced among them, and not through the whole tree.
    cleared: RefCell<Vec<NodeId>>,
    // The nodes the passes since the scene phase last took them left
    // unplaced.
    left_unplaced: RefCell<Vec<NodeId>>,
}

impl PlacementPass {
    pub(crate) const fn new() -> Self {
        Self {
            id: Cell::new(1),
            unplaced: Cell::new(0),
            cleared: RefCell::new(Vec::new()),
            left_unplaced: RefCell::new(Vec::new()),
        }
    }

    /// Starts the placement bookkeeping of a layout pass.
    pub(crate) fn begin(&self) {
        let next = self.id.get().wrapping_add(1) & PLACEMENT_PASS_MASK;
        self.id.set(if next == 0 { 1 } else { next });
        self.unplaced.set(0);
        self.cleared.borrow_mut().clear();
    }

    // Gives back the room a burst of cleared or unplaced nodes took.
    pub(crate) fn trim(&self) {
        self.cleared.borrow_mut().trim_growth_slack();
        self.left_unplaced.borrow_mut().trim_growth_slack();
    }

    // The placed nodes the running pass cleared, for its end to read and
    // give back with `keep_cleared`.
    pub(crate) fn take_cleared(&self) -> Vec<NodeId> {
        std::mem::take(&mut *self.cleared.borrow_mut())
    }

    pub(crate) fn keep_cleared(&self, cleared: Vec<NodeId>) {
        *self.cleared.borrow_mut() = cleared;
    }

    // Keeps `nodes`, which the running pass left unplaced, for the scene
    // phase.
    pub(crate) fn keep_unplaced(&self, nodes: &[NodeId]) {
        self.left_unplaced.borrow_mut().extend_from_slice(nodes);
    }

    // Moves the nodes the passes left unplaced since the last take into
    // `output`, dropping what `output` held.
    pub(crate) fn take_unplaced(&self, output: &mut Vec<NodeId>) {
        output.clear();
        std::mem::swap(&mut *self.left_unplaced.borrow_mut(), output);
    }

    pub(crate) fn recycle_unplaced(&self, mut nodes: Vec<NodeId>) {
        let mut pending = self.left_unplaced.borrow_mut();
        if pending.is_empty() && pending.capacity() < nodes.capacity() {
            nodes.clear();
            *pending = nodes;
        }
    }

    /// The running pass, when it has left a node unplaced that it found placed.
    pub(crate) fn with_unplaced_nodes(&self) -> Option<u32> {
        (self.unplaced.get() > 0).then(|| self.id.get())
    }

    // Counts placed node `node_id`, which the running pass cleared, and
    // returns the pass.
    pub(super) fn clear(&self, node_id: Option<NodeId>) -> u32 {
        self.unplaced.set(self.unplaced.get() + 1);
        if let Some(node_id) = node_id {
            self.cleared.borrow_mut().push(node_id);
        }
        self.id.get()
    }

    /// Whether a node cleared in pass `cleared_in` was cleared by the running
    /// pass, which then counts it placed again.
    pub(super) fn restore(&self, cleared_in: u32) -> bool {
        let restored = cleared_in == self.id.get();
        if restored {
            self.unplaced.set(self.unplaced.get().saturating_sub(1));
        }
        restored
    }
}

/// The measured size and placed position that a layout node kept from its latest layout pass.
#[derive(Clone, Copy, Debug, Default)]
pub struct LayoutState {
    pub(super) size: Size,
    pub(super) position: Point,
    pub(super) content_offset: Point,
    pub(super) z_index: f32,
    // Bit 31: placed, bit 30: places_children_with_z_index, bits 0..30: cleared_in_pass.
    pub(super) state: u32,
}

// Where a parent placed a child: its position in the parent, and the z
// index the placement gave it among its siblings.
#[derive(Clone, Copy, Default)]
pub(crate) struct ChildPlacement {
    pub(super) position: Point,
    pub(super) z_index: f32,
}

impl ChildPlacement {
    pub(crate) fn new(position: Point, z_index: f32) -> Self {
        Self { position, z_index }
    }
}

impl LayoutState {
    /// Returns the measured size, in logical pixels.
    pub fn size(&self) -> Size {
        self.size
    }

    /// Returns the placed position relative to the parent, in logical pixels.
    pub fn position(&self) -> Point {
        self.position
    }

    /// Offset of the content box relative to the node origin (e.g. due to
    /// padding).
    pub fn content_offset(&self) -> Point {
        self.content_offset
    }

    /// The same state placed at the origin: what a window root's own scene
    /// starts from, since the position its parent gave it belongs to the
    /// parent's window.
    pub fn at_origin(mut self) -> Self {
        self.position = Point::default();
        self
    }

    /// Returns whether layout has placed the node.
    pub fn is_placed(&self) -> bool {
        (self.state & STATE_PLACED_BIT) != 0
    }

    /// The z index the node's parent last placed it with. It adds to the
    /// node's `Modifier::z_index` to order the node among its siblings.
    pub fn z_index(&self) -> f32 {
        self.z_index
    }

    /// Whether the node's last placement gave one of its children a z index
    /// other than 0: the scene then orders the children by z index.
    pub fn places_children_with_z_index(&self) -> bool {
        (self.state & STATE_Z_INDEX_PLACER_BIT) != 0
    }

    // Whether `pass` found this node placed and left it unplaced.
    pub(crate) fn unplaced_in(&self, pass: u32) -> bool {
        !self.is_placed() && (self.state & PLACEMENT_PASS_MASK) == pass
    }
}

// Counts a layout node whose last placement gave a child a z index among the
// thread's reasons to order siblings, when `places`, or takes it out.
pub(super) fn count_z_index_placer(places: bool) {
    crate::thread_state::cells(|cells| {
        let reasons = &cells.z_order_reasons;
        reasons.set(if places {
            reasons.get() + 1
        } else {
            reasons.get().saturating_sub(1)
        });
    });
}
