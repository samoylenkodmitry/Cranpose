// Visiting a layout node before measuring it: cache reuse, kept-measurement
// entry, and binding its parts for measurement.

use std::rc::Rc;

use cranpose_core::Node;
use cranpose_ui_layout::Constraints;

use super::{
    CacheQuery, LayoutBuilderState, MeasuredNode, ModifierChainInputs,
    keep_measurement::{self, KeptNode},
    layout_child_measure_state::{ChildPass, ReboundChildren},
};
use crate::widgets::nodes::{LayoutNode, LayoutParts};

pub(super) enum LayoutNodeVisit {
    Cached(MeasuredNode),
    // Only nodes below this one changed: its measurement holds unless a
    // changed child measures differently.
    Keep(KeptNode),
    Measure(LayoutNodeMeasure),
}

pub(super) struct LayoutNodeMeasure {
    pub(super) parts: Rc<LayoutParts>,
    pub(super) chain: ModifierChainInputs,
    pub(super) children: ReboundChildren,
}

impl LayoutNodeMeasure {
    #[inline]
    pub(super) fn bind(node: &LayoutNode, pass: (ChildPass, &LayoutBuilderState)) -> Self {
        let parts = Rc::clone(node.layout_parts());
        let (chain, children) = {
            let mut runtime_state = parts.runtime_state().borrow_mut();
            let chain = runtime_state.bind_node(node);
            (chain, runtime_state.rebind_children(&node.children, pass))
        };
        Self {
            parts,
            chain,
            children,
        }
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "node visit and direct-parts dispatch live in their own module"
)]
impl LayoutBuilderState {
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
        LayoutNodeVisit::Measure(LayoutNodeMeasure::bind(node, (ChildPass::Measure, self)))
    }
}
