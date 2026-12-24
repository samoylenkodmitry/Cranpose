// The children of a container in a translate step: each child its node
// places now, paired with what the container held of it before the step.

use std::ops::Range;

use cranpose_core::{MemoryApplier, NodeId, RecordId, collections::map::HashMap};
use cranpose_ui::{LayoutNode, Rect};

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
    // Whether a kept record, and whether a kept owned leaf, asks for more
    // than a move.
    pub(super) records_changed: bool,
    pub(super) leaves_changed: bool,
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
        collect_placed_fresh(applier, fresh_children, &mut self.placed_fresh);
        let held = HeldChildren::of(store, container);
        let mut next = held.in_range(children_range.clone());
        let mut fresh_slices = false;
        let mut in_order = true;
        let mut records_changed = false;
        let mut leaves_changed = false;
        for (index, placed) in self.placed_fresh.iter_mut().enumerate() {
            let mut old = None;
            if in_order {
                old = next.next().filter(|&child| held.is(child, placed.id));
                if old.is_none() {
                    in_order = false;
                    self.held.fill(held, children_range.clone(), index)?;
                }
            }
            if !in_order {
                old = self.held.find(placed.id);
            }
            let Some(child) = old else {
                fresh_slices = true;
                continue;
            };
            placed.old = old;
            placed.kept = held.kept(child, placed, dirty_nodes)?;
            if placed.kept != KeptChild::Moved {
                fresh_slices |= placed.kept == KeptChild::Retexted;
                match child {
                    OldChild::Record(_) => records_changed = true,
                    OldChild::Owned(_) => leaves_changed = true,
                }
            }
        }
        if in_order && next.next().is_some() {
            in_order = false;
            self.held
                .fill(held, children_range, self.placed_fresh.len())?;
        }
        self.fresh_slices = fresh_slices;
        self.in_order = in_order;
        self.records_changed = records_changed;
        self.leaves_changed = leaves_changed;
        Some(())
    }

    // The children the container held that its node places no more.
    pub(super) fn leaving(&self) -> impl Iterator<Item = OldChild> {
        let held = if self.in_order {
            0
        } else {
            self.held.children.len()
        };
        let children = self.held.children[..held].iter();
        children
            .zip(&self.held.kept)
            .filter_map(|(&child, &kept)| (!kept).then_some(child))
    }
}

const MATCH_SEARCHES: usize = 16;

// The children a container held, found by their nodes in the order the node
// places them now.
#[derive(Default)]
struct HeldIndex {
    children: Vec<OldChild>,
    ids: Vec<NodeId>,
    // Whether the node still places each of them.
    kept: Vec<bool>,
    // The smallest and the largest of `ids`: most children that enter are
    // newer than both.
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
        self.children.clear();
        self.children.extend(held.in_range(range));
        self.ids.clear();
        self.lowest = NodeId(usize::MAX);
        self.highest = NodeId(0);
        for &child in &self.children {
            let id = held.node(child)?;
            self.lowest = self.lowest.min(id);
            self.highest = self.highest.max(id);
            self.ids.push(id);
        }
        self.kept.clear();
        self.kept.resize(paired, true);
        self.kept.resize(self.children.len(), false);
        self.cursor = paired;
        self.searches = 0;
        self.index_by_id.clear();
        Some(())
    }

    // The child of the node `id`, which stays; `None` for one that enters.
    #[inline(never)]
    fn find(&mut self, id: NodeId) -> Option<OldChild> {
        let index = if self.ids.get(self.cursor) == Some(&id) {
            self.cursor
        } else if id < self.lowest || id > self.highest {
            return None;
        } else if self.searches < MATCH_SEARCHES {
            self.searches += 1;
            self.ids.iter().position(|&held| held == id)?
        } else {
            if self.index_by_id.is_empty() {
                let ids = self.ids.iter().enumerate();
                self.index_by_id.extend(ids.map(|(index, &id)| (id, index)));
            }
            *self.index_by_id.get(&id)?
        };
        self.cursor = index + 1;
        self.kept[index] = true;
        Some(self.children[index])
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

    // The rect the child's node took before the step.
    #[inline]
    fn node_rect(self, child: OldChild) -> Option<Rect> {
        match child {
            OldChild::Record(item) => Some(self.store.layer(item.as_child()?).node_rect()),
            OldChild::Owned(leaf) => Some(self.leaves[leaf as usize].node_rect()),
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

    // What the step does with `child`, which the node places as `placed`.
    // `None` when the child changed its size and no update named it.
    #[inline]
    fn kept(
        self,
        child: OldChild,
        placed: &PlacedChild,
        dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
    ) -> Option<KeptChild> {
        let fits = Rect::from_size(placed.geometry.size) == self.node_rect(child)?;
        Some(match dirty_nodes.get_mut(&placed.id) {
            None if !fits => return None,
            None => KeptChild::Moved,
            Some(kind @ (NodeUpdate::Moved | NodeUpdate::MovedLayer)) if !fits => {
                *kind = NodeUpdate::Content;
                KeptChild::Left
            }
            Some(NodeUpdate::Moved) => {
                dirty_nodes.remove(&placed.id);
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

fn collect_placed_fresh(
    applier: &MemoryApplier,
    fresh_children: SnapshotChildren<'_>,
    placed_fresh: &mut Vec<PlacedChild>,
) {
    placed_fresh.clear();
    let mut layouts = applier.typed_nodes::<LayoutNode>();
    fresh_children.for_each(|id| {
        if let Some(geometry) = placed_geometry_in(&mut layouts, applier, id) {
            placed_fresh.push(PlacedChild {
                id,
                geometry,
                old: None,
                kept: KeptChild::Left,
            });
        }
    });
}
