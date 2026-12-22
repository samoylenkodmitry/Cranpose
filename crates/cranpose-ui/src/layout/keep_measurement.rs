//! Keeping a parent's measurement when only descendants changed, by
//! remeasuring the changed children at their last constraints and checking
//! that each reads the same for its parent.

use std::rc::Rc;

use cranpose_core::{NodeError, NodeId};
use cranpose_ui_layout::Constraints;

use super::{
    CacheQuery, ForParent, LayoutBuilderState, LayoutRuntimeState, MeasuredNode,
    layout_runtime_state,
    live_layout_node::{LiveLayoutNode, read_live_layout_node},
    placed_children::{ListedChild, PlacedChildren},
};
use crate::widgets::nodes::{LayoutReadGuard, PartsRef};

// Whether a kept parent's measurement stays valid when a changed child
// changes size while keeping its alignment lines and offset.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ChildSizePolicy {
    Sensitive,
    IgnoresChildSizes,
}

// A node whose measurement may hold, with the parts of it the keep reads
// and writes, so the keep needs no lookup of the node.
pub(super) struct KeptNode {
    pub(super) measured: MeasuredNode,
    pub(super) parts: PartsRef,
    // Whether a child that measures to another size leaves the node as it is.
    pub(super) ignores_child_sizes: bool,
}

// A kept measurement after the walk over its changed children: `resized`
// when one of them measured to another size that the node ignores.
pub(super) struct KeptChildren {
    pub(super) measured: MeasuredNode,
    pub(super) resized: bool,
}

// What measuring one changed child of a kept node again needs.
#[derive(Clone, Copy)]
pub(super) struct ChangedChild {
    pub(super) constraints: Constraints,
    pub(super) placed: bool,
}

// What the walk over a kept measurement finds of one child.
pub(super) enum ChildChange {
    Unchanged,
    Changed(ChangedChild),
    // The node has to run its policy.
    Refuse,
}

// A changed child of a kept node as a layout pass finds it, from a layout
// node or a subcompose node.
pub(super) struct ChildView {
    pub(super) self_dirty: bool,
    // The child's parent data, read only when the child changed itself:
    // only its own modifiers give it.
    pub(super) parent_data: Option<crate::modifier::SharedParentData>,
    // The constraints the child's own cache holds.
    pub(super) cached_constraints: Option<Constraints>,
    pub(super) read_intrinsics: bool,
    pub(super) placed: bool,
}

impl ChildView {
    // The child, when it or a node below it changed.
    fn of(node: &LiveLayoutNode<'_>) -> Option<Self> {
        let (self_dirty, cached_constraints, read_intrinsics, placed) =
            node.with_parts(|parts, _| {
                let cache = parts.cache();
                let dirt = cache.dirt();
                let self_dirty = dirt.measure || dirt.layout;
                if !self_dirty && !dirt.descendant.layout {
                    return None;
                }
                Some((
                    self_dirty,
                    cache.measured_constraints(),
                    cache.has_intrinsics(),
                    parts.layout_state().is_placed(),
                ))
            })?;
        Some(Self {
            self_dirty,
            parent_data: self_dirty.then(|| node.parent_data()),
            cached_constraints,
            read_intrinsics,
            placed,
        })
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "kept measurement walk in its own module"
)]
impl LayoutBuilderState {
    // What the walk over a kept subcompose node finds of a child. A changed
    // child refuses the keep when it changed itself, a parent read its
    // intrinsic sizes, or its cache holds no constraints.
    pub(super) fn subcompose_child_change(
        &self,
        child_id: NodeId,
    ) -> Result<ChildChange, NodeError> {
        self.child_change(child_id, |view| {
            match view.cached_constraints.filter(|_| !view.self_dirty) {
                Some(constraints) if !view.read_intrinsics => ChildChange::Changed(ChangedChild {
                    constraints,
                    placed: view.placed,
                }),
                _ => ChildChange::Refuse,
            }
        })
    }

    // What the walk finds of a child: unchanged when neither it nor a node
    // below it changed, otherwise what `decide` makes of it.
    fn child_change(
        &self,
        child_id: NodeId,
        decide: impl FnOnce(ChildView) -> ChildChange,
    ) -> Result<ChildChange, NodeError> {
        let view = {
            let Ok(mut applier) = self.applier.try_borrow() else {
                return Ok(ChildChange::Refuse);
            };
            read_live_layout_node(&mut applier, child_id, |node| ChildView::of(&node))?
        };
        Ok(match view {
            None => ChildChange::Refuse,
            Some(None) => ChildChange::Unchanged,
            Some(Some(view)) => decide(view),
        })
    }

