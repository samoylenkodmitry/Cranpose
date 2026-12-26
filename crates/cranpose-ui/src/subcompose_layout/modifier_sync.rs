use cranpose_foundation::{
    InvalidationKind, ModifierInvalidation, ModifierInvalidations, NodeCapabilities,
};

use super::SubcomposeLayoutNode;
use crate::modifier::{ElementMatch, Modifier};

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl SubcomposeLayoutNode {
    /// Replaces the modifier chain and invalidates the layout, draw, pointer input and semantics
    /// work that the changed modifier nodes affect.
    pub fn set_modifier(&mut self, modifier: Modifier) {
        let prev_caps = self.modifier_capabilities;
        let (invalidations, modifier_changed) = self.set_modifier_collect(modifier);
        if modifier_changed
            && (prev_caps | self.modifier_capabilities).contains(NodeCapabilities::PARENT_DATA)
        {
            self.parts.record().mark_parent_data_dirty();
        }
        self.dispatch_modifier_invalidations(&invalidations, prev_caps);
        self.mark_modifier_slices_dirty();
        crate::modal_nodes::reach_changed(self.id.get());
        if modifier_changed {
            self.request_semantics_update();
        }
    }

    pub(super) fn set_modifier_collect(
        &mut self,
        modifier: Modifier,
    ) -> (ModifierInvalidations, bool) {
        let modifier_changed = !self
            .modifier_chain
            .holds(&modifier, ElementMatch::Structural);
        self.modifier_chain.set_debug_logging(self.debug_modifiers);
        let invalidations = self.modifier_chain.update_on_node(self.id.get(), &modifier);
        self.modifier_capabilities = self.modifier_chain.capabilities();

        (invalidations, modifier_changed)
    }

    pub(super) fn dispatch_modifier_invalidations(
        &self,
        invalidations: &[ModifierInvalidation],
        prev_caps: NodeCapabilities,
    ) {
        let curr_caps = self.modifier_capabilities();
        for invalidation in invalidations {
            let invalidation_caps = invalidation.capabilities();
            let has_capability = |capability| {
                curr_caps.contains(capability)
                    || prev_caps.contains(capability)
                    || invalidation_caps.contains(capability)
            };
            match invalidation.kind() {
                InvalidationKind::Layout => {
                    if has_capability(NodeCapabilities::LAYOUT) {
                        if has_capability(NodeCapabilities::PARENT_DATA) {
                            self.parts.record().mark_parent_data_dirty();
                        }
                        self.mark_needs_measure();
                        if let Some(id) = self.id.get() {
                            if cranpose_core::composer_context::try_with_composer(|_| ()).is_some()
                            {
                                cranpose_core::bubble_measure_dirty_in_composer(id);
                            } else {
                                crate::schedule_layout_repass(id);
                            }
                        }
                    }
                }
                InvalidationKind::Draw => {
                    if has_capability(NodeCapabilities::DRAW) {
                        self.mark_needs_redraw();
                    }
                }
                InvalidationKind::PointerInput => {
                    if has_capability(NodeCapabilities::POINTER_INPUT) {
                        self.mark_needs_pointer_pass();
                        crate::request_pointer_invalidation();
                        if let Some(id) = self.id.get() {
                            crate::schedule_pointer_repass(id);
                        }
                    }
                }
                InvalidationKind::Semantics => {
                    self.request_semantics_update();
                }
                InvalidationKind::Focus => {
                    if has_capability(NodeCapabilities::FOCUS) {
                        self.mark_needs_focus_sync();
                        crate::request_focus_invalidation();
                        if let Some(id) = self.id.get() {
                            crate::schedule_focus_invalidation(id);
                        }
                    }
                }
            }
        }
    }
}
