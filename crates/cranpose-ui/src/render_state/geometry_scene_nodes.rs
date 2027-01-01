//! The nodes whose geometry a layout pass changed, as the scene takes them.

use cranpose_core::NodeId;

use super::noted_scene_nodes::NotedSceneNodes;

// Layout records both lists between takes. The scene drains them together.
pub(super) struct PendingGeometry {
    take: u64,
    reshaped: NotedSceneNodes<NodeId>,
    moved: NotedSceneNodes<MovedSceneNode>,
}

impl Default for PendingGeometry {
    fn default() -> Self {
        Self {
            take: 1,
            reshaped: NotedSceneNodes::default(),
            moved: NotedSceneNodes::default(),
        }
    }
}

impl PendingGeometry {
    pub(super) fn take_into(&mut self, output: &mut GeometrySceneNodes) {
        self.reshaped.take_into(&mut output.reshaped);
        self.moved.take_into(&mut output.moved);
        self.take += 1;
    }

    pub(super) fn trim(&mut self) {
        self.reshaped.trim(self.take);
        self.moved.trim(self.take);
    }
}

/// The nodes whose geometry a layout pass changed, by what the scene redoes
/// for them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GeometrySceneNodes {
    /// Nodes that changed size or were placed anew: the scene draws them
    /// again.
    pub reshaped: Vec<NodeId>,
    /// Nodes that moved in their parent: the scene moves what it drew for
    /// them, unless they are also reshaped or drawn again.
    pub moved: Vec<MovedSceneNode>,
    /// Nodes the pass found placed and left unplaced: what the scene drew
    /// for them leaves it.
    pub unplaced: Vec<NodeId>,
}

/// A node a layout pass moved, with the node whose placement put it there:
/// its nearest ancestor that is not virtual, the parent of its layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MovedSceneNode {
    /// The node that moved.
    pub node: NodeId,
    /// The node that placed it; `None` for a root.
    pub placer: Option<NodeId>,
}

impl GeometrySceneNodes {
    /// Clears a completed pass and returns its resize and move lists to
    /// layout. Changes recorded during routing stay pending.
    pub fn recycle(&mut self, context: &super::AppContext) {
        let mut pending = context.state.geometry.borrow_mut();
        if !self.reshaped.is_empty() {
            // A fixed batch can fill the list exactly. Keep that fit.
            // A partial batch of animated sizes can vary as pixels round.
            let count = self.reshaped.len();
            if count < self.reshaped.capacity() {
                self.reshaped.reserve(count / 8);
            }
            pending.reshaped.recycle(&mut self.reshaped);
        }
        if !self.moved.is_empty() {
            pending.moved.recycle(&mut self.moved);
        }
        self.unplaced.clear();
    }

    /// Whether the pass changed no node's geometry.
    pub fn is_empty(&self) -> bool {
        self.reshaped.is_empty() && self.moved.is_empty() && self.unplaced.is_empty()
    }
}

pub(super) const GEOMETRY_NOTES_SUPPRESSED_BIT: u8 = 1 << 0;
pub(super) const GEOMETRY_NOTES_NOTED_BIT: u8 = 1 << 1;
const GEOMETRY_NOTES_SUPPRESSED_AND_NOTED: u8 =
    GEOMETRY_NOTES_SUPPRESSED_BIT | GEOMETRY_NOTES_NOTED_BIT;

/// Suspends per-node geometry scene note recording while every surface owes a
/// whole-tree scene build, keeping only a dirty flag for the pass.
pub struct GeometrySceneNotesGuard<'a> {
    context: &'a super::AppContext,
    previous: u8,
}

impl<'a> GeometrySceneNotesGuard<'a> {
    pub(super) fn enter(context: &'a super::AppContext) -> Self {
        let previous = context
            .state
            .geometry_notes_mode
            .replace(GEOMETRY_NOTES_SUPPRESSED_BIT);
        Self { context, previous }
    }

    fn restore_mode(&self) -> bool {
        let mode = self.context.state.geometry_notes_mode.get();
        let noted = (mode & GEOMETRY_NOTES_NOTED_BIT) != 0;
        let carry = if noted && (self.previous & GEOMETRY_NOTES_SUPPRESSED_BIT) != 0 {
            GEOMETRY_NOTES_NOTED_BIT
        } else {
            0
        };
        self.context
            .state
            .geometry_notes_mode
            .set(self.previous | carry);
        noted
    }

    /// Ends suppression and reports whether any node noted a geometry change.
    pub fn finish(self) -> bool {
        let noted = self.restore_mode();
        std::mem::forget(self);
        noted
    }
}

impl Drop for GeometrySceneNotesGuard<'_> {
    fn drop(&mut self) {
        let _noted = self.restore_mode();
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "geometry note suppression guard lives beside GeometrySceneNodes"
)]
impl super::AppContext {
    /// Suspends per-node geometry scene note recording for a pass whose
    /// surfaces all owe a full scene build.
    pub fn suppress_geometry_scene_notes(&self) -> GeometrySceneNotesGuard<'_> {
        GeometrySceneNotesGuard::enter(self)
    }

    #[inline]
    pub(super) fn note_geometry_if_suppressed(&self) -> bool {
        let mode = self.state.geometry_notes_mode.get();
        if mode == GEOMETRY_NOTES_SUPPRESSED_AND_NOTED {
            return true;
        }
        if (mode & GEOMETRY_NOTES_SUPPRESSED_BIT) != 0 {
            self.state
                .geometry_notes_mode
                .set(mode | GEOMETRY_NOTES_NOTED_BIT);
            return true;
        }
        false
    }

    pub(crate) fn record_geometry_scene_node(&self, node_id: NodeId) {
        if !self.note_geometry_if_suppressed() {
            self.state.geometry.borrow_mut().reshaped.push(node_id);
        }
    }

    #[inline]
    pub(crate) fn note_geometry_scene_node(&self, node_id: NodeId) {
        if !self.note_geometry_if_suppressed() {
            self.note_geometry_scene_node_unsuppressed(node_id);
        }
    }

    #[inline(never)]
    fn note_geometry_scene_node_unsuppressed(&self, node_id: NodeId) {
        let pending = &mut *self.state.geometry.borrow_mut();
        pending.reshaped.note(node_id, pending.take);
    }

    #[inline]
    pub(crate) fn record_moved_scene_node(&self, node_id: NodeId, placer: Option<NodeId>) {
        if !self.note_geometry_if_suppressed() {
            self.record_moved_scene_node_unsuppressed(node_id, placer);
        }
    }

    #[inline(never)]
    fn record_moved_scene_node_unsuppressed(&self, node_id: NodeId, placer: Option<NodeId>) {
        let pending = &mut *self.state.geometry.borrow_mut();
        pending.moved.note(
            MovedSceneNode {
                node: node_id,
                placer,
            },
            pending.take,
        );
    }
}
