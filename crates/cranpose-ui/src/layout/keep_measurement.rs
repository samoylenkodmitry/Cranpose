//! Keeping a parent's measurement when only descendants changed, by
//! remeasuring the changed children at their last constraints and checking
//! that each reads the same for its parent.

use std::rc::Rc;

use cranpose_core::{Applier, NodeError, NodeId};
use cranpose_ui_layout::Constraints;

use super::{
    CacheQuery, LayoutBuilderState, MeasuredNode,
    for_parent::{ForParent, FromChildren, KeptFor},
    layout_runtime_state::NextLayoutChild,
    live_layout_node::{LiveLayoutNode, live_layout_node, live_subcompose_layout_node},
};
use crate::{
    subcompose_layout::SubcomposeLayoutNode,
    widgets::nodes::{HoldUse, LayoutNode, LayoutParts, NodeCache},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum RemeasuredAction {
    None,
    MarkWithoutPolicy,
}

// A node whose measurement may hold, with the parts of it the keep reads
// and writes, so the keep needs no lookup of the node.
pub(super) struct KeptNode {
    pub(super) measured: MeasuredNode,
    pub(super) parts: Rc<LayoutParts>,
    pub(super) from_children: FromChildren,
}

impl KeptNode {
    #[inline]
    pub(super) fn new(parts: &Rc<LayoutParts>, measured: MeasuredNode) -> Self {
        Self {
            measured,
            parts: Rc::clone(parts),
            from_children: FromChildren::of(parts.cache()),
        }
    }
}

// What measuring one changed child of a kept node again needs.
#[derive(Clone, Copy)]
struct ChangedChild {
    // What the child gave the kept node before the change.
    previous: Option<ForParent>,
    constraints: Constraints,
}

enum NextSubcomposeChild {
    End,
    Refuse,
    Dirty {
        child_id: NodeId,
        parts: Rc<LayoutParts>,
        child: ChangedChild,
    },
}

struct ChildView {
    self_dirty: bool,
    // The child's parent data, read only when the child changed itself:
    // only its own modifiers give it.
    parent_data: Option<crate::modifier::SharedParentData>,
    previous: Option<ForParent>,
    cached_constraints: Option<Constraints>,
    read_intrinsics: bool,
}

impl ChildView {
    #[inline]
    fn of(node: &LiveLayoutNode<'_>, parent: HoldUse) -> Option<Self> {
        let cache = node.cache();
        let dirt = cache.dirt();
        let self_dirty = dirt.measure || dirt.layout;
        if !self_dirty && !dirt.descendant.layout {
            return None;
        }
        Some(Self {
            self_dirty,
            parent_data: self_dirty.then(|| node.parent_data()),
            previous: ForParent::watch(node.parts(), parent),
            cached_constraints: cache.measured_constraints(),
            read_intrinsics: cache.has_intrinsics(),
        })
    }
}

enum WatchedChild {
    Skip,
    Refuse,
    Watch(Option<ForParent>),
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "kept measurement walk in its own module"
)]
impl LayoutBuilderState {
    fn read_child_view(&self, child_id: NodeId, parent: HoldUse) -> Option<Option<ChildView>> {
        let applier = self.applier.try_borrow().ok()?;
        let node = live_layout_node(&applier, child_id)?;
        Some(ChildView::of(&node, parent))
    }

    fn read_layout_parent_data(
        &self,
        child_id: NodeId,
    ) -> Option<crate::modifier::SharedParentData> {
        let applier = self.applier.try_borrow().ok()?;
        applier
            .typed_ref::<LayoutNode>(child_id)
            .map(LayoutNode::parent_data)
    }

