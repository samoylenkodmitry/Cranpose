// Zero-lend lowering of container nodes without outer graphics-layer wrappers.

use cranpose_core::{MemoryApplier, NodeId, RecordId};

use super::{
    DrawTarget, GroupPaint, Level, LowerContext, OwnDraws, SnapshotNodeData, layer_node_capacity,
    lend_placed_node_data,
    node_layer::{
        GeometryPublish, NodeContent, assign_layer, begin_record, with_node_layer,
        with_node_layer_mode, write_node_layer,
    },
    owned_leaf::{ChildSink, LeafOwnership, lower_child_into},
    read_placed_node_data,
};
use crate::scene_store::{Item, OwnedLeaf, SceneStore};

pub(super) enum LowerChildren {
    Zero,
    One(NodeId),
    Two([NodeId; 2]),
    Three([NodeId; 3]),
    Four([NodeId; 4]),
    Five([NodeId; 5]),
    Six([NodeId; 6]),
    Many(Vec<NodeId>),
}

impl LowerChildren {
    #[inline]
    fn from_snapshot(store: &mut SceneStore, children: super::SnapshotChildren<'_>) -> Self {
        match children.len() {
            0 => Self::Zero,
            1 => Self::One(children.get(0).unwrap_or_default()),
            2 => Self::Two([
                children.get(0).unwrap_or_default(),
                children.get(1).unwrap_or_default(),
            ]),
            3 => Self::Three([
                children.get(0).unwrap_or_default(),
                children.get(1).unwrap_or_default(),
                children.get(2).unwrap_or_default(),
            ]),
            4 => Self::Four([
                children.get(0).unwrap_or_default(),
                children.get(1).unwrap_or_default(),
                children.get(2).unwrap_or_default(),
                children.get(3).unwrap_or_default(),
            ]),
            5 => Self::Five([
                children.get(0).unwrap_or_default(),
                children.get(1).unwrap_or_default(),
                children.get(2).unwrap_or_default(),
                children.get(3).unwrap_or_default(),
                children.get(4).unwrap_or_default(),
            ]),
            6 => Self::Six([
                children.get(0).unwrap_or_default(),
                children.get(1).unwrap_or_default(),
                children.get(2).unwrap_or_default(),
                children.get(3).unwrap_or_default(),
                children.get(4).unwrap_or_default(),
                children.get(5).unwrap_or_default(),
            ]),
            _ => {
                let mut vec = store.lists.take_children();
                children.extend_into(&mut vec);
                Self::Many(vec)
            }
        }
    }

    #[inline]
    fn as_slice(&self) -> &[NodeId] {
        match self {
            Self::Zero => &[],
            Self::One(id) => std::slice::from_ref(id),
            Self::Two(ids) => ids,
            Self::Three(ids) => ids,
            Self::Four(ids) => ids,
            Self::Five(ids) => ids,
            Self::Six(ids) => ids,
            Self::Many(vec) => vec,
        }
    }

