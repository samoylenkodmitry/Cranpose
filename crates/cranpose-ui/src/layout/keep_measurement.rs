//! Keeping a parent's measurement when only descendants changed, by
//! remeasuring the changed children at their last constraints and checking
//! that each reads the same for its parent.

use std::rc::Rc;

use cranpose_core::{Applier, NodeError, NodeId};
use cranpose_ui_layout::Constraints;

use super::{
    CacheQuery, ForParent, LayoutBuilderState, MeasuredNode,
    layout_runtime_state::NextLayoutChild,
    live_layout_node::{LiveLayoutNode, read_live_layout_node},
};
use crate::{
    subcompose_layout::SubcomposeLayoutNode,
    widgets::nodes::{LayoutNode, LayoutParts, NodeCache},
};

// Whether a kept parent's measurement stays valid when a changed child
// changes size while keeping its alignment lines and offset.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ChildSizePolicy {
    Sensitive,
    IgnoresChildSizes,
}

// A node whose measurement may hold, with the parts of it the keep reads
// and writes, so the keep needs no lookup of the node.
pub(super) struct KeptNode {
    pub(super) measured: MeasuredNode,
    pub(super) parts: Rc<LayoutParts>,
    // Whether a child that measures to another size leaves the node as it is.
    pub(super) ignores_child_sizes: bool,
}

impl KeptNode {
    #[inline]
    pub(super) fn new(parts: &Rc<LayoutParts>, measured: MeasuredNode) -> Self {
        Self {
            measured,
            parts: Rc::clone(parts),
            ignores_child_sizes: parts.cache().ignores_child_sizes(),
        }
    }
}

// Out of line so a changed node's hot visit keeps no kept-leaf borrow on
// `measure_node_untimed`'s stack and returns a 1-byte bool instead of a
// full `LayoutNodeVisit`.
#[inline(never)]
pub(super) fn try_keep_layout_leaf(
    node: &LayoutNode,
    parts: &LayoutParts,
    constraints: Constraints,
) -> bool {
    if node.children.is_empty() && parts.runtime_state().borrow().children.is_none() {
        parts.store_kept_measurement(constraints);
        parts.cache().clear_layout_dirt();
        return true;
    }
    false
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
    fn of(node: &LiveLayoutNode<'_>) -> Option<Self> {
        let cache = node.cache();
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
            placed: node.is_placed(),
        })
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
        let KeptNode {
            measured,
            parts,
            ignores_child_sizes,
        } = node;
        let start_revision = parts.cache().revision();
        let child_sizes = if ignores_child_sizes {
            ChildSizePolicy::IgnoresChildSizes
        } else {
            ChildSizePolicy::Sensitive
        };
        let mut resized = false;
        let mut index = 0usize;
        loop {
            let (child_id, child_constraints, parent_data_record) = match parts
                .runtime_state()
                .borrow()
                .next_dirty_layout_child(&mut index)
            {
                NextLayoutChild::End => break,
                NextLayoutChild::Refuse => return Ok(None),
                NextLayoutChild::Dirty {
                    child_id,
                    constraints,
                    parent_data,
                } => (child_id, constraints, parent_data),
            };
            let child = match self.child_change(child_id, |view| {
                let parent_data_changed = view.parent_data.as_ref().is_some_and(|data| {
                    parent_data_record.reads_parent_data_change(parts.runtime_state(), data)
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
            if kept_measurement_invalidated(parts.cache(), start_revision) {
                return Ok(None);
            }
            resized |= child_resized;
        }
        let cache = parts.cache();
        if kept_measurement_invalidated(cache, start_revision) {
            return Ok(None);
        }
        if resized {
            cache.store_resized_measurement(constraints, measured);
        } else {
            parts.store_kept_measurement(constraints);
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
    // applier borrow, skipping clean children in place until hitting a dirty
    // child, refusal or end.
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
        while *index < children.len() {
            let child_id = children[*index];
            *index += 1;
            let view = read_live_layout_node(&mut applier, child_id, |node| ChildView::of(&node))?;
            match view {
                None => return Ok(NextSubcomposeChild::Refuse),
                Some(None) => continue,
                Some(Some(view)) => {
                    return Ok(match view.cached_constraints.filter(|_| !view.self_dirty) {
                        Some(constraints) if !view.read_intrinsics => NextSubcomposeChild::Dirty {
                            child_id,
                            child: ChangedChild {
                                constraints,
                                placed: view.placed,
                            },
                        },
                        _ => NextSubcomposeChild::Refuse,
                    });
                }
            }
        }
        Ok(NextSubcomposeChild::End)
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
                    node.parts().held_measurement().map(|m| ForParent::of(&m))
                })? {
                    Some(held) => held,
                    None => Some(ForParent::default()),
                },
            )
        })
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

    // Places a child of the kept node `parent` where it was: the node's
    // policy would place it there again.
    fn place_where_it_was(&self, parent: NodeId, child_id: NodeId) {
        let Ok(mut applier) = self.applier.try_borrow() else {
            return;
        };
        let _ = read_live_layout_node(&mut applier, child_id, |child| {
            child.stay_placed(parent, &self.context);
        });
    }
}

#[inline]
fn kept_measurement_invalidated(cache: &NodeCache, start_revision: u32) -> bool {
    let dirt = cache.dirt();
    cache.revision() != start_revision || !cache.has_measurement() || dirt.measure || dirt.layout
}