    // Watches a dirty child of a kept layout parent: reads `LayoutParts`
    // directly when the child is a layout node, borrowing `MemoryApplier` only
    // if the child's own parent data is dirty or the child is a subcompose node.
    fn watch_kept_layout_child(
        &self,
        parent: &LayoutParts,
        (child_id, child_parts): (NodeId, &LayoutParts),
        parent_data_record: super::layout_runtime_state::ParentDataRecord,
        hold_use: HoldUse,
    ) -> WatchedChild {
        if child_parts.record().is_layout_node() {
            let cache = child_parts.cache();
            let dirt = cache.dirt();
            let self_dirty = dirt.measure || dirt.layout;
            if !self_dirty && !dirt.descendant.layout {
                return WatchedChild::Skip;
            }
            if self_dirty && child_parts.record().parent_data_dirty() {
                let Some(data) = self.read_layout_parent_data(child_id) else {
                    return WatchedChild::Refuse;
                };
                if parent_data_record.reads_parent_data_change(parent.runtime_state(), &data) {
                    return WatchedChild::Refuse;
                }
                let old = child_parts.record().set_parent_data(data);
                child_parts
                    .record()
                    .mark_parent_data_synced(cache.revision());
                drop(old);
            }
            return WatchedChild::Watch(ForParent::watch(child_parts, hold_use));
        }
        let Some(view) = self.read_child_view(child_id, hold_use) else {
            return WatchedChild::Refuse;
        };
        let Some(view) = view else {
            return WatchedChild::Skip;
        };
        let parent_data_changed = view.parent_data.as_ref().is_some_and(|data| {
            parent_data_record.reads_parent_data_change(parent.runtime_state(), data)
        });
        if parent_data_changed {
            return WatchedChild::Refuse;
        }
        WatchedChild::Watch(view.previous)
    }

    // Measures again the children of `node` that changed, at their last
    // constraints, and keeps the node's measurement when each measures the
    // same for its parent; `None` when the node has to measure again. Out of
    // line: few frames keep a measurement, and the measure stays small.
    #[inline(never)]
    pub(super) fn keep_measurement(
        self: &Rc<Self>,
        constraints: Constraints,
        node: KeptNode,
    ) -> Result<Option<MeasuredNode>, NodeError> {
        let KeptNode {
            measured,
            parts,
            from_children,
        } = node;
        let start_revision = parts.cache().revision();
        let hold_use = if parts.cache().measured_constraints() == Some(constraints) {
            parts.cache().hold_use()
        } else {
            HoldUse::Answers
        };
        let mut kept_for = KeptFor::Held;
        let mut index = 0usize;
        loop {
            let (child_id, child_parts, child_constraints, parent_data_record) = match parts
                .runtime_state()
                .borrow()
                .next_dirty_layout_child(&mut index)
            {
                NextLayoutChild::End => break,
                NextLayoutChild::Refuse => return Ok(None),
                NextLayoutChild::Dirty {
                    child_id,
                    parts,
                    constraints,
                    parent_data,
                } => (child_id, parts, constraints, parent_data),
            };
            let previous = match self.watch_kept_layout_child(
                &parts,
                (child_id, &child_parts),
                parent_data_record,
                hold_use,
            ) {
                WatchedChild::Skip => continue,
                WatchedChild::Refuse => return Ok(None),
                WatchedChild::Watch(previous) => previous,
            };
            let child = ChangedChild {
                previous,
                constraints: child_constraints,
            };
            kept_for = kept_for.min(self.remeasure_kept_child(
                (child_id, &child_parts),
                child,
                from_children,
                RemeasuredAction::None,
            )?);
            if kept_for == KeptFor::Nothing
                || kept_measurement_invalidated(parts.cache(), start_revision)
            {
                return Ok(None);
            }
        }
        let cache = parts.cache();
        if kept_measurement_invalidated(cache, start_revision) {
            return Ok(None);
        }
        if kept_for == KeptFor::Held {
            parts.store_kept_measurement(constraints);
        } else if cache.measured_constraints() == Some(constraints) {
            parts.forget_held_constraints();
        } else {
            return Ok(None);
        }
        cache.clear_layout_dirt();
        Ok(Some(measured))
    }