    // Measures again the children of `node_id` that changed, at their last
    // constraints, and keeps the node's measurement when each measures the
    // same for its parent; `None` when the node has to measure again. Out of
    // line: few frames keep a measurement, and the measure stays small.
    #[inline(never)]
    pub(super) fn keep_measurement(
        self: &Rc<Self>,
        node_id: NodeId,
        constraints: Constraints,
        node: KeptNode,
    ) -> Result<Option<MeasuredNode>, NodeError> {
        let _read_guard = LayoutReadGuard::enter();
        let KeptNode {
            measured,
            parts,
            ignores_child_sizes,
        } = node;
        let start_revision = parts.parts().cache().revision();
        let mut next_state = 0;
        let kept = self.remeasure_changed_children(
            node_id,
            &PlacedChildren::layout(parts.clone()),
            &measured,
            if ignores_child_sizes {
                ChildSizePolicy::IgnoresChildSizes
            } else {
                ChildSizePolicy::Sensitive
            },
            |child_id| self.layout_child_change(&parts, &mut next_state, child_id),
            |_| {},
        )?;
        let Some(KeptChildren {
            measured: kept,
            resized,
        }) = kept
        else {
            return Ok(None);
        };
        if !parts.is_live() {
            return Ok(None);
        }
        let slot_parts = parts.parts();
        let cache = slot_parts.cache();
        if cache.revision() != start_revision || !cache.has_measurement() {
            return Ok(None);
        }
        if resized {
            cache.store_resized_measurement(constraints, kept);
        } else {
            slot_parts.store_kept_measurement(constraints);
        }
        cache.clear_layout_dirt();
        Ok(Some(kept))
    }

    // Walks the `placed` children of a kept measurement, measures again each
    // one `change` finds changed at its last constraints, and keeps the
    // measurement while each reads the same for it (but for its size when it
    // `ignores_child_sizes`); `None` once a child is refused or differs.
    pub(super) fn remeasure_changed_children(
        self: &Rc<Self>,
        node_id: NodeId,
        placed: &PlacedChildren,
        cached: &MeasuredNode,
        child_sizes: ChildSizePolicy,
        mut change: impl FnMut(NodeId) -> Result<ChildChange, NodeError>,
        mut remeasured: impl FnMut(NodeId),
    ) -> Result<Option<KeptChildren>, NodeError> {
        let ignores_child_sizes = child_sizes == ChildSizePolicy::IgnoresChildSizes;
        let mut resized = false;
        let mut index = 0;
        loop {
            let listed = match placed.listed_child(index) {
                Some(listed) => listed,
                None => self.with_applier_result(|applier| placed.get(applier, index))?,
            };
            let (child_id, placed_offset) = match listed {
                ListedChild::Child(child_id, placed_offset) => (child_id, placed_offset),
                ListedChild::Stale => return Ok(None),
                ListedChild::End => break,
            };
            index += 1;
            if placed_offset.is_none() {
                continue;
            }
            let child = match change(child_id)? {
                ChildChange::Unchanged => continue,
                ChildChange::Refuse => return Ok(None),
                ChildChange::Changed(child) => child,
            };
            let Some(previous) = self.previous_for_parent(child_id)? else {
                return Ok(None);
            };
            let measured = self.measure_node(child_id, child.constraints, CacheQuery::Ask)?;
            remeasured(child_id);
            let now = ForParent::of(&measured);
            if !previous.same_as(&now) {
                if !(ignores_child_sizes && previous.same_but_size(&now)) {
                    return Ok(None);
                }
                resized = true;
            }
            if child.placed {
                self.place_where_it_was(node_id, child_id);
            }
        }
        Ok(Some(KeptChildren {
            measured: *cached,
            resized,
        }))
    }

    fn previous_for_parent(&self, child_id: NodeId) -> Result<Option<ForParent>, NodeError> {
        self.with_applier_result(|applier| {
            Ok(
                match read_live_layout_node(applier, child_id, |node| {
                    node.held_measurement().map(|m| ForParent::of(&m))
                })? {
                    Some(held) => held,
                    None => Some(ForParent::default()),
                },
            )
        })
    }

    // What the walk over a kept layout node finds of a child, from the
    // record of the node's last measure, which `next_state` walks in order.
    // A changed child refuses the keep when its parent data changed, the
    // node read its intrinsic sizes, or the node did not measure it.
    fn layout_child_change(
        &self,
        parent: &PartsRef,
        next_state: &mut usize,
        child_id: NodeId,
    ) -> Result<ChildChange, NodeError> {
        let (constraints, parent_data_record) =
            match LayoutRuntimeState::next_child_change_state(parent, next_state, child_id) {
                layout_runtime_state::NextChildChange::Missing
                | layout_runtime_state::NextChildChange::Refuse => return Ok(ChildChange::Refuse),
                layout_runtime_state::NextChildChange::Clean => return Ok(ChildChange::Unchanged),
                layout_runtime_state::NextChildChange::Dirty {
                    constraints,
                    parent_data,
                } => (constraints, parent_data),
            };
        let runtime_state = parent.parts().runtime_state();
        self.child_change(child_id, |view| {
            let parent_data_changed = view.parent_data.as_ref().is_some_and(|data| {
                parent_data_record.reads_parent_data_change(runtime_state, data)
            });
            if parent_data_changed {
                ChildChange::Refuse
            } else {
                ChildChange::Changed(ChangedChild {
                    constraints,
                    placed: view.placed,
                })
            }
        })
    }

    // Places a child of the kept node `parent` where it was: the node's
    // policy would place it there again.
    fn place_where_it_was(&self, parent: NodeId, child_id: NodeId) {
        let Ok(mut applier) = self.applier.try_borrow() else {
            return;
        };
        drop(read_live_layout_node(&mut applier, child_id, |child| {
            child.stay_placed(parent, &self.context);
        }));
    }
}
