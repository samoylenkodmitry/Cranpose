// Per-parent frame borrowed by children during a layout or intrinsics pass.

use std::{
    cell::Cell,
    rc::{Rc, Weak},
};

use cranpose_core::{NodeError, NodeId, NodeIdCell, collections::id_pages::IdPages};

use super::super::LayoutBuilderState;
use crate::{thread_state, widgets::nodes::LayoutParts};

const FRAME_INTRINSICS_PASS_BIT: u32 = 1 << 31;
const FRAME_BOUND_BIT: u32 = 1 << 30;
const FRAME_PLACED_Z_INDEX_MASK: u32 = !(FRAME_INTRINSICS_PASS_BIT | FRAME_BOUND_BIT);

pub(in crate::layout) struct LayoutChildFrame {
    // The node whose children the frame binds, which places them.
    pub(super) parent: NodeIdCell,
    // Bit 31: `ChildPass::Intrinsics`; bit 30: currently bound to a pass in
    // `UiThreadState::bound_layout_builders`; low 30 bits: how many children
    // have a nonzero z index as their records last placed or read it (while
    // nonzero, `UiThreadState::z_index_parent_parts` holds `Weak<LayoutParts>`).
    pass_and_z_index: Cell<u32>,
}

const _: () = assert!(
    size_of::<LayoutChildFrame>() <= 8,
    "LayoutChildFrame stays at most 8 B"
);

impl Drop for LayoutChildFrame {
    fn drop(&mut self) {
        let packed = self.pass_and_z_index.get();
        let bound = (packed & FRAME_BOUND_BIT) != 0;
        let has_z = (packed & FRAME_PLACED_Z_INDEX_MASK) != 0;
        if bound || has_z {
            let key = self.table_key();
            let parent = self.parent.get();
            let removed = thread_state::try_with(|state| {
                if bound && let Ok(mut builders) = state.bound_layout_builders.try_borrow_mut() {
                    builders.unbind(key);
                }
                if has_z
                    && let Some(parent) = parent
                    && let Ok(mut parents) = state.z_index_parent_parts.try_borrow_mut()
                {
                    return take_z_index_parent(&mut parents, parent);
                }
                None
            });
            drop(removed);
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

    pub(in crate::layout) fn bind(
        &self,
        builder: &Rc<LayoutBuilderState>,
        parent: NodeId,
        pass: ChildPass,
    ) {
        let packed = self.pass_and_z_index.get();
        let was_bound = (packed & FRAME_BOUND_BIT) != 0;
        let key = self.table_key();
        thread_state::with(|state| {
            let mut builders = state.bound_layout_builders.borrow_mut();
            if was_bound {
                builders.unbind(key);
            }
            builders.bind(key, builder);
        });
        let count = packed & FRAME_PLACED_Z_INDEX_MASK;
        let bit = if pass == ChildPass::Intrinsics {
            FRAME_INTRINSICS_PASS_BIT
        } else {
            0
        };
        self.pass_and_z_index.set(count | bit | FRAME_BOUND_BIT);
        self.parent.set(Some(parent));
    }

    #[inline]
    pub(super) fn builder(&self) -> Option<Rc<LayoutBuilderState>> {
        if (self.pass_and_z_index.get() & FRAME_BOUND_BIT) == 0 {
            return None;
        }
        let key = self.table_key();
        thread_state::with(|state| {
            state
                .bound_layout_builders
                .borrow()
                .builder(key)
                .map(Rc::clone)
        })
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
                if let Some(id) = self.parent.get() {
                    let weak = Some(Rc::downgrade(parent));
                    thread_state::with(|state| {
                        state
                            .z_index_parent_parts
                            .borrow_mut()
                            .insert_held(id.0, weak);
                    });
                }
            }
            PlacedZIndexChange::Removed if count == 0 => {
                let weak = self.parent.get().and_then(|id| {
                    thread_state::with(|state| {
                        take_z_index_parent(&mut state.z_index_parent_parts.borrow_mut(), id)
                    })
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

    pub(in crate::layout) fn unbind(&self) {
        let packed = self.pass_and_z_index.get();
        if (packed & FRAME_BOUND_BIT) == 0 {
            return;
        }
        self.pass_and_z_index.set(packed & !FRAME_BOUND_BIT);
        let key = self.table_key();
        thread_state::with(|state| {
            state.bound_layout_builders.borrow_mut().unbind(key);
        });
    }

    // Makes the frame, which no child's record holds, the frame of a new
    // node with the same parts.
    pub(in crate::layout) fn start_over(&self) {
        self.unbind();
        if self.has_z_index_children()
            && let Some(parent) = self.parent.get()
        {
            let removed = thread_state::with(|state| {
                take_z_index_parent(&mut state.z_index_parent_parts.borrow_mut(), parent)
            });
            drop(removed);
        }
        self.parent.set(None);
        self.pass_and_z_index.set(0);
    }

    pub(in crate::layout) fn record_error(&self, err: NodeError) {
        if (self.pass_and_z_index.get() & FRAME_BOUND_BIT) == 0 {
            return;
        }
        let key = self.table_key();
        thread_state::with(|state| {
            let builders = state.bound_layout_builders.borrow();
            if let Some(builder) = builders.builder(key) {
                builder.child_error.record(err);
            }
        });
    }
}

// Takes the parts that `parents` holds for `parent`, with no page made for
// an id that holds none.
fn take_z_index_parent(
    parents: &mut IdPages<Option<Weak<LayoutParts>>>,
    parent: NodeId,
) -> Option<Weak<LayoutParts>> {
    if parents.entry(parent.0).is_none_or(Option::is_none) {
        return None;
    }
    let mut taken = None;
    parents.update(parent.0, |entry| taken = entry.take());
    taken
}