    pub(super) fn keep_subcompose_children(
        self: &Rc<Self>,
        node_id: NodeId,
        cached: &MeasuredNode,
    ) -> Result<Option<MeasuredNode>, NodeError> {
        let mut index = 0usize;
        loop {
            let (child_id, child_parts, child) =
                match self.next_dirty_subcompose_child(node_id, &mut index) {
                    NextSubcomposeChild::End => break,
                    NextSubcomposeChild::Refuse => return Ok(None),
                    NextSubcomposeChild::Dirty {
                        child_id,
                        parts,
                        child,
                    } => (child_id, parts, child),
                };
            let kept_for = self.remeasure_kept_child(
                (child_id, &child_parts),
                child,
                FromChildren::ALL,
                RemeasuredAction::MarkWithoutPolicy,
            )?;
            if kept_for == KeptFor::Nothing {
                return Ok(None);
            }
        }
        Ok(Some(*cached))
    }

    // Scans a kept subcompose node's active children from `*index` under one
    // applier borrow, skipping clean children in place until hitting a dirty
    // child, refusal or end.
    fn next_dirty_subcompose_child(
        &self,
        parent_id: NodeId,
        index: &mut usize,
    ) -> NextSubcomposeChild {
        let Ok(applier) = self.applier.try_borrow() else {
            return NextSubcomposeChild::Refuse;
        };
        let Some(children) = applier
            .typed_ref::<SubcomposeLayoutNode>(parent_id)
            .map(SubcomposeLayoutNode::active_children_rc)
        else {
            return NextSubcomposeChild::End;
        };
        let mut layout_nodes = applier.typed_nodes::<LayoutNode>();
        while *index < children.len() {
            let child_id = children[*index];
            *index += 1;
            let Some(node) = layout_nodes
                .get(child_id)
                .map(LiveLayoutNode::Layout)
                .or_else(|| live_subcompose_layout_node(&applier, child_id))
            else {
                return NextSubcomposeChild::Refuse;
            };
            // The node's measurement holds for its own constraints alone.
            let Some(view) = ChildView::of(&node, HoldUse::None) else {
                continue;
            };
            return match view.cached_constraints.filter(|_| !view.self_dirty) {
                Some(constraints) if !view.read_intrinsics => NextSubcomposeChild::Dirty {
                    child_id,
                    parts: Rc::clone(node.parts()),
                    child: ChangedChild {
                        previous: view.previous,
                        constraints,
                    },
                },
                _ => NextSubcomposeChild::Refuse,
            };
        }
        NextSubcomposeChild::End
    }

    fn remeasure_kept_child(
        self: &Rc<Self>,
        (child_id, child_parts): (NodeId, &Rc<LayoutParts>),
        child: ChangedChild,
        from_children: FromChildren,
        after: RemeasuredAction,
    ) -> Result<KeptFor, NodeError> {
        let Some(previous) = child.previous else {
            return Ok(KeptFor::Nothing);
        };
        let measured = if child_parts.record().is_layout_node()
            && child_parts.cache().is_direct_ready()
            && self.measure_telemetry.is_none()
        {
            self.measure_layout_parts(child_id, child_parts, child.constraints, CacheQuery::Ask)?
        } else {
            self.measure_node(child_id, child.constraints, CacheQuery::Ask)?
        };
        if after == RemeasuredAction::MarkWithoutPolicy {
            self.mark_measured_without_policy(child_id);
        }
        let hold = child_parts.cache().watched_hold();
        Ok(previous.keeps(&measured, hold, from_children))
    }

    // Marks a child a subcompose node measured again without its policy, so
    // the policy checks it when it next runs: it may keep measurements of
    // its own, as a lazy list keeps its items'.
    pub(super) fn mark_measured_without_policy(&self, child_id: NodeId) {
        let Ok(mut applier) = self.applier.try_borrow() else {
            return;
        };
        if let Ok(node) = applier.get_mut(child_id) {
            node.mark_descendant_needs_layout(true);
        }
    }
}

#[inline]
fn kept_measurement_invalidated(cache: &NodeCache, start_revision: u32) -> bool {
    let dirt = cache.dirt();
    cache.revision() != start_revision || !cache.has_measurement() || dirt.measure || dirt.layout
}
