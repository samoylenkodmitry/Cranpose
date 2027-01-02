// Visiting a layout node before measuring it: direct-`LayoutParts` dispatch
// when children and modifiers are already synced, and fallback node sync
// through `MemoryApplier` when dirty.

use std::rc::Rc;

use cranpose_core::{MemoryApplier, Node, NodeError, NodeId};
use cranpose_ui_layout::Constraints;

use super::{
    CacheQuery, LayoutBuilderState, MeasuredNode,
    keep_measurement::KeptNode,
    layout_child_measure_state::{DeferredParentDataDrop, sync_layout_children_into},
};
use crate::widgets::nodes::{KeptOrLeaf, LayoutNode, LayoutParts};

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeepCheck {
    Allow,
    Forbid,
}

pub(super) enum LayoutNodeVisit {
    Cached(MeasuredNode),
    // Only nodes below this one changed: its measurement holds unless a
    // changed child measures differently.
    Keep(KeptNode),
    Measure(Rc<LayoutParts>),
}

enum PartsVisit {
    Cached(MeasuredNode),
    Keep(KeptNode),
    Measure,
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "node visit and direct-parts dispatch live in their own module"
)]
impl LayoutBuilderState {
    // Syncs dirty modifier coordinators and dirty child records of `node` under
    // one `runtime_state` mutable borrow without a second `MemoryApplier` lookup.
    #[inline(never)]
    pub(super) fn sync_dirty_node(
        &self,
        applier: &MemoryApplier,
        node_id: NodeId,
        node: &LayoutNode,
        dropped_parent_data: &mut DeferredParentDataDrop,
    ) {
        let parts = node.layout_parts();
        let cache = parts.cache();
        let mut runtime_state = parts.runtime_state().borrow_mut();
        if cache.modifier_dirty() {
            runtime_state.sync_node(node);
            if !Node::is_virtual(node) {
                cache.clear_modifier_dirty();
            }
        }
        if cache.children_dirty() {
            let parent_id = node.node_id().unwrap_or(node_id);
            sync_layout_children_into(
                applier,
                node,
                parent_id,
                parts,
                &mut runtime_state,
                dropped_parent_data,
            );
        }
    }

    #[inline]
    fn visit_parts(
        &self,
        parts: &Rc<LayoutParts>,
        constraints: Constraints,
        query: CacheQuery,
        keep: KeepCheck,
    ) -> PartsVisit {
        let cache = parts.cache();
        if cache.is_plain_empty() {
            cache.set_epoch(self.cache_epoch);
            return PartsVisit::Measure;
        }
        if keep == KeepCheck::Allow
            && query == CacheQuery::Ask
            && !cache.has_self_dirt()
            && cache.epoch() >= self.cache_floor
            && let Some(hit) = parts.lookup_keep_or_leaf(constraints)
        {
            return match hit {
                KeptOrLeaf::Leaf(measured) => PartsVisit::Cached(measured),
                KeptOrLeaf::Kept(measured) => PartsVisit::Keep(KeptNode::new(parts, measured)),
            };
        }
        match self.visit_parts_miss(parts, constraints, query) {
            Some(cached) => PartsVisit::Cached(cached),
            None => PartsVisit::Measure,
        }
    }

    #[inline(never)]
    fn visit_parts_miss(
        &self,
        parts: &LayoutParts,
        constraints: Constraints,
        query: CacheQuery,
    ) -> Option<MeasuredNode> {
        let cache = parts.cache();
        let stale_epoch = cache.is_epoch_stale(self.cache_floor);
        if query.reuses() && !cache.has_any_dirt() {
            if stale_epoch {
                cache.activate(self.cache_epoch);
            } else if parts.reuse_measurement(constraints)
                && let Some(cached) = parts.held_measurement()
            {
                return Some(cached);
            } else {
                cache.set_epoch(self.cache_epoch);
            }
            cache.clear_measurement();
            return None;
        }
        let intrinsics = if !stale_epoch && !cache.has_any_dirt() {
            crate::widgets::nodes::IntrinsicCache::Keep
        } else {
            crate::widgets::nodes::IntrinsicCache::Drop
        };
        cache.prepare_measure(self.cache_epoch, intrinsics);
        None
    }

    #[inline]
    pub(super) fn visit_layout_node(
        &self,
        applier: &MemoryApplier,
        node_id: NodeId,
        node: &LayoutNode,
        constraints: Constraints,
        query: CacheQuery,
        dropped_parent_data: &mut DeferredParentDataDrop,
    ) -> LayoutNodeVisit {
        let keep = if Node::is_virtual(node) {
            KeepCheck::Forbid
        } else {
            KeepCheck::Allow
        };
        let parts = node.layout_parts();
        match self.visit_parts(parts, constraints, query, keep) {
            PartsVisit::Cached(measured) => LayoutNodeVisit::Cached(measured),
            PartsVisit::Keep(kept) => LayoutNodeVisit::Keep(kept),
            PartsVisit::Measure => {
                if !parts.cache().is_direct_ready() {
                    self.sync_dirty_node(applier, node_id, node, dropped_parent_data);
                }
                LayoutNodeVisit::Measure(Rc::clone(parts))
            }
        }
    }

    // Measures a layout node directly from its synced `LayoutParts` without
    // borrowing `MemoryApplier` or looking up `LayoutNode`.
    pub(super) fn measure_layout_parts(
        self: &Rc<Self>,
        node_id: NodeId,
        parts: &Rc<LayoutParts>,
        constraints: Constraints,
        mut query: CacheQuery,
    ) -> Result<MeasuredNode, NodeError> {
        loop {
            match self.visit_parts(parts, constraints, query, KeepCheck::Allow) {
                PartsVisit::Cached(measured) => return Ok(measured),
                PartsVisit::Measure => break,
                PartsVisit::Keep(kept_node) => {
                    if let Some(kept) = self.keep_measurement(node_id, constraints, kept_node)? {
                        return Ok(kept);
                    }
                    if !parts.cache().is_direct_ready() {
                        return self.measure_node(node_id, constraints, CacheQuery::Reuse);
                    }
                    query = CacheQuery::Reuse;
                }
            }
        }
        self.measure_changed_layout_parts_node(node_id, parts, constraints)
    }

    pub(super) fn read_child_parent_data(
        &self,
        child: &LayoutParts,
    ) -> Option<crate::modifier::SharedParentData> {
        let record = child.record();
        let child_id = record.child_id();
        let applier = self.applier.try_borrow().ok()?;
        if record.is_layout_node() {
            applier
                .typed_ref::<LayoutNode>(child_id)
                .map(LayoutNode::parent_data)
        } else {
            applier
                .typed_ref::<crate::subcompose_layout::SubcomposeLayoutNode>(child_id)
                .map(crate::subcompose_layout::SubcomposeLayoutNode::parent_data)
        }
    }

    // Refreshes a bound child's cached parent data on demand after its
    // modifiers changed while its parent skipped child rebinding.
    #[cold]
    #[inline(never)]
    pub(super) fn refresh_child_parent_data(&self, child: &LayoutParts) {
        let Some(data) = self.read_child_parent_data(child) else {
            return;
        };
        let record = child.record();
        let old = record.set_parent_data(data);
        record.mark_parent_data_synced(child.cache().revision());
        drop(old);
    }
}
