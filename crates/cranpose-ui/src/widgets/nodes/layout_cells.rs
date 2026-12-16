//! A layout node's layout state as layout writes it: one cell a field, so a
//! write takes no borrow of the whole state.

use std::cell::Cell;

use cranpose_core::NodeId;

use super::layout_state::{
    ChildPlacement, LayoutState, PLACEMENT_PASS_MASK, STATE_PLACED_BIT, STATE_Z_INDEX_PLACER_BIT,
    count_z_index_placer,
};
use crate::{
    modifier::{Point, Size},
    render_state::AppContext,
};

// The size a node measured and where its parent placed it.
#[derive(Default)]
pub(crate) struct LayoutCells {
    size: Cell<Size>,
    position: Cell<Point>,
    content_offset: Cell<Point>,
    z_index: Cell<f32>,
    // Bit 31: placed, bit 30: places_children_with_z_index, bits 0..30: cleared_in_pass.
    state: Cell<u32>,
}

const _: () = assert!(
    size_of::<LayoutCells>() <= 32,
    "LayoutCells stays at most 32 B"
);

impl LayoutCells {
    // The state as a reader outside layout sees it.
    pub(crate) fn snapshot(&self) -> LayoutState {
        LayoutState {
            size: self.size.get(),
            position: self.position.get(),
            content_offset: self.content_offset.get(),
            z_index: self.z_index.get(),
            state: self.state.get(),
        }
    }

    pub(crate) fn size(&self) -> Size {
        self.size.get()
    }

    pub(crate) fn position(&self) -> Point {
        self.position.get()
    }

    #[inline]
    pub(crate) fn content_offset(&self) -> Point {
        self.content_offset.get()
    }

    pub(crate) fn is_placed(&self) -> bool {
        (self.state.get() & STATE_PLACED_BIT) != 0
    }

    pub(crate) fn z_index(&self) -> f32 {
        self.z_index.get()
    }

    pub(crate) fn places_children_with_z_index(&self) -> bool {
        (self.state.get() & STATE_Z_INDEX_PLACER_BIT) != 0
    }

    // Writes the content offset of node `node_id`, reporting an actual
    // change to the semantics tree.
    pub(crate) fn set_content_offset(&self, node_id: Option<NodeId>, offset: Point) {
        if self.content_offset.get() != offset {
            self.content_offset.set(offset);
            self.note_semantics_change(node_id);
        }
    }

    // Notes to the scene phase of `context` that the layout pass changed the
    // geometry of this node, `node_id`.
    #[inline]
    pub(crate) fn note_geometry_change(&self, node_id: NodeId, context: &AppContext) {
        context.note_geometry_scene_node(node_id);
    }

    // Writes the measured size of node `node_id`, self-reporting an actual
    // change to the scene phase of `context`, the node's app context.
    #[inline]
    pub(crate) fn set_size(&self, node_id: Option<NodeId>, size: Size, context: &AppContext) {
        if self.size.get() != size {
            if let Some(id) = node_id {
                self.note_geometry_change(id, context);
            }
            self.size.set(size);
            self.note_semantics_change(node_id);
        }
    }

    pub(crate) fn set_places_children_with_z_index(&self, places: bool) {
        let current = self.state.get();
        let was = (current & STATE_Z_INDEX_PLACER_BIT) != 0;
        if was != places {
            let next = if places {
                current | STATE_Z_INDEX_PLACER_BIT
            } else {
                current & !STATE_Z_INDEX_PLACER_BIT
            };
            self.state.set(next);
            count_z_index_placer(places);
        }
    }

    // Makes the cells those of a node layout has not reached yet.
    pub(crate) fn start_over(&self) {
        let Self {
            size,
            position,
            content_offset,
            z_index,
            state: _,
        } = self;
        size.take();
        position.take();
        content_offset.take();
        z_index.take();
        self.set_places_children_with_z_index(false);
        self.state.set(0);
    }

    // Places node `node_id` where `at` says, with its z index.
    pub(crate) fn place_child(
        &self,
        node_id: Option<NodeId>,
        at: ChildPlacement,
        placer: Option<NodeId>,
        context: &AppContext,
    ) {
        self.place(node_id, at.position, placer, context);
        self.set_z_index(node_id, at.z_index);
    }

    // Sets the z index the parent placed node `node_id` with. A change
    // reorders the node among its siblings, which its parent's layer holds.
    pub(crate) fn set_z_index(&self, node_id: Option<NodeId>, z_index: f32) {
        if self.z_index.replace(z_index).to_bits() == z_index.to_bits() {
            return;
        }
        if let Some(id) = node_id {
            crate::schedule_z_order_change(id);
        }
    }

    // Writes the placed position of node `node_id` and marks it placed,
    // self-reporting to the scene phase of `context`, the node's app
    // context, an actual move, and a placement of a node the scene does not
    // draw: one the running pass did not find placed. A move is reported
    // apart, with `placer`, the node whose placement put the node there, so
    // the scene can keep what it drew for the node.
    pub(crate) fn place(
        &self,
        node_id: Option<NodeId>,
        position: Point,
        placer: Option<NodeId>,
        context: &AppContext,
    ) {
        let current = self.state.get();
        let was_placed = (current & STATE_PLACED_BIT) != 0;
        // A node the running pass cleared while it was placed changes
        // nothing the scene draws by being placed again.
        let newly_placed = !was_placed
            && !context
                .placement_pass()
                .restore(current & PLACEMENT_PASS_MASK);
        let moved = self.position.replace(position) != position;
        if let Some(id) = node_id {
            if newly_placed {
                self.note_geometry_change(id, context);
            } else if moved {
                context.record_moved_scene_node(id, placer);
            }
        }
        if moved || !was_placed {
            self.state.set(current | STATE_PLACED_BIT);
            self.note_semantics_change(node_id);
        }
    }

    // Clears the placed flag of node `node_id` at the start of a layout pass
    // of `context`. Until its parent places it again the pass counts the
    // node unplaced, and the pass names it to the scene phase if it ends
    // that way.
    pub(crate) fn clear_placed(&self, node_id: Option<NodeId>, context: &AppContext) {
        let current = self.state.get();
        if (current & STATE_PLACED_BIT) == 0 {
            return;
        }
        let pass = context.placement_pass().clear(node_id);
        self.state
            .set((current & STATE_Z_INDEX_PLACER_BIT) | (pass & PLACEMENT_PASS_MASK));
        self.note_semantics_change(node_id);
    }

    #[inline]
    pub(crate) fn note_semantics_change(&self, node_id: Option<NodeId>) {
        if let Some(id) = node_id {
            crate::semantics_layout_log::record_layout_change(id);
        }
    }
}
