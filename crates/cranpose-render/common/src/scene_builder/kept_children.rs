// The children of a container in a translate step: each child its node
// places now, paired with what the container held of it before the step.

use std::ops::{Range, RangeInclusive};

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

// A child held before the step and its index among them all.
#[derive(Clone, Copy)]
struct OldPlace {
    index: usize,
    child: OldChild,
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
    old: Option<OldPlace>,
    pub(super) kept: KeptChild,
}

impl PlacedChild {
    #[inline]
    pub(super) fn old_child(&self) -> Option<OldChild> {
        self.old.map(|old| old.child)
    }
}

#[derive(Default)]
pub(super) struct TranslateChildrenScratch {
    pub(super) placed_fresh: Vec<PlacedChild>,
    // Whether a child of `placed_fresh` enters or is a kept label that takes
    // its text again: slices the store has not seen.
    pub(super) fresh_slices: bool,
    // Whether the container places all the children it held, in their order,
    // and no others. The lists below are filled for the other steps alone.
    pub(super) in_order: bool,
    // Whether every child the container held asks no more than a move.
    pub(super) settled: bool,
    pub(super) old_children: Vec<OldChild>,
    old_ids: Vec<NodeId>,
    old_index_by_id: HashMap<NodeId, usize>,
    kept_old: Vec<bool>,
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
        self.fresh_slices = false;
        self.settled = true;
        collect_placed_fresh(applier, fresh_children, &mut self.placed_fresh);
        let held = HeldChildren::of(store, container);
        let mut old = held.in_range(children_range.clone());
        let mut paired = 0;
        for placed in &mut self.placed_fresh {
            let next = old.next();
            let Some(child) = next.filter(|&child| held.node(child) == Some(placed.id)) else {
                break;
            };
            placed.old = Some(OldPlace {
                index: paired,
                child,
            });
            placed.kept = held.kept(child, placed, dirty_nodes)?;
            self.fresh_slices |= placed.kept == KeptChild::Retexted;
            self.settled &= placed.kept == KeptChild::Moved;
            paired += 1;
        }
        self.in_order = paired == self.placed_fresh.len() && old.next().is_none();
        if self.in_order {
            return Some(());
        }
        self.pair_out_of_order(held, children_range, paired, dirty_nodes)
    }

    // Pairs the placed children past the first `paired`, which came in their
    // old order. Out of line: most steps keep the order.
    #[inline(never)]
    fn pair_out_of_order(
        &mut self,
        held: HeldChildren<'_>,
        children_range: Range<usize>,
        paired: usize,
        dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
    ) -> Option<()> {
        self.old_children.clear();
        self.old_children.extend(held.in_range(children_range));
        self.old_ids.clear();
        let (mut lowest, mut highest) = (NodeId(usize::MAX), NodeId(0));
        for &child in &self.old_children {
            let id = held.node(child)?;
            lowest = lowest.min(id);
            highest = highest.max(id);
            self.old_ids.push(id);
        }
        let entering = &mut self.placed_fresh[paired..];
        let old = (&self.old_children[..], &self.old_ids[..], lowest..=highest);
        match_old_children(old, paired, entering, &mut self.old_index_by_id);
        for placed in entering {
            let Some(child) = placed.old_child() else {
                self.fresh_slices = true;
                continue;
            };
            placed.kept = held.kept(child, placed, dirty_nodes)?;
            self.fresh_slices |= placed.kept == KeptChild::Retexted;
        }
        Some(())
    }

    // The children the container held that its node places no more. None left
    // while they came in order.
    pub(super) fn leaving(&mut self) -> impl Iterator<Item = OldChild> {
        self.kept_old.clear();
        if !self.in_order {
            self.kept_old.resize(self.old_children.len(), false);
            for old in self.placed_fresh.iter().filter_map(|placed| placed.old) {
                self.kept_old[old.index] = true;
            }
        }
        let kept = self.kept_old.iter();
        self.old_children
            .iter()
            .zip(kept)
            .filter_map(|(&child, &kept)| (!kept).then_some(child))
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

const MATCH_SEARCHES: usize = 16;

// Gives each child of `entering` its place among `old_children`, which have
// the ids `old_ids`, all in `old_id_range`: the children before `entering`
// took the first `cursor` of them.
fn match_old_children(
    (old_children, old_ids, old_id_range): (&[OldChild], &[NodeId], RangeInclusive<NodeId>),
    mut cursor: usize,
    entering: &mut [PlacedChild],
    old_index_by_id: &mut HashMap<NodeId, usize>,
) {
    let mut searches = 0;
    let mut mapped = false;
    for placed in entering {
        let old_index = if old_ids.get(cursor) == Some(&placed.id) {
            Some(cursor)
        } else if !old_id_range.contains(&placed.id) {
            None
        } else if searches < MATCH_SEARCHES {
            searches += 1;
            old_ids.iter().position(|&id| id == placed.id)
        } else {
            if !mapped {
                old_index_by_id.clear();
                old_index_by_id.extend(old_ids.iter().enumerate().map(|(index, &id)| (id, index)));
                mapped = true;
            }
            old_index_by_id.get(&placed.id).copied()
        };
        if let Some(index) = old_index {
            cursor = index + 1;
        }
        placed.old = old_index.map(|index| OldPlace {
            index,
            child: old_children[index],
        });
    }
}
