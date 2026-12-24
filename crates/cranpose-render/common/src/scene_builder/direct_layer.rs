// Zero-lend lowering of container nodes without outer graphics-layer wrappers.

use cranpose_core::{MemoryApplier, NodeId, RecordId};
use cranpose_ui::DrawCommand;
#[cfg(feature = "window-damage")]
use cranpose_ui::Point;

use super::{
    DrawTarget, Level, LowerContext, OwnDraws, SnapshotNodeData,
    draw_recording::{add_background_with_coverage, add_inline_background_with_coverage},
    layer_node_capacity, lend_placed_node_data,
    node_layer::{
        GeometryPublish, NodeContent, assign_fresh_layer, assign_layer, begin_record,
        with_node_layer, with_node_layer_mode, write_node_layer,
    },
    owned_leaf::{ChildSink, LeafOwnership, lower_child_into},
    read_placed_node_data,
};
use crate::scene_store::{Item, OwnedLeaf, Reach, SceneStore};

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

#[derive(Clone, Copy, PartialEq)]
pub(super) struct DirectFinish {
    ownership: LeafOwnership,
    freshness: RecordFreshness,
    over: bool,
    first_draw: usize,
    needs_late_assign: bool,
    #[cfg(feature = "window-damage")]
    content_offset: Point,
    #[cfg(feature = "window-damage")]
    own_reach: Option<Reach>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum DirectOutcome {
    NeedsOuterWrappers,
    Direct(DirectFinish),
}

pub(super) struct DirectScratch<'a> {
    pub(super) children: &'a mut LowerChildren,
    pub(super) child_context: &'a mut LowerContext,
    pub(super) list: &'a mut Vec<Item>,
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

    let Some(outcome) = read_placed_node_data(applier, node_id, level, |data| {
        let mut scratch = DirectScratch {
            children: &mut children,
            child_context: &mut child_context,
            list: &mut list,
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
        (children, list),
    );
}

pub(super) fn complete_direct_layer(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    (node_id, level, target): (NodeId, Level, RecordId),
    (context, child_context): (LowerContext, LowerContext),
    outcome: DirectOutcome,
    (children, mut list): (LowerChildren, Vec<Item>),
) {
    let DirectOutcome::Direct(finish) = outcome else {
        children.release(store);
        lend_placed_node_data(applier, node_id, level, |data, applier| {
            write_node_layer(applier, store, node_id, &data, context, target);
        });
        return;
    };

    let mut owned = Vec::<OwnedLeaf>::new();
    #[cfg(feature = "window-damage")]
    let mut own_reach = finish.own_reach;
    #[cfg(feature = "window-damage")]
    let mut children_reach = Reach::Empty;
    #[cfg(feature = "window-damage")]
    let mut children_settled = own_reach.is_some() && !finish.over && !finish.needs_late_assign;

    let child_slice = children.as_slice();
    for (index, &child_id) in child_slice.iter().enumerate() {
        let child_item = lower_child_into(
            applier,
            store,
            (target, finish.ownership),
            child_id,
            child_context,
            Some(ChildSink {
                list: &mut list,
                owned: &mut owned,
                remaining: child_slice.len() - index,
                #[cfg(feature = "window-damage")]
                content_offset: finish.content_offset,
                #[cfg(feature = "window-damage")]
                own_reach: Some(&mut own_reach),
            }),
        );
        #[cfg(feature = "window-damage")]
        if children_settled
            && let Some(item) = child_item
            && let Some(child_record) = item.as_child()
        {
            if store.is_reach_stale(child_record) {
                children_settled = false;
            } else {
                children_reach = children_reach
                    .union(store.child_reach_in_parent(child_record, finish.content_offset));
            }
        }
        #[cfg(not(feature = "window-damage"))]
        let _ = child_item;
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
    } else if finish.freshness == RecordFreshness::Fresh {
        store.write_fresh_items_and_leaves(target, &list, &owned);
        #[cfg(feature = "window-damage")]
        if children_settled && let Some(own) = own_reach {
            store.settle_fresh_reach(target, own, children_reach);
        }
    } else {
        store.write_items(target, &list);
        store.write_owned_leaves(target, &owned);
    }
    store.lists.give(list);
    if owned.capacity() > 0 {
        store.lists.give_leaves(owned);
    }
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
    if let Some(general) = slices.general() {
        if general.outer_draw_command_count() != 0 || general.outer_layer_count() != 0 {
            return DirectOutcome::NeedsOuterWrappers;
        }
        if general.follows_window() {
            store.window_followers.note(node_id);
        }
    }
    let size = layout_state.size();
    with_node_layer(
        node_id,
        slices,
        layout_state,
        context,
        |head, next_context| {
            let ownership = LeafOwnership::from_head(head);
            *scratch.child_context = next_context;
            if freshness == RecordFreshness::Fresh {
                assign_fresh_layer(store, target, head);
            } else {
                begin_record(store, target, head.kind, head.content_offset);
            }
            *scratch.list = store.lists.take();
            let written = if ownership == LeafOwnership::Allowed {
                node_children.len() * 2
            } else {
                node_children.len()
            };
            let has_text = slices.has_text();
            let first_draw = scratch.list.len();
            let (over, own_reach) = if !slices.has_draws() && !has_text {
                scratch.list.reserve(written);
                (false, Some(Reach::Empty))
            } else if let Some(background) = slices.single_background() {
                scratch.list.reserve(written + 1);
                let (item, coverage) = add_inline_background_with_coverage(store, background, size);
                scratch.list.push(item);
                let reach = coverage.map_or(Reach::Empty, Reach::Finite);
                (false, Some(reach))
            } else if !has_text
                && let [DrawCommand::Background(background)] = slices.general_draw_commands()
            {
                scratch.list.reserve(written + 1);
                let (item, coverage) = add_background_with_coverage(store, background, size);
                scratch.list.push(item);
                let reach = coverage.map_or(Reach::Empty, Reach::Finite);
                (false, Some(reach))
            } else {
                let draws = DrawTarget {
                    size,
                    motion_context_animated: head.motion_context_animated,
                };
                let content = NodeContent::of(target, node_id, slices, draws);
                scratch.list.reserve(layer_node_capacity(
                    content.draws.commands.commands,
                    written,
                    has_text,
                ));
                let over = content.write_behind(store, (scratch.list, &mut OwnDraws::none()));
                (over, None)
            };
            #[cfg(not(feature = "window-damage"))]
            let _ = own_reach;
            *scratch.children = LowerChildren::from_snapshot(store, *node_children);
            DirectOutcome::Direct(DirectFinish {
                ownership,
                freshness,
                over,
                first_draw,
                needs_late_assign: freshness == RecordFreshness::Existing,
                #[cfg(feature = "window-damage")]
                content_offset: head.content_offset,
                #[cfg(feature = "window-damage")]
                own_reach,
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
