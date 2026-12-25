// Visiting a layout node before measuring it: direct-`LayoutParts` dispatch
// when children and modifiers are already synced, and fallback node sync
// through `MemoryApplier` when dirty.

use std::rc::Rc;

use cranpose_core::{Node, NodeError, NodeId};
use cranpose_ui_layout::Constraints;

use super::{
    CacheQuery, LayoutBuilderState, MeasuredNode,
    keep_measurement::{self, KeptNode},
};
use crate::widgets::nodes::{LayoutNode, LayoutParts};

pub(super) enum LayoutNodeVisit {
    Cached(MeasuredNode),
    // Only nodes below this one changed: its measurement holds unless a
    // changed child measures differently.
    Keep(KeptNode),
    Measure(Rc<LayoutParts>),
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "node visit and direct-parts dispatch live in their own module"
)]
impl LayoutBuilderState {
    pub(super) fn sync_node_modifiers(&self, node: &LayoutNode) {
        let parts = node.layout_parts();
        if !parts.cache().modifier_dirty() {
            return;
        }
        let mut runtime_state = parts.runtime_state().borrow_mut();
        runtime_state.sync_node(node, self);
        if !Node::is_virtual(node) && runtime_state.coordinator_chain.has_valid_revision() {
            parts.cache().clear_modifier_dirty();
        }
    }

    pub(super) fn visit_layout_node(
        &self,
        node: &mut LayoutNode,
        constraints: Constraints,
        query: CacheQuery,
    ) -> LayoutNodeVisit {
        let parts = node.layout_parts();
        if parts.cache().is_plain_empty() {
            parts.cache().set_epoch(self.cache_epoch);
        } else {
            if let Some(measured) = query.measurement_to_keep(node, constraints, self.cache_floor) {
                return if keep_measurement::try_keep_layout_leaf(node, parts, constraints) {
                    LayoutNodeVisit::Cached(measured)
                } else {
                    LayoutNodeVisit::Keep(KeptNode::new(parts, measured))
                };
            }
            parts.activate_cache(self.cache_epoch);
            if query.reuses()
                && !Node::layout_dirty(node)
                && parts.reuse_measurement(constraints)
                && let Some(cached) = parts.held_measurement()
            {
                node.clear_needs_measure();
                node.clear_needs_layout();
                return LayoutNodeVisit::Cached(cached);
            }
            parts.cache().clear_measurement();
        }
        self.sync_node_modifiers(node);
        LayoutNodeVisit::Measure(Rc::clone(parts))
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
        let cache = parts.cache();
        loop {
            if cache.is_plain_empty() {
                cache.set_epoch(self.cache_epoch);
                break;
            }
            let dirt = cache.dirt();
            if query == CacheQuery::Ask
                && !dirt.measure
                && !dirt.layout
                && cache.epoch() >= self.cache_floor
                && let Some(measured) = parts.cached_measurement(constraints)
            {
                if parts.runtime_state().borrow().children.is_none() {
                    parts.store_kept_measurement(constraints);
                    cache.clear_layout_dirt();
                    return Ok(measured);
                }
                if let Some(kept) =
                    self.keep_measurement(constraints, KeptNode::new(parts, measured))?
                {
                    return Ok(kept);
                }
                if !cache.is_direct_ready() {
                    return self.measure_node(node_id, constraints, CacheQuery::Reuse);
                }
                query = CacheQuery::Reuse;
                continue;
            }
            parts.activate_cache(self.cache_epoch);
            if query.reuses()
                && !dirt.any()
                && parts.reuse_measurement(constraints)
                && let Some(cached) = parts.held_measurement()
            {
                cache.clear_measure_and_layout_dirt();
                return Ok(cached);
            }
            cache.clear_measurement();
            break;
        }
        self.measure_changed_layout_parts(node_id, parts, constraints)
    }

    // Refreshes a layout child's cached parent data on demand after its
    // modifiers changed while its parent skipped child rebinding.
    #[cold]
    #[inline(never)]
    pub(super) fn refresh_child_parent_data(&self, child: &LayoutParts) {
        let record = child.record();
        let child_id = record.child_id();
        let data = self.applier.try_borrow().ok().and_then(|applier| {
            applier
                .typed_ref::<LayoutNode>(child_id)
                .map(LayoutNode::parent_data)
        });
        let Some(data) = data else {
            return;
        };
        let old = record.set_parent_data(data);
        record.sync_revision(child.cache().revision());
        child.cache().clear_parent_data_dirty();
        drop(old);
    }
}
