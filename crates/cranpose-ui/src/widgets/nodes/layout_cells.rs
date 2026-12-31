//! A layout node's layout state as layout writes it: one cell a field, so a
//! write takes no borrow of the whole state.

use std::cell::Cell;

use cranpose_core::NodeId;

use super::layout_state::{
    ChildPlacement, LayoutState, PLACEMENT_PASS_MASK, STATE_ORDINAL1_FILLS_NODE_BIT,
    STATE_PLACED_BIT, STATE_RARE_CELLS_BIT, STATE_Z_INDEX_PLACER_BIT, count_z_index_placer,
};
use crate::{
    modifier::{
        Point, Size,
        coordinator_rect::{decode_inset_q16, encode_inset_q16},
    },
    render_state::AppContext,
    thread_state,
};

#[inline]
fn pack_offset_q16(offset: Point) -> Option<u32> {
    let x = encode_inset_q16(offset.x)?;
    let y = encode_inset_q16(offset.y)?;
    Some(u32::from(x) | (u32::from(y) << 16))
}

#[inline]
fn unpack_offset_q16(packed: u32) -> Point {
    let x = decode_inset_q16((packed & 0xffff) as u16);
    let y = decode_inset_q16((packed >> 16) as u16);
    Point { x, y }
}

// Coordinator geometry outcome and optional leaf z-index-placer clear passed
// into `LayoutCells::commit_measured_geometry`.
#[derive(Clone, Copy)]
pub(crate) struct MeasuredGeometryCommit {
    pub(crate) moved: bool,
    pub(crate) ordinal_one_fills: bool,
    pub(crate) clear_z_placer: bool,
}

// The size a node measured and where its parent placed it.
// Common non-negative Q16 content offsets with zero z_index stay inline in
// 24 B; negative/fractional offsets or nonzero z_index spill to the thread's
// sparse `rare_layout_cells` table.
#[derive(Default)]
pub(crate) struct LayoutCells {
    size: Cell<Size>,
    position: Cell<Point>,
    content_offset_q16: Cell<u32>,
    // Bit 31: placed, bit 30: places_children_with_z_index,
    // bit 29: has rare (offset, z_index) entry,
    // bit 28: coordinator ordinal 1 fills the node's own stored size,
    // bits 0..28: cleared_in_pass.
    state: Cell<u32>,
}

const _: () = assert!(
    size_of::<LayoutCells>() <= 24,
    "LayoutCells stays at most 24 B"
);

impl Drop for LayoutCells {
    fn drop(&mut self) {
        if (self.state.get() & STATE_RARE_CELLS_BIT) != 0 {
            let key = self.table_key();
            let _: Option<()> = thread_state::try_with(|state| {
                if let Ok(mut map) = state.rare_layout_cells.try_borrow_mut() {
                    map.remove(&key);
                }
            });
        }
    }
}

impl LayoutCells {
    #[inline]
    fn table_key(&self) -> usize {
        std::ptr::from_ref(self) as usize
    }

    #[inline]
    pub(crate) fn has_rare(&self) -> bool {
        (self.state.get() & STATE_RARE_CELLS_BIT) != 0
    }

    #[cold]
    #[inline(never)]
    fn rare_values(&self) -> (Point, f32) {
        let key = self.table_key();
        thread_state::with(|state| {
            state
                .rare_layout_cells
                .borrow()
                .get(&key)
                .copied()
                .unwrap_or_default()
        })
    }

    fn store_offset_and_z(&self, offset: Point, z_index: f32) {
        if z_index.to_bits() == 0
            && let Some(packed) = pack_offset_q16(offset)
        {
            self.content_offset_q16.set(packed);
            if self.has_rare() {
                let key = self.table_key();
                thread_state::with(|state| {
                    state.rare_layout_cells.borrow_mut().remove(&key);
                });
                self.state.set(self.state.get() & !STATE_RARE_CELLS_BIT);
            }
            return;
        }
        let key = self.table_key();
        thread_state::with(|state| {
            state
                .rare_layout_cells
                .borrow_mut()
                .insert(key, (offset, z_index));
        });
        self.state.set(self.state.get() | STATE_RARE_CELLS_BIT);
    }

    // The state as a reader outside layout sees it.
    pub(crate) fn snapshot(&self) -> LayoutState {
        LayoutState {
            size: self.size.get(),
            position: self.position.get(),
            content_offset: self.content_offset(),
            z_index: self.z_index(),
            state: self.state.get() & !(STATE_RARE_CELLS_BIT | STATE_ORDINAL1_FILLS_NODE_BIT),
        }
    }

