//! A layout node's layout state as layout writes it: one cell a field, so a
//! write takes no borrow of the whole state.

use std::cell::Cell;

use cranpose_core::NodeId;

use super::layout_state::{
    ChildPlacement, LayoutState, PLACEMENT_PASS_MASK, STATE_PLACED_BIT, STATE_RARE_CELLS_BIT,
    STATE_Z_INDEX_PLACER_BIT, count_z_index_placer,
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
    // bit 29: has rare (offset, z_index) entry, bits 0..29: cleared_in_pass.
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
    fn has_rare(&self) -> bool {
        (self.state.get() & STATE_RARE_CELLS_BIT) != 0
    }

    #[inline]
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
            state: self.state.get() & !STATE_RARE_CELLS_BIT,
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
    // change to the semantics log of `context`, the node's app context.
    #[inline]
    pub(crate) fn set_content_offset(
        &self,
        node_id: Option<NodeId>,
        offset: Point,
        context: &AppContext,
    ) {
        if !self.has_rare() {
            let prev_packed = self.content_offset_q16.get();
            if prev_packed == 0 && offset.x.to_bits() == 0 && offset.y.to_bits() == 0 {
                return;
            }
            if let Some(packed) = pack_offset_q16(offset) {
                if prev_packed != packed {
                    self.content_offset_q16.set(packed);
                    note_layout_change(node_id, context);
                }
                return;
            }
        }
        self.set_content_offset_slow(node_id, offset, context);
    }

    #[cold]
    #[inline(never)]
    fn set_content_offset_slow(
        &self,
        node_id: Option<NodeId>,
        offset: Point,
        context: &AppContext,
    ) {
        let (prev_offset, z_index) = if self.has_rare() {
            self.rare_values()
        } else {
            (unpack_offset_q16(self.content_offset_q16.get()), 0.0)
        };
        if prev_offset != offset {
            self.store_offset_and_z(offset, z_index);
            note_layout_change(node_id, context);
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
            note_layout_change(node_id, context);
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

    // Writes the placed position of node `node_id` and marks it placed,
    // self-reporting to the scene phase and the semantics log of `context`,
    // the node's app context, an actual move, and a placement of a node the
    // scene does not draw: one the running pass did not find placed. A move
    // is reported apart, with `placer`, the node whose placement put the
    // node there, so the scene can keep what it drew for the node.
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
            if crate::semantics_layout_log::any_armed() && (moved || newly_placed) {
                note_layout_change(node_id, context);
            }
        }
    }

    // Clears the placed flag of node `node_id` at the start of a layout pass
    // of `context`. Until its parent places it again the pass counts the
    // node unplaced, and the pass names it to the scene phase and the
    // semantics log if it ends that way.
    pub(crate) fn clear_placed(&self, node_id: Option<NodeId>, context: &AppContext) {
        let current = self.state.get();
        if (current & STATE_PLACED_BIT) == 0 {
            return;
        }
        let pass = context.placement_pass().clear(node_id);
        self.state.set(
            (current & (STATE_Z_INDEX_PLACER_BIT | STATE_RARE_CELLS_BIT))
                | (pass & PLACEMENT_PASS_MASK),
        );
    }
}

// Notes to the semantics log of `context` that layout changed node
// `node_id`: a pass holds the context, so a node costs no thread-local read.
#[inline]
fn note_layout_change(node_id: Option<NodeId>, context: &AppContext) {
    if crate::semantics_layout_log::any_armed()
        && let Some(id) = node_id
    {
        context.semantics_layout.record(id);
    }
}
