// The children of a container in a translate step: each child its node
// places now, paired with what the container held of it before the step.

use std::ops::Range;

use cranpose_core::{MemoryApplier, NodeId, RecordId, collections::map::HashMap};
use cranpose_ui::{LayoutNode, Point, Size};

use super::{
    PlacedGeometry, SnapshotChildren, child_identity, placed_geometry_in,
    text_node::{draws_text_alone, text_alone},
};
use crate::{
    NodeUpdate,
    scene_store::{Item, ItemKind, OwnedLeaf, RecordKind, SceneStore},
};

// A child as the container held it before the step.
#[derive(Clone, Copy)]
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
    pub(super) placed_fresh: Vec<PlacedChild>,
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
    // Every child the container held, once they are out of order.
    held: HeldIndex,
    pub(super) leaving_owned_nodes: Vec<NodeId>,
}

impl TranslateChildrenScratch {
    // Pairs the children the node places now, `fresh_children`, with those
    // `container` holds in `children_range` of its items. `None` when the
    // step cannot keep them: the container must be lowered again.
    pub(super) fn pair(
        &mut self,
        applier: &MemoryApplier,
        (store, container, children_range): (&SceneStore, RecordId, Range<usize>),
        fresh_children: SnapshotChildren<'_>,
        dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
    ) -> Option<()> {
        let mut layouts = applier.typed_nodes::<LayoutNode>();
        let held = HeldChildren::of(store, container);
        let mut next = held.in_range(children_range.clone());
        let mut fresh_slices = false;
        let mut in_order = true;
        let mut may_demote = false;
        let mut leaves_changed = false;
        let mut moves = false;
        self.placed_fresh.clear();
        for id in (0..fresh_children.len()).filter_map(|index| fresh_children.get(index)) {
            let Some(geometry) = placed_geometry_in(&mut layouts, applier, id) else {
                continue;
            };
            let mut old = None;
            if in_order {
                old = next.next().filter(|&child| held.is(child, id));
                if old.is_none() {
                    in_order = false;
                    let paired = self.placed_fresh.len();
                    self.held.fill(held, children_range.clone(), paired)?;
                }
            }
            if !in_order {
                old = self.held.find(id);
            }
            let mut kept = KeptChild::Left;
            if let Some(child) = old {
                kept = held.kept(child, (id, geometry.size), dirty_nodes)?;
                moves |= kept == KeptChild::Retexted || !held.lies_at(child, geometry.position);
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
        if in_order && next.next().is_some() {
            in_order = false;
            let paired = self.placed_fresh.len();
            self.held.fill(held, children_range, paired)?;
        }
        self.fresh_slices = fresh_slices;
        self.in_order = in_order;
        self.may_demote = may_demote;
        self.leaves_changed = leaves_changed;
        self.moves = moves;
        Some(())
    }

    // The children the container held that its node places no more.
    pub(super) fn leaving(&self) -> impl Iterator<Item = OldChild> {
        let held: &[HeldChild] = if self.in_order {
            &[]
        } else {
            &self.held.children
        };
        held.iter()
            .filter_map(|held| (!held.kept).then_some(held.child))
    }
}

const MATCH_SEARCHES: usize = 16;

struct HeldChild {
    id: NodeId,
    child: OldChild,
    // Whether the node still places it.
    kept: bool,
}

// The children a container held, found by their nodes in the order the node
// places them now.
#[derive(Default)]
struct HeldIndex {
    children: Vec<HeldChild>,
    // The smallest and the largest of their nodes: most children that enter
    // are newer than both.
    lowest: NodeId,
    highest: NodeId,
    // Where the next child is looked for first.
    cursor: usize,
    searches: usize,
    // Filled past `MATCH_SEARCHES` searches.
    index_by_id: HashMap<NodeId, usize>,
}

impl HeldIndex {
    // Takes in the children `held` has in `range`, the first `paired` of
    // which came in order. `None` when one of them has no node.
    #[inline(never)]
    fn fill(&mut self, held: HeldChildren<'_>, range: Range<usize>, paired: usize) -> Option<()> {
        let (mut lowest, mut highest) = (NodeId(usize::MAX), NodeId(0));
        self.children.clear();
        for child in held.in_range(range) {
            let id = held.node(child)?;
            lowest = lowest.min(id);
            highest = highest.max(id);
            let kept = self.children.len() < paired;
            self.children.push(HeldChild { id, child, kept });
        }
        self.lowest = lowest;
        self.highest = highest;
        self.cursor = paired;
        self.searches = 0;
        self.index_by_id.clear();
        Some(())
    }

    // The child of the node `id`, which stays; `None` for one that enters.
    #[inline(never)]
    fn find(&mut self, id: NodeId) -> Option<OldChild> {
        let next = self.children.get(self.cursor);
        let index = if next.is_some_and(|held| held.id == id) {
            self.cursor
        } else if id < self.lowest || id > self.highest {
            return None;
        } else if self.searches < MATCH_SEARCHES {
            self.searches += 1;
            self.children.iter().position(|held| held.id == id)?
        } else {
            if self.index_by_id.is_empty() {
                let children = self.children.iter().enumerate();
                self.index_by_id
                    .extend(children.map(|(index, held)| (held.id, index)));
            }
            *self.index_by_id.get(&id)?
        };
        self.cursor = index + 1;
        let held = &mut self.children[index];
        held.kept = true;
        Some(held.child)
    }
}

// The items and the owned leaves of a container before the step.
#[derive(Clone, Copy)]
struct HeldChildren<'a> {
    store: &'a SceneStore,
    items: &'a [Item],
    leaves: &'a [OwnedLeaf],
}

impl<'a> HeldChildren<'a> {
    fn of(store: &'a SceneStore, container: RecordId) -> Self {
        Self {
            store,
            items: store.items(container),
            leaves: store.owned_leaves(container),
        }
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

    // Whether `child` is the child of the node `id`.
    #[inline]
    fn is(self, child: OldChild, id: NodeId) -> bool {
        self.node(child) == Some(id)
    }

    fn is_leaf(self, item: Item) -> bool {
        item.as_child()
            .is_some_and(|record| self.store.kind(record) == RecordKind::Leaf)
    }

    // The size the child's node took before the step.
    #[inline]
    fn size(self, child: OldChild) -> Option<Size> {
        match child {
            OldChild::Record(item) => Some(self.store.layer(item.as_child()?).size()),
            OldChild::Owned(leaf) => Some(self.leaves[leaf as usize].size()),
        }
    }

    // Whether the child's node lay at `position` before the step.
    #[inline]
    fn lies_at(self, child: OldChild, position: Point) -> bool {
        match child {
            OldChild::Record(item) => item
                .as_child()
                .is_some_and(|record| self.store.origin_in_parent(record) == position),
            OldChild::Owned(leaf) => self.leaves[leaf as usize].origin() == position,
        }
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

    // What the step does with `child`, whose node `id` takes `size` now.
    // `None` when the child changed its size and no update named it.
    #[inline]
    fn kept(
        self,
        child: OldChild,
        (id, size): (NodeId, Size),
        dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
    ) -> Option<KeptChild> {
        let fits = size == self.size(child)?;
        Some(match dirty_nodes.get_mut(&id) {
            None if !fits => return None,
            None => KeptChild::Moved,
            Some(kind @ (NodeUpdate::Moved | NodeUpdate::MovedLayer)) if !fits => {
                *kind = NodeUpdate::Content;
                KeptChild::Left
            }
            Some(NodeUpdate::Moved) => {
                dirty_nodes.remove(&id);
                KeptChild::Moved
            }
            // The child moves with the others; the walk beneath the container
            // then gives it its new layer properties or draws where it now lies.
            Some(NodeUpdate::Layer | NodeUpdate::Draws) if fits => KeptChild::Moved,
            Some(NodeUpdate::Content) if self.text_alone(child) => KeptChild::Retexted,
            Some(_) => KeptChild::Left,
        })
    }
}

// The children a container holds in `range` of its items, in their order.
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
