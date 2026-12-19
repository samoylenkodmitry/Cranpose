// Per-parent frame borrowed by children during a layout or intrinsics pass.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{NodeId, NodeIdCell};

use crate::{thread_state, widgets::nodes::LayoutParts};

const FRAME_INTRINSICS_PASS_BIT: u32 = 1 << 31;
const FRAME_PLACED_Z_INDEX_MASK: u32 = !FRAME_INTRINSICS_PASS_BIT;

pub(in crate::layout) struct LayoutChildFrame {
    // The node whose children the frame binds, which places them.
    pub(super) parent: NodeIdCell,
    // Bit 31: `ChildPass::Intrinsics`; low 31 bits: how many children have a
    // nonzero z index as their records last placed or read it (while
    // nonzero, `UiThreadState::z_index_parent_parts` holds `Weak<LayoutParts>`).
    pass_and_z_index: Cell<u32>,
}

const _: () = assert!(
    size_of::<LayoutChildFrame>() <= 8,
    "LayoutChildFrame stays at most 8 B"
);

impl Drop for LayoutChildFrame {
    fn drop(&mut self) {
        if self.has_z_index_children() {
            let key = self.table_key();
            let _: Option<()> = thread_state::try_with(|state| {
                if let Ok(mut map) = state.z_index_parent_parts.try_borrow_mut() {
                    map.remove(&key);
                }
            });
        }
    }
}

// What a node binds its children for.
#[derive(Clone, Copy)]
pub(super) enum PlacedZIndexChange<'a> {
    Added(Option<&'a Rc<LayoutParts>>),
    Removed,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::layout) enum ChildPass {
    // A measure of the node, which records how it read each child, for a
    // later keep of its measurement.
    #[default]
    Measure,
    // An intrinsic size of the node, which its parent asks: the record of
    // the node's last measure stays as it was.
    Intrinsics,
}

impl LayoutChildFrame {
    pub(in crate::layout) fn new() -> Self {
        Self {
            parent: NodeIdCell::new(None),
            pass_and_z_index: Cell::new(0),
        }
    }

    #[inline]
    fn table_key(&self) -> usize {
        std::ptr::from_ref(self) as usize
    }

    #[inline]
    pub(in crate::layout) fn has_z_index_children(&self) -> bool {
        (self.pass_and_z_index.get() & FRAME_PLACED_Z_INDEX_MASK) != 0
    }

    pub(in crate::layout) fn bind(&self, parent: NodeId, pass: ChildPass) {
        let count = self.pass_and_z_index.get() & FRAME_PLACED_Z_INDEX_MASK;
        let bit = if pass == ChildPass::Intrinsics {
            FRAME_INTRINSICS_PASS_BIT
        } else {
            0
        };
        self.pass_and_z_index.set(count | bit);
        self.parent.set(Some(parent));
    }

    // Updates the count of placed children with a nonzero z-index.
    // The parent's layout state notes when the count leaves or reaches 0.
    pub(super) fn update_placed_z_index(&self, change: PlacedZIndexChange<'_>) {
        let packed = self.pass_and_z_index.get();
        let prev = packed & FRAME_PLACED_Z_INDEX_MASK;
        let count = match change {
            PlacedZIndexChange::Added(_) => prev + 1,
            PlacedZIndexChange::Removed => prev - 1,
        };
        self.pass_and_z_index
            .set((packed & !FRAME_PLACED_Z_INDEX_MASK) | count);
        match change {
            PlacedZIndexChange::Added(Some(parent)) if count == 1 => {
                parent.layout_state().set_places_children_with_z_index(true);
                let key = self.table_key();
                let weak = Rc::downgrade(parent);
                thread_state::with(|state| {
                    state.z_index_parent_parts.borrow_mut().insert(key, weak);
                });
            }
            PlacedZIndexChange::Removed if count == 0 => {
                let key = self.table_key();
                let weak = thread_state::with(|state| {
                    state.z_index_parent_parts.borrow_mut().remove(&key)
                });
                if let Some(parent) = weak.and_then(|weak| weak.upgrade()) {
                    parent
                        .layout_state()
                        .set_places_children_with_z_index(false);
                }
            }
            _ => {}
        }
    }

    pub(in crate::layout) fn measures(&self) -> bool {
        (self.pass_and_z_index.get() & FRAME_INTRINSICS_PASS_BIT) == 0
    }

    // Makes the frame, which no child's record holds, the frame of a new
    // node with the same parts.
    pub(in crate::layout) fn start_over(&self) {
        if self.has_z_index_children() {
            let key = self.table_key();
            thread_state::with(|state| {
                state.z_index_parent_parts.borrow_mut().remove(&key);
            });
        }
        self.parent.set(None);
        self.pass_and_z_index.set(0);
    }
}
