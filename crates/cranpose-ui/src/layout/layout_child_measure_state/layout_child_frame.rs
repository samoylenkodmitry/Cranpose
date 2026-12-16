// Per-parent frame borrowed by children during a layout or intrinsics pass.

use std::{
    cell::Cell,
    rc::{Rc, Weak},
};

use cranpose_core::{NodeError, NodeId, NodeIdCell};

use super::{super::LayoutBuilderState, read_cell};
use crate::widgets::nodes::LayoutParts;

const FRAME_INTRINSICS_PASS_BIT: u32 = 1 << 31;
const FRAME_PLACED_Z_INDEX_MASK: u32 = !FRAME_INTRINSICS_PASS_BIT;

pub(in crate::layout) struct LayoutChildFrame {
    pub(super) builder: Cell<Option<Rc<LayoutBuilderState>>>,
    // The node whose children the frame binds, which places them.
    pub(super) parent: NodeIdCell,
    // Bit 31: `ChildPass::Intrinsics`; low 31 bits: how many children have a
    // nonzero z index as their records last placed or read it.
    pass_and_z_index: Cell<u32>,
    // The parts of the parent, whose layout state notes whether it placed
    // a child with a z index.
    parent_parts: Weak<LayoutParts>,
}

const _: () = assert!(
    size_of::<LayoutChildFrame>() <= 24,
    "LayoutChildFrame stays at most 24 B"
);

// What a node binds its children for.
#[derive(Clone, Copy)]
pub(super) enum PlacedZIndexChange {
    Added,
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
    pub(in crate::layout) fn new(parent_parts: Weak<LayoutParts>) -> Self {
        Self {
            builder: Cell::new(None),
            parent: NodeIdCell::new(None),
            pass_and_z_index: Cell::new(0),
            parent_parts,
        }
    }

    pub(in crate::layout) fn bind(
        &self,
        builder: &Rc<LayoutBuilderState>,
        parent: NodeId,
        pass: ChildPass,
    ) {
        self.builder.set(Some(Rc::clone(builder)));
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
    pub(super) fn update_placed_z_index(&self, change: PlacedZIndexChange) {
        let packed = self.pass_and_z_index.get();
        let count = match change {
            PlacedZIndexChange::Added => (packed & FRAME_PLACED_Z_INDEX_MASK) + 1,
            PlacedZIndexChange::Removed => (packed & FRAME_PLACED_Z_INDEX_MASK) - 1,
        };
        self.pass_and_z_index
            .set((packed & FRAME_INTRINSICS_PASS_BIT) | count);
        if count <= 1
            && let Some(parent) = self.parent_parts.upgrade()
        {
            parent
                .layout_state()
                .set_places_children_with_z_index(count > 0);
        }
    }

    pub(in crate::layout) fn measures(&self) -> bool {
        (self.pass_and_z_index.get() & FRAME_INTRINSICS_PASS_BIT) == 0
    }

    pub(in crate::layout) fn unbind(&self) {
        self.builder.take();
    }

    // Makes the frame, which no child's record holds, the frame of a new
    // node with the same parts.
    pub(in crate::layout) fn start_over(&self) {
        self.unbind();
        self.parent.set(None);
        self.pass_and_z_index.set(0);
    }

    pub(in crate::layout) fn record_error(&self, err: NodeError) {
        read_cell(&self.builder, |builder| {
            if let Some(builder) = builder.as_ref() {
                builder.child_error.record(err);
            }
        });
    }
}
