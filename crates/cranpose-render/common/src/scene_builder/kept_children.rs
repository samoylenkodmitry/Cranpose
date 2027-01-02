// The children of a container in a translate step: each child its node
// places now, paired with what the container held of it before the step.

use std::{iter::Peekable, ops::Range};

use cranpose_core::{MemoryApplier, NodeId, RecordId};
use cranpose_ui::LayoutNode;

use super::{
    PlacedGeometry, SnapshotChildren, child_identity,
    dirty_nodes::DirtyNodes,
    dirty_records::{DirtyTarget, dirty_target},
    placed_geometry_in,
    text_node::{draws_text_alone, text_alone},
};
use crate::{
    NodeUpdate,
    scene_store::{Item, ItemKind, OwnedLeaf, RecordKind, SceneStore},
};

// A child as the container held it before the step.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OldChild {
    Record(Item),
    // The leaf at this index among the container's owned leaves.
    Owned(u32),
}

// What a translated container does with the layer of a previous child it
// places.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum KeptChild {
    // The walk beneath the container brings the layer up to date.
    Left,
    // The layer follows the child's placement: the child was not dirty, it
    // only moved, which this step settles, or its layer properties or
    // draws changed, which the walk beneath settles.
    Moved,
    // The child, a label kept for new text or a new size, writes its text
    // into the layer where it now lies.
    Retexted,
}

pub(super) struct PlacedChild {
    pub(super) id: NodeId,
    pub(super) geometry: PlacedGeometry,
    // `None` for a child that enters.
    pub(super) old: Option<OldChild>,
    pub(super) kept: KeptChild,
}

#[derive(Default)]
pub(super) struct TranslateChildrenScratch {
    // Empty for children taken as they are.
    pub(super) placed_fresh: Vec<PlacedChild>,
    // Whether the step takes the children as they are, none of them read.
    pub(super) left: bool,
    // Whether a child of `placed_fresh` enters or is a kept label that takes
    // its text again: slices the store has not seen.
    pub(super) fresh_slices: bool,
    // Whether the container places all the children it held, in their order,
    // and no others.
    pub(super) in_order: bool,
    // Whether a kept leaf record asks for more than a move: the container may
    // own it now.
    pub(super) may_demote: bool,
    // Whether a kept owned leaf asks for more than a move.
    pub(super) leaves_changed: bool,
    // Whether a child that stays lies elsewhere now or takes its text again.
    pub(super) moves: bool,
    // The children the container held that its node places no more.
    pub(super) leaving: Vec<OldChild>,
    // The nodes of the children that stay but lie elsewhere among the others.
    out_of_order: Vec<NodeId>,
    // How many of `leaving` came back in the order they were passed.
    returned: usize,
    // Whether a child that stays did not lie ahead.
    searched_in_vain: bool,
    pub(super) leaving_owned_nodes: Vec<NodeId>,
}

impl TranslateChildrenScratch {
    // Takes the children of a container as they are, none of them read.
    pub(super) fn leave(&mut self) {
        self.placed_fresh.clear();
        self.left = true;
        self.fresh_slices = false;
        self.in_order = true;
        self.may_demote = false;
        self.leaves_changed = false;
        self.moves = false;
    }

    // Pairs the children the node places now, `fresh_children`, with those in
    // `children_range` of the items the container holds. `None` when the step
    // cannot keep them: the container must be lowered again.
    pub(super) fn pair(
        &mut self,
        applier: &MemoryApplier,
        held: HeldChildren<'_>,
        children_range: Range<usize>,
        fresh_children: SnapshotChildren<'_>,
        dirty_nodes: &mut DirtyNodes,
    ) -> Option<()> {
        self.left = false;
        let mut layouts = applier.typed_nodes::<LayoutNode>();
        let mut walk = held.in_range(children_range).peekable();
        let mut fresh_slices = false;
        let mut in_order = true;
        let mut may_demote = false;
        let mut leaves_changed = false;
        let mut moves = false;
        self.placed_fresh.clear();
        self.leaving.clear();
        self.out_of_order.clear();
        self.returned = 0;
        self.searched_in_vain = false;
        for id in (0..fresh_children.len()).filter_map(|index| fresh_children.get(index)) {
            let Some(geometry) = placed_geometry_in(&mut layouts, applier, id) else {
                continue;
            };
            let mut old = walk.next_if(|&child| held.node(child) == Some(id));
            if old.is_none() {
                in_order = false;
                old = self.find(held, &mut walk, id);
            }
            let mut kept = KeptChild::Left;
            if let Some(child) = old {
                let lay = held.geometry(child)?;
                kept = held.kept(child, id, lay.size == geometry.size, dirty_nodes)?;
                moves |= kept == KeptChild::Retexted || lay.position != geometry.position;
                if kept != KeptChild::Moved {
                    fresh_slices |= kept == KeptChild::Retexted;
                    match child {
                        OldChild::Record(item) => may_demote |= held.is_leaf(item),
                        OldChild::Owned(_) => leaves_changed = true,
                    }
                }
            } else {
                fresh_slices = true;
            }
            self.placed_fresh.push(PlacedChild {
                id,
                geometry,
                old,
                kept,
            });
        }
        self.leaving.extend(walk);
        if !self.leaving.is_empty() {
            in_order = false;
            self.settle_leaving(held)?;
        }
        self.fresh_slices = fresh_slices;
        self.in_order = in_order;
        self.may_demote = may_demote;
        self.leaves_changed = leaves_changed;
        self.moves = moves;
        Some(())
    }