    #[inline]
    pub(crate) fn ordinal_one_fills_size(&self, node_size: Size) -> bool {
        if (self.state.get() & STATE_ORDINAL1_FILLS_NODE_BIT) == 0 {
            return false;
        }
        let stored = self.size.get();
        stored.width.to_bits() == node_size.width.to_bits()
            && stored.height.to_bits() == node_size.height.to_bits()
    }

    #[inline]
    pub(crate) fn clear_ordinal_one_fills_node(&self) {
        let current = self.state.get();
        if (current & STATE_ORDINAL1_FILLS_NODE_BIT) != 0 {
            self.state.set(current & !STATE_ORDINAL1_FILLS_NODE_BIT);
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
        if self.has_rare() {
            return self.rare_values().0;
        }
        let packed = self.content_offset_q16.get();
        if packed == 0 {
            Point::default()
        } else {
            unpack_offset_q16(packed)
        }
    }

    pub(crate) fn is_placed(&self) -> bool {
        (self.state.get() & STATE_PLACED_BIT) != 0
    }

    #[inline]
    pub(crate) fn z_index(&self) -> f32 {
        if self.has_rare() {
            self.rare_values().1
        } else {
            0.0
        }
    }

    pub(crate) fn places_children_with_z_index(&self) -> bool {
        (self.state.get() & STATE_Z_INDEX_PLACER_BIT) != 0
    }

    // Writes the content offset of node `node_id`, reporting an actual
    // change to the semantics tree.
    #[inline]
    pub(crate) fn set_content_offset(&self, node_id: Option<NodeId>, offset: Point) {
        if !self.has_rare() {
            let prev_packed = self.content_offset_q16.get();
            if prev_packed == 0 && offset.x.to_bits() == 0 && offset.y.to_bits() == 0 {
                return;
            }
            if let Some(packed) = pack_offset_q16(offset) {
                if prev_packed != packed {
                    self.content_offset_q16.set(packed);
                    self.clear_ordinal_one_fills_node();
                    self.note_semantics_change(node_id);
                }
                return;
            }
        }
        self.set_content_offset_slow(node_id, offset);
    }

    #[cold]
    #[inline(never)]
    fn set_content_offset_slow(&self, node_id: Option<NodeId>, offset: Point) {
        let (prev_offset, z_index) = if self.has_rare() {
            self.rare_values()
        } else {
            (unpack_offset_q16(self.content_offset_q16.get()), 0.0)
        };
        if prev_offset != offset {
            self.store_offset_and_z(offset, z_index);
            self.clear_ordinal_one_fills_node();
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
            self.size.set(size);
            self.clear_ordinal_one_fills_node();
            if let Some(id) = node_id {
                self.note_geometry_change(id, context);
                context.semantics_layout.record(id);
            }
        }
    }

    // Commits the measured size, coordinator geometry flags, and optional leaf
    // z-index-placer clear in one `state` read and at most one `state` write.
    #[inline]
    pub(crate) fn commit_measured_geometry(
        &self,
        node_id: NodeId,
        prev_size: Size,
        size: Size,
        commit: MeasuredGeometryCommit,
        context: &AppContext,
    ) {
        let mut current = self.state.get();
        if commit.clear_z_placer && (current & STATE_Z_INDEX_PLACER_BIT) != 0 {
            self.update_places_children_with_z_index(current, false);
            current &= !STATE_Z_INDEX_PLACER_BIT;
        }
        let next = if commit.ordinal_one_fills {
            current | STATE_ORDINAL1_FILLS_NODE_BIT
        } else {
            current & !STATE_ORDINAL1_FILLS_NODE_BIT
        };
        if next != current {
            self.state.set(next);
        }
        if prev_size != size {
            self.size.set(size);
            context.note_geometry_scene_node(node_id);
            context.semantics_layout.record(node_id);
        } else if commit.moved {
            context.note_geometry_scene_node(node_id);
        }
    }

    #[inline]
    pub(crate) fn set_places_children_with_z_index(&self, places: bool) {
        let current = self.state.get();
        let was = (current & STATE_Z_INDEX_PLACER_BIT) != 0;
        if was != places {
            self.update_places_children_with_z_index(current, places);
        }
    }

    #[cold]
    #[inline(never)]
    fn update_places_children_with_z_index(&self, current: u32, places: bool) {
        let next = if places {
            current | STATE_Z_INDEX_PLACER_BIT
        } else {
            current & !STATE_Z_INDEX_PLACER_BIT
        };
        self.state.set(next);
        count_z_index_placer(places);
    }

    // Makes the cells those of a node layout has not reached yet.
    pub(crate) fn start_over(&self) {
        self.size.take();
        self.position.take();
        self.content_offset_q16.set(0);
        if self.has_rare() {
            let key = self.table_key();
            thread_state::with(|state| {
                state.rare_layout_cells.borrow_mut().remove(&key);
            });
        }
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
        if !self.has_rare() && z_index.to_bits() == 0 {
            return;
        }
        let (offset, prev_z) = if self.has_rare() {
            self.rare_values()
        } else {
            (unpack_offset_q16(self.content_offset_q16.get()), 0.0)
        };
        if prev_z.to_bits() == z_index.to_bits() {
            return;
        }
        self.store_offset_and_z(offset, z_index);
        if let Some(id) = node_id {
            crate::schedule_z_order_change(id);
        }
    }

    #[inline]
    fn place_fast_or(
        &self,
        node_id: Option<NodeId>,
        position: Point,
        placer: Option<NodeId>,
        context: &AppContext,
        existing: fn(&Self, u32, Option<NodeId>, Point, Option<NodeId>, &AppContext),
    ) {
        let current = self.state.get();
        if (current & !STATE_ORDINAL1_FILLS_NODE_BIT) == 0 {
            self.position.set(position);
            self.state.set(current | STATE_PLACED_BIT);
            if let Some(id) = node_id {
                context.semantics_layout.record(id);
                self.note_geometry_change(id, context);
            }
            return;
        }
        existing(self, current, node_id, position, placer, context);
    }

    // Writes the placed position of node `node_id` and marks it placed,
    // self-reporting to the scene phase of `context`, the node's app
    // context, an actual move, and a placement of a node the scene does not
    // draw: one the running pass did not find placed. A move is reported
    // apart, with `placer`, the node whose placement put the node there, so
    // the scene can keep what it drew for the node. Both changes go to the
    // semantics log of `context` too.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn place(
        &self,
        node_id: Option<NodeId>,
        position: Point,
        placer: Option<NodeId>,
        context: &AppContext,
    ) {
        self.place_fast_or(node_id, position, placer, context, Self::place_existing);
    }