    #[inline]
    fn release(self, store: &mut SceneStore) {
        if let Self::Many(vec) = self {
            store.lists.give_children(vec);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RecordFreshness {
    Fresh,
    Existing,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct DirectFinish {
    ownership: LeafOwnership,
    over: bool,
    first_draw: usize,
    needs_late_assign: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DirectOutcome {
    NeedsOuterWrappers,
    Direct(DirectFinish),
}

pub(super) struct DirectScratch<'a> {
    pub(super) children: &'a mut LowerChildren,
    pub(super) child_context: &'a mut LowerContext,
    pub(super) list: &'a mut Vec<Item>,
    pub(super) owned: &'a mut Vec<OwnedLeaf>,
}

// Lowers a container node without lending it out of `applier` in the common
// case where it carries no outer wrapper layers. All large buffers live on the
// caller's stack and are filled by `&mut`, avoiding struct copies across the
// closure boundary.
pub(super) fn write_node_layer_by_id(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    node_id: NodeId,
    level: Level,
    context: LowerContext,
    (target, freshness): (RecordId, RecordFreshness),
) {
    let mut children = LowerChildren::Zero;
    let mut child_context = context;
    let mut list = Vec::<Item>::new();
    let mut owned = Vec::<OwnedLeaf>::new();

    let Some(outcome) = read_placed_node_data(applier, node_id, level, |data| {
        let mut scratch = DirectScratch {
            children: &mut children,
            child_context: &mut child_context,
            list: &mut list,
            owned: &mut owned,
        };
        begin_direct_layer(
            store,
            (node_id, target),
            context,
            freshness,
            &data,
            &mut scratch,
        )
    }) else {
        children.release(store);
        return;
    };

    complete_direct_layer(
        applier,
        store,
        (node_id, level, target),
        (context, child_context),
        outcome,
        (children, list, owned),
    );
}

pub(super) fn complete_direct_layer(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    (node_id, level, target): (NodeId, Level, RecordId),
    (context, child_context): (LowerContext, LowerContext),
    outcome: DirectOutcome,
    (children, mut list, mut owned): (LowerChildren, Vec<Item>, Vec<OwnedLeaf>),
) {
    let DirectOutcome::Direct(finish) = outcome else {
        children.release(store);
        lend_placed_node_data(applier, node_id, level, |data, applier| {
            write_node_layer(applier, store, node_id, &data, context, target);
        });
        return;
    };

    let child_slice = children.as_slice();
    for (index, &child_id) in child_slice.iter().enumerate() {
        lower_child_into(
            applier,
            store,
            (target, finish.ownership),
            child_id,
            child_context,
            Some(ChildSink {
                list: &mut list,
                owned: &mut owned,
                remaining: child_slice.len() - index,
            }),
        );
    }

    if finish.over || finish.needs_late_assign {
        finish_direct_layer(
            applier,
            store,
            (node_id, level, target),
            context,
            (&mut list, &owned),
            finish,
        );
    } else {
        store.write_items(target, &list);
        store.write_owned_leaves(target, &owned);
    }
    store.lists.give(list);
    store.lists.give_leaves(owned);
    children.release(store);
}

#[inline]
pub(super) fn begin_direct_layer(
    store: &mut SceneStore,
    (node_id, target): (NodeId, RecordId),
    context: LowerContext,
    freshness: RecordFreshness,
    data: &SnapshotNodeData<'_>,
    scratch: &mut DirectScratch<'_>,
) -> DirectOutcome {
    let SnapshotNodeData {
        layout_state,
        modifier_slices: slices,
        children: node_children,
        window_root: _,
    } = data;
    if slices.outer_draw_command_count() != 0 || slices.outer_layer_count() != 0 {
        return DirectOutcome::NeedsOuterWrappers;
    }
    let size = layout_state.size();
    if slices.follows_window() {
        store.window_followers.note(node_id);
    }
    with_node_layer(
        node_id,
        slices,
        layout_state,
        context,
        |head, next_context| {
            let ownership = LeafOwnership::from_head(head);
            *scratch.child_context = next_context;
            if freshness == RecordFreshness::Fresh {
                assign_layer(store, target, head);
            } else {
                begin_record(store, target, head.kind, head.content_offset);
            }
            *scratch.list = store.lists.take();
            *scratch.owned = store.lists.take_leaves();
            let draws = DrawTarget {
                size,
                motion_context_animated: head.motion_context_animated,
                paint: head.graphics_layer.map(GroupPaint::Layer),
            };
            let content = NodeContent::of(target, node_id, slices, draws);
            let written = if ownership == LeafOwnership::Allowed {
                node_children.len() * 2
            } else {
                node_children.len()
            };
            scratch.list.reserve(layer_node_capacity(
                content.draws.commands.commands,
                written,
                slices.has_text(),
            ));
            let first_draw = scratch.list.len();
            let over = content.write_behind(store, (scratch.list, &mut OwnDraws::none()));
            *scratch.children = LowerChildren::from_snapshot(store, *node_children);
            DirectOutcome::Direct(DirectFinish {
                ownership,
                over,
                first_draw,
                needs_late_assign: freshness == RecordFreshness::Existing,
            })
        },
    )
}

#[cold]
#[inline(never)]
fn finish_direct_layer(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    (node_id, level, target): (NodeId, Level, RecordId),
    context: LowerContext,
    (list, owned): (&mut Vec<Item>, &[OwnedLeaf]),
    finish: DirectFinish,
) {
    let _: Option<()> = read_placed_node_data(applier, node_id, level, |data| {
        let SnapshotNodeData {
            layout_state,
            modifier_slices: slices,
            ..
        } = data;
        with_node_layer_mode(
            node_id,
            &slices,
            &layout_state,
            context,
            GeometryPublish::Skip,
            |head, _| {
                if finish.over {
                    let draws = DrawTarget {
                        size: layout_state.size(),
                        motion_context_animated: head.motion_context_animated,
                        paint: head.graphics_layer.map(GroupPaint::Layer),
                    };
                    let content = NodeContent::of(target, node_id, &slices, draws);
                    content.write_over(store, (list, &mut OwnDraws::none()), finish.first_draw);
                }
                store.write_items(target, list);
                store.write_owned_leaves(target, owned);
                if finish.needs_late_assign {
                    assign_layer(store, target, head);
                }
            },
        );
    });
}