    // The child of the node `id`, which the container does not hold next;
    // `None` for one that enters. `walk` goes on behind the child when it
    // lies ahead: those before it leave, unless the node places them later,
    // mostly in the order they had.
    #[inline(never)]
    fn find(
        &mut self,
        held: HeldChildren<'_>,
        walk: &mut Peekable<OldChildren<'_>>,
        id: NodeId,
    ) -> Option<OldChild> {
        if let Some(&child) = self.leaving.get(self.returned)
            && held.node(child) == Some(id)
        {
            self.returned += 1;
            self.out_of_order.push(id);
            return Some(child);
        }
        let child = held.child(id)?;
        // One search in vain walks all the children: it is the last.
        let ahead = if self.searched_in_vain {
            None
        } else {
            walk.clone().position(|held| held == child)
        };
        if let Some(ahead) = ahead {
            self.leaving.extend(walk.by_ref().take(ahead));
            walk.next();
        } else {
            self.searched_in_vain = true;
            self.out_of_order.push(id);
        }
        Some(child)
    }

    // Takes the children the node places out of order out of `leaving`.
    // `None` when a child that leaves has no node.
    #[inline(never)]
    fn settle_leaving(&mut self, held: HeldChildren<'_>) -> Option<()> {
        let Self {
            leaving,
            out_of_order,
            ..
        } = self;
        if leaving.len() == out_of_order.len() {
            leaving.clear();
            return Some(());
        }
        out_of_order.sort_unstable();
        let mut named = true;
        leaving.retain(|&child| match held.node(child) {
            Some(id) => out_of_order.binary_search(&id).is_err(),
            None => {
                named = false;
                true
            }
        });
        named.then_some(())
    }
}

// The items and the owned leaves of a container before the step.
#[derive(Clone, Copy)]
pub(super) struct HeldChildren<'a> {
    store: &'a SceneStore,
    container: RecordId,
    pub(super) items: &'a [Item],
    leaves: &'a [OwnedLeaf],
}

impl<'a> HeldChildren<'a> {
    pub(super) fn of(store: &'a SceneStore, container: RecordId) -> Self {
        Self {
            store,
            container,
            items: store.items(container),
            leaves: store.owned_leaves(container),
        }
    }

    // Where the children lie among the items: past the own draws before them,
    // up to those after them.
    pub(super) fn range(self) -> Range<usize> {
        let is_child = |item: &Item| {
            item.as_child()
                .is_some_and(|child| self.store.kind(child) != RecordKind::DrawGroup)
        };
        let first_owned = self.leaves.first().map(|leaf| leaf.item_start());
        let first = if first_owned == Some(0) {
            0
        } else {
            let first_record = self.items.iter().position(is_child);
            match (first_record, first_owned) {
                (Some(a), Some(b)) => a.min(b),
                (Some(a), None) | (None, Some(a)) => a,
                (None, None) => self.items.len(),
            }
        };
        let end_owned = self
            .leaves
            .last()
            .map(|leaf| leaf.item_start() + leaf.item_len());
        let end = if end_owned == Some(self.items.len()) {
            self.items.len()
        } else {
            let end_record = self.items.iter().rposition(is_child).map(|last| last + 1);
            match (end_record, end_owned) {
                (Some(a), Some(b)) => a.max(b),
                (Some(a), None) | (None, Some(a)) => a,
                (None, None) => first,
            }
        };
        first..end
    }