    // Places `node_id` at `position` with z-index 0, skipping the rare-table
    // check when the state word already shows no rare cells.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn place_zero_z(
        &self,
        node_id: Option<NodeId>,
        position: Point,
        placer: Option<NodeId>,
        context: &AppContext,
    ) {
        self.place_fast_or(
            node_id,
            position,
            placer,
            context,
            Self::place_existing_zero_z,
        );
    }

    #[cold]
    #[inline(never)]
    fn place_existing_zero_z(
        &self,
        current: u32,
        node_id: Option<NodeId>,
        position: Point,
        placer: Option<NodeId>,
        context: &AppContext,
    ) {
        self.place_existing(current, node_id, position, placer, context);
        if self.has_rare() {
            self.set_z_index(node_id, 0.0);
        }
    }

    #[cold]
    #[inline(never)]
    fn place_existing(
        &self,
        current: u32,
        node_id: Option<NodeId>,
        position: Point,
        placer: Option<NodeId>,
        context: &AppContext,
    ) {
        let was_placed = (current & STATE_PLACED_BIT) != 0;
        // A node the running pass cleared while it was placed changes
        // nothing the scene draws by being placed again, and its clear
        // noted it to the semantics log in this pass.
        let newly_placed = if was_placed {
            false
        } else {
            let cleared_in = current & PLACEMENT_PASS_MASK;
            cleared_in == 0 || !context.placement_pass().restore(cleared_in)
        };
        let moved = self.position.replace(position) != position;
        if !moved && was_placed {
            return;
        }
        if !was_placed {
            self.state.set(current | STATE_PLACED_BIT);
        }
        if let Some(id) = node_id {
            if newly_placed {
                context.semantics_layout.record(id);
                self.note_geometry_change(id, context);
            } else if moved {
                context.semantics_layout.record(id);
                context.record_moved_scene_node(id, placer);
            }
        }
    }

    // Clears the placed flag of node `node_id` in the running layout pass of
    // `context`. Until its parent places it again the pass counts the node
    // unplaced, and the pass names it to the scene phase if it ends that way.
    #[cfg_attr(not(target_os = "espidf"), inline)]
    pub(crate) fn clear_placed(&self, node_id: Option<NodeId>, context: &AppContext) {
        let current = self.state.get();
        if (current & STATE_PLACED_BIT) == 0 {
            return;
        }
        let pass = context.placement_pass().clear(node_id);
        self.state.set(
            (current
                & (STATE_Z_INDEX_PLACER_BIT
                    | STATE_RARE_CELLS_BIT
                    | STATE_ORDINAL1_FILLS_NODE_BIT))
                | (pass & PLACEMENT_PASS_MASK),
        );
        self.note_semantics_change(node_id);
    }

    #[inline]
    pub(crate) fn note_semantics_change(&self, node_id: Option<NodeId>) {
        if let Some(id) = node_id {
            crate::semantics_layout_log::record_layout_change(id);
        }
    }
}
