//! Keeping a parent's measurement when only descendants changed, by
//! remeasuring the changed children at their last constraints and checking
//! that each reads the same for its parent.

use std::rc::Rc;

use cranpose_core::{NodeError, NodeId};
use cranpose_ui_layout::Constraints;

use super::{
    CacheQuery, ForParent, LayoutBuilderState, LayoutRuntimeState, MeasuredNode,
    layout_runtime_state::NextLayoutChild,
    live_layout_node::{LiveLayoutNode, read_live_layout_node},
};
use crate::{
    subcompose_layout::SubcomposeLayoutNode,
    thread_state,
    widgets::nodes::{LayoutParts, PartsRef},
};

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

// What measuring one changed child of a kept node again needs.
#[derive(Clone, Copy)]
struct ChangedChild {
    constraints: Constraints,
    placed: bool,
}

enum ChildChange {
    Unchanged,
    Changed(ChangedChild),
    Refuse,
}

enum NextSubcomposeChild {
    End,
    Refuse,
    Dirty {
        child_id: NodeId,
        child: ChangedChild,
    },
}

struct ChildView {
    self_dirty: bool,
    // The child's parent data, read only when the child changed itself:
    // only its own modifiers give it.
    parent_data: Option<crate::modifier::SharedParentData>,
    cached_constraints: Option<Constraints>,
    read_intrinsics: bool,
    placed: bool,
}

impl ChildView {
    #[inline]
    fn from_parts(node: &LiveLayoutNode<'_>, parts: &LayoutParts) -> Option<Self> {
        let cache = parts.cache();
        let dirt = cache.dirt();
        let self_dirty = dirt.measure || dirt.layout;
        if !self_dirty && !dirt.descendant.layout {
            return None;
        }
        Some(Self {
            self_dirty,
            parent_data: self_dirty.then(|| node.parent_data()),
            cached_constraints: cache.measured_constraints(),
            read_intrinsics: cache.has_intrinsics(),
            placed: parts.layout_state().is_placed(),
        })
    }

    fn of(node: &LiveLayoutNode<'_>) -> Option<Self> {
        node.with_parts(|parts, _| Self::from_parts(node, parts))
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "kept measurement walk in its own module"
)]
impl LayoutBuilderState {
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
        crate::widgets::nodes::debug_assert_layout_read_guard();
        let KeptNode {
            measured,
            parts,
            ignores_child_sizes,
        } = node;
        let start_revision = parts.parts().cache().revision();
        let expected_span = parts.child_span();
        let child_sizes = if ignores_child_sizes {
            ChildSizePolicy::IgnoresChildSizes
        } else {
            ChildSizePolicy::Sensitive
        };
        let mut resized = false;
        let mut index = 0usize;
        loop {
            let (child_id, child_constraints, parent_data_record) =
                match LayoutRuntimeState::next_dirty_layout_child(&parts, expected_span, &mut index)
                {
                    NextLayoutChild::End => break,
                    NextLayoutChild::Stale | NextLayoutChild::Refuse => return Ok(None),
                    NextLayoutChild::Dirty {
                        child_id,
                        constraints,
                        parent_data,
                    } => (child_id, constraints, parent_data),
                };
            let runtime_state = parts.parts().runtime_state();
            let child = match self.child_change(child_id, |view| {
                let parent_data_changed = view.parent_data.as_ref().is_some_and(|data| {
                    parent_data_record.reads_parent_data_change(runtime_state, data)
                });
                if parent_data_changed {
                    ChildChange::Refuse
                } else {
                    ChildChange::Changed(ChangedChild {
                        constraints: child_constraints,
                        placed: view.placed,
                    })
                }
            })? {
                ChildChange::Unchanged => continue,
                ChildChange::Refuse => return Ok(None),
                ChildChange::Changed(child) => child,
            };
            let Some(child_resized) =
                self.remeasure_kept_child(node_id, child_id, child, child_sizes, |_| {})?
            else {
                return Ok(None);
            };
            resized |= child_resized;
        }
        if !parts.is_live() {
            return Ok(None);
        }
        let slot_parts = parts.parts();
        let cache = slot_parts.cache();
        if cache.revision() != start_revision || !cache.has_measurement() {
            return Ok(None);
        }
        if resized {
            cache.store_resized_measurement(constraints, measured);
        } else {
            slot_parts.store_kept_measurement(constraints);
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
            let (child_id, child) = match self.next_dirty_subcompose_child(node_id, &mut index)? {
                NextSubcomposeChild::End => break,
                NextSubcomposeChild::Refuse => return Ok(None),
                NextSubcomposeChild::Dirty { child_id, child } => (child_id, child),
            };
            let Some(_) = self.remeasure_kept_child(
                node_id,
                child_id,
                child,
                ChildSizePolicy::Sensitive,
                |id| self.mark_measured_without_policy(id),
            )?
            else {
                return Ok(None);
            };
        }
        Ok(Some(*cached))
    }

    // Scans a kept subcompose node's active children from `*index` under one
    // applier borrow and one thread-local `PartsSlab` borrow, skipping clean
    // children in place until hitting a dirty child, refusal or end.
    fn next_dirty_subcompose_child(
        &self,
        parent_id: NodeId,
        index: &mut usize,
    ) -> Result<NextSubcomposeChild, NodeError> {
        let Ok(mut applier) = self.applier.try_borrow() else {
            return Ok(NextSubcomposeChild::Refuse);
        };
        let Ok(children) = applier
            .with_node::<SubcomposeLayoutNode, _>(parent_id, |node| node.active_children_rc())
        else {
            return Ok(NextSubcomposeChild::End);
        };
        if *index >= children.len() {
            return Ok(NextSubcomposeChild::End);
        }
        thread_state::with_state(|state| {
            let slab = state.parts_slab.borrow();
            while *index < children.len() {
                let child_id = children[*index];
                *index += 1;
                let view = read_live_layout_node(&mut applier, child_id, |node| {
                    let parts = &slab.owned_slot(node.parts_handle()).parts;
                    ChildView::from_parts(&node, parts)
                })?;
                match view {
                    None => return Ok(NextSubcomposeChild::Refuse),
                    Some(None) => continue,
                    Some(Some(view)) => {
                        return Ok(match view.cached_constraints.filter(|_| !view.self_dirty) {
                            Some(constraints) if !view.read_intrinsics => {
                                NextSubcomposeChild::Dirty {
                                    child_id,
                                    child: ChangedChild {
                                        constraints,
                                        placed: view.placed,
                                    },
                                }
                            }
                            _ => NextSubcomposeChild::Refuse,
                        });
                    }
                }
            }
            Ok(NextSubcomposeChild::End)
        })
    }

    fn remeasure_kept_child(
        self: &Rc<Self>,
        parent_id: NodeId,
        child_id: NodeId,
        child: ChangedChild,
        child_sizes: ChildSizePolicy,
        mut remeasured: impl FnMut(NodeId),
    ) -> Result<Option<bool>, NodeError> {
        let Some(previous) = self.previous_for_parent(child_id)? else {
            return Ok(None);
        };
        let measured = self.measure_node(child_id, child.constraints, CacheQuery::Ask)?;
        remeasured(child_id);
        let now = ForParent::of(&measured);
        let mut resized = false;
        if !previous.same_as(&now) {
            if !(child_sizes == ChildSizePolicy::IgnoresChildSizes && previous.same_but_size(&now))
            {
                return Ok(None);
            }
            resized = true;
        }
        if child.placed {
            self.place_where_it_was(parent_id, child_id);
        }
        Ok(Some(resized))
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