    fn in_range(self, range: Range<usize>) -> OldChildren<'a> {
        OldChildren {
            items: self.items,
            leaves: self.leaves,
            range,
            leaf: 0,
        }
    }

    #[inline]
    fn node(self, child: OldChild) -> Option<NodeId> {
        match child {
            OldChild::Record(item) => child_identity(self.store, item),
            OldChild::Owned(leaf) => Some(self.leaves[leaf as usize].node_id()),
        }
    }

    // The child of the node `id` among these.
    fn child(self, id: NodeId) -> Option<OldChild> {
        let target = dirty_target(self.store, id)?;
        (target.parent() == self.container).then_some(match target {
            DirtyTarget::Record { record, .. } => OldChild::Record(Item::child(record)),
            DirtyTarget::OwnedLeaf { leaf } => OldChild::Owned(leaf.slot),
        })
    }

    fn is_leaf(self, item: Item) -> bool {
        item.as_child()
            .is_some_and(|record| self.store.kind(record) == RecordKind::Leaf)
    }

    // Where the child's node lay before the step, and the size it had.
    #[inline]
    fn geometry(self, child: OldChild) -> Option<PlacedGeometry> {
        Some(match child {
            OldChild::Record(item) => {
                let record = item.as_child()?;
                PlacedGeometry {
                    position: self.store.origin_in_parent(record),
                    size: self.store.layer(record).size(),
                }
            }
            OldChild::Owned(leaf) => {
                let leaf = &self.leaves[leaf as usize];
                PlacedGeometry {
                    position: leaf.origin(),
                    size: leaf.size(),
                }
            }
        })
    }

    // Whether the child draws one text and nothing else.
    fn text_alone(self, child: OldChild) -> bool {
        match child {
            OldChild::Record(item) => item.as_child().is_some_and(|record| {
                if self.store.kind(record) == RecordKind::Leaf {
                    text_alone(self.store.items(record))
                } else {
                    draws_text_alone(self.store, record)
                }
            }),
            OldChild::Owned(leaf) => {
                let leaf = self.leaves[leaf as usize];
                leaf.item_len() == 1 && self.items[leaf.item_start()].kind() == ItemKind::Text
            }
        }
    }

    // What the step does with `child` of the node `id`, which still has the
    // size it had when it `fits`. `None` when it does not and no update named
    // the node.
    #[inline]
    fn kept(
        self,
        child: OldChild,
        id: NodeId,
        fits: bool,
        dirty_nodes: &mut DirtyNodes,
    ) -> Option<KeptChild> {
        let mut none = None;
        let update = dirty_nodes.update_of(id).unwrap_or(&mut none);
        Some(match *update {
            None if !fits => return None,
            None => KeptChild::Moved,
            Some(NodeUpdate::Moved | NodeUpdate::MovedLayer) if !fits => {
                *update = Some(NodeUpdate::Content);
                KeptChild::Left
            }
            Some(NodeUpdate::Moved) => {
                *update = None;
                KeptChild::Moved
            }
            // The child moves with the others; the walk beneath the container
            // then gives it its new layer properties or draws where it now lies.
            Some(NodeUpdate::Layer | NodeUpdate::Draws) if fits => KeptChild::Moved,
            // A guard of an or-pattern is compiled once for each update.
            Some(update)
                if matches!(update, NodeUpdate::Content | NodeUpdate::Resized)
                    && self.text_alone(child) =>
            {
                KeptChild::Retexted
            }
            Some(_) => KeptChild::Left,
        })
    }
}

// The children a container holds in `range` of its items, in their order.
#[derive(Clone)]
struct OldChildren<'a> {
    items: &'a [Item],
    leaves: &'a [OwnedLeaf],
    range: Range<usize>,
    leaf: u32,
}

impl Iterator for OldChildren<'_> {
    type Item = OldChild;

    #[inline]
    fn next(&mut self) -> Option<OldChild> {
        if let Some(leaf) = self.leaves.get(self.leaf as usize)
            && (leaf.item_start() == self.range.start || self.range.is_empty())
        {
            self.range.start += leaf.item_len();
            self.leaf += 1;
            return Some(OldChild::Owned(self.leaf - 1));
        }
        self.range
            .next()
            .map(|index| OldChild::Record(self.items[index]))
    }
}
