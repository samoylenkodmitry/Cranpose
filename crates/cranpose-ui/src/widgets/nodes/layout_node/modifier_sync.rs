use std::rc::Rc;

use cranpose_foundation::{
    InvalidationKind, ModifierInvalidation, ModifierInvalidations, NodeCapabilities,
};

use super::{
    InvalidationDispatch, LayoutNode, ModifierApply, resolve_modifier_local_from_parent_chain,
};
use crate::{
    modifier::{
        InPlaceUpdate, Modifier, ModifierLocalToken, ModifierNodeSlices, ModifierSlicesRef,
        NodeSlices, NodeSlicesGuard, slice_storage,
    },
    text_modifier_node::TextModifierElement,
};

#[derive(Clone, Copy)]
enum ChainShape {
    Packed,
    Elements,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChainSyncKind {
    Full,
    InPlaceNode,
    InPlaceMeasure,
    InPlaceResolved,
}

impl ChainSyncKind {
    #[inline]
    fn from_in_place(reach: crate::modifier::InPlaceReach) -> Self {
        match reach {
            crate::modifier::InPlaceReach::Node => Self::InPlaceNode,
            crate::modifier::InPlaceReach::Measure => Self::InPlaceMeasure,
            crate::modifier::InPlaceReach::Resolved => Self::InPlaceResolved,
        }
    }

    #[inline]
    fn is_in_place(self) -> bool {
        self != Self::Full
    }
}

impl LayoutNode {
    fn record_source_trace(&mut self) {
        #[cfg(feature = "inspection")]
        {
            let trace = cranpose_core::source_trace::current_source_trace();
            if !trace.is_empty() {
                self.source_trace = trace;
            }
        }
    }

    /// Replaces the node's modifier and updates its modifier chain, invalidating the work that the
    /// change affects.
    #[inline(never)]
    pub fn set_modifier(&mut self, modifier: Modifier) {
        self.record_source_trace();
        if let Some(packed) = modifier.as_packed() {
            let reads_locals = self
                .modifier_capabilities()
                .contains(NodeCapabilities::MODIFIER_LOCALS);
            if let Some(matched) = self.modifier_chain.match_packed_for_set(packed) {
                if matched.equal && !reads_locals {
                    return;
                }
                let update = matched.in_place;
                let modifier_changed = update.is_some() || !matched.structural;
                self.sync_modifier_chain_packed(&modifier, packed, update, ModifierApply::Set);
                if modifier_changed {
                    self.parts.clear_cache();
                    self.request_semantics_update();
                }
                return;
            }
        }
        // Unpack a packed modifier once for both the match check and any sync.
        modifier.with_elements(|elements| self.set_modifier_elements(&modifier, elements));
    }

    fn set_modifier_elements(
        &mut self,
        modifier: &Modifier,
        elements: &[cranpose_foundation::DynModifierElement],
    ) {
        let reads_locals = self
            .modifier_capabilities()
            .contains(NodeCapabilities::MODIFIER_LOCALS);
        // An equal modifier leaves every element's node as it was. Only a
        // chain reading modifier locals resyncs, since its parent may now
        // provide others.
        let matched = self.modifier_chain.match_elements_for_set(elements);
        if matched.equal && !reads_locals {
            return;
        }
        // A change only in elements nothing else reads, as a ticker's text
        // or an animated size, keeps the slices the chain gave.
        let update = matched.in_place;
        let modifier_changed = update.is_some() || !matched.structural;
        self.sync_modifier_chain_elements(modifier, elements, update, None, ModifierApply::Set);
        if modifier_changed {
            self.parts.clear_cache();
            self.request_semantics_update();
        }
    }

    pub(crate) fn apply_modifier(
        &mut self,
        modifier: &Modifier,
        text: Option<&mut Option<TextModifierElement>>,
        mode: ModifierApply,
    ) {
        if matches!(mode, ModifierApply::Set) {
            self.record_source_trace();
        }
        let non_draw_change = self.sync_modifier_chain(modifier, None, text, mode);
        if matches!(mode, ModifierApply::Set) && non_draw_change {
            self.parts.clear_cache();
            self.request_semantics_update();
        }
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[inline]
    fn sync_parts_fresh(
        parts: &mut Rc<crate::widgets::nodes::LayoutParts>,
        sync: impl FnOnce(&mut crate::layout::LayoutRuntimeState) -> bool,
    ) {
        let synced = if let Some(unique) = Rc::get_mut(parts) {
            sync(unique.runtime_state_mut())
        } else {
            sync(&mut parts.runtime_state().borrow_mut())
        };
        if synced {
            parts.cache().clear_modifier_dirty();
        }
    }

    pub(crate) fn fill_fresh_packed(&mut self, packed: crate::modifier::packed::Packed) -> bool {
        if self.id.get().is_some()
            || cranpose_core::Node::is_virtual(self)
            || !self.modifier_chain.init_fresh_packed(packed)
        {
            return false;
        }
        let caps = self.modifier_capabilities();
        if caps.intersects(NodeCapabilities::DRAW) {
            self.mark_modifier_slices_dirty();
        }
        #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
        {
            let revision = self
                .modifier_chain
                .revision()
                .map_or(0, std::num::NonZeroU32::get);
            let density_id = self.density_id;
            let direction = self.modifier_chain.layout_direction();
            Self::sync_parts_fresh(&mut self.parts, |state| {
                if !caps.contains(NodeCapabilities::LAYOUT) {
                    state.sync_fresh_empty(revision, density_id)
                } else {
                    state.sync_fresh_packed(&packed, direction, revision, density_id)
                }
            });
        }
        true
    }

    pub(crate) fn can_fill_fresh_text_node(&self) -> bool {
        self.id.get().is_none()
            && !cranpose_core::Node::is_virtual(self)
            && self.modifier_chain.can_init_fresh_chain()
    }

    pub(crate) fn fill_fresh_text_node(
        &mut self,
        text: crate::widgets::StaticText,
        style: crate::text::SharedTextStyle,
        options: crate::text::TextLayoutOptions,
    ) {
        let density_id = self.density_id;
        let handle = self
            .modifier_chain
            .init_fresh_text_node(text, style, options, density_id);
        self.mark_modifier_slices_dirty();
        #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
        if let Some(handle) = handle {
            let revision = std::num::NonZeroU32::MIN.get();
            Self::sync_parts_fresh(&mut self.parts, |state| {
                state.sync_fresh_text_slab(handle, revision, density_id)
            });
        }
        #[cfg(any(target_arch = "wasm32", target_os = "espidf"))]
        let _ = handle;
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    pub(crate) fn fill_fresh_empty(&mut self) {
        if self.id.get().is_some()
            || cranpose_core::Node::is_virtual(self)
            || self.is_window_root()
            || !self.modifier_chain.chain().is_empty()
            || self.modifier_chain.chain().is_attached()
        {
            return;
        }
        let revision = self.modifier_chain.ensure_fresh_revision();
        let density_id = self.density_id;
        Self::sync_parts_fresh(&mut self.parts, |state| {
            state.sync_fresh_empty(revision, density_id)
        });
    }

    // Eagerly syncs a freshly filled node's coordinator chain while its
    // modifier chain and parts are already in L1, letting fresh leaves take
    // the direct-`LayoutParts` path on their first measure pass.
    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[cold]
    #[inline(never)]
    pub(crate) fn sync_fresh_coordinator_chain(&mut self) {
        if !self.parts.cache().modifier_dirty()
            || self.is_window_root()
            || cranpose_core::Node::is_virtual(self)
        {
            return;
        }
        let Self {
            parts,
            modifier_chain,
            density_id,
            ..
        } = self;
        let density_id = *density_id;
        if modifier_chain.chain().is_empty() && !modifier_chain.chain().is_attached() {
            let revision = modifier_chain.ensure_fresh_revision();
            Self::sync_parts_fresh(parts, |state| state.sync_fresh_empty(revision, density_id));
            return;
        }
        Self::sync_parts_fresh(parts, |state| {
            state.sync_fresh_chain(modifier_chain, density_id)
        });
    }

    // The node after `modifier`'s elements in the node's chain, when the
    // chain holds them and that one node more, and a set of an equal
    // modifier would leave the chain as it is: `None` too for a chain that
    // reads modifier locals, which a set syncs again.
    // Passes the `TextModifierNode` after `modifier` (or the sole chain node
    // when `modifier` is empty) mutably to `f` when no entry reads locals.
    #[inline]
    pub(crate) fn with_text_node_after<R>(
        &self,
        modifier: &Modifier,
        f: impl FnOnce(&mut crate::text_modifier_node::TextModifierNode) -> R,
    ) -> Option<R> {
        self.modifier_chain.with_text_node_after(modifier, f)
    }

    // Reconciles the chain with `modifier` and an optional stack-held text tail.
    // Returns whether anything other than a draw-only update changed.
    #[inline(never)]
    pub(super) fn sync_modifier_chain(
        &mut self,
        modifier: &Modifier,
        in_place: Option<InPlaceUpdate>,
        text_tail: Option<&mut Option<TextModifierElement>>,
        mode: ModifierApply,
    ) -> bool {
        if text_tail.is_none()
            && let Some(packed) = modifier.as_packed()
        {
            return self.sync_modifier_chain_packed(modifier, packed, in_place, mode);
        }
        modifier.with_elements(|elements| {
            self.sync_modifier_chain_elements(modifier, elements, in_place, text_tail, mode)
        })
    }

    #[inline(never)]
    fn sync_modifier_chain_packed(
        &mut self,
        modifier: &Modifier,
        packed: crate::modifier::packed::Packed,
        in_place: Option<InPlaceUpdate>,
        mode: ModifierApply,
    ) -> bool {
        self.run_chain_sync(mode, ChainShape::Packed, |chain, resolver, context| {
            if let Some(update) = in_place
                && chain.update_packed_in_place(packed, update, context)
            {
                return (
                    ChainSyncKind::from_in_place(update.reach),
                    ModifierInvalidations::new(),
                );
            }
            (
                ChainSyncKind::Full,
                chain.update_packed(modifier, packed, resolver, context),
            )
        })
    }

    // Reconciles the chain with already-unpacked `elements` and an optional
    // stack-held text tail.
    #[inline(never)]
    fn sync_modifier_chain_elements(
        &mut self,
        modifier: &Modifier,
        elements: &[cranpose_foundation::DynModifierElement],
        in_place: Option<InPlaceUpdate>,
        text_tail: Option<&mut Option<TextModifierElement>>,
        mode: ModifierApply,
    ) -> bool {
        self.run_chain_sync(mode, ChainShape::Elements, |chain, resolver, context| {
            if let Some(update) = in_place
                && chain.update_elements_in_place(modifier, elements, update, context)
            {
                return (
                    ChainSyncKind::from_in_place(update.reach),
                    ModifierInvalidations::new(),
                );
            }
            (
                ChainSyncKind::Full,
                chain.update_with_resolver_and_tail(
                    modifier, elements, text_tail, resolver, context,
                ),
            )
        })
    }

    fn run_chain_sync(
        &mut self,
        mode: ModifierApply,
        shape: ChainShape,
        reconcile: impl FnOnce(
            &mut crate::modifier::ModifierChainHandle,
            &mut crate::modifier::ModifierLocalAncestorResolver<'_>,
            &mut cranpose_foundation::BasicModifierNodeContext,
        ) -> (ChainSyncKind, ModifierInvalidations),
    ) -> bool {
        let prev_caps = self.modifier_capabilities();
        let prev_len = self.modifier_chain.chain().len();
        let start_parent = self.parent();
        let mut resolver = move |token: &ModifierLocalToken| {
            resolve_modifier_local_from_parent_chain(start_parent, token)
        };
        let is_unattached_fill = matches!(mode, ModifierApply::Fill) && self.id.get().is_none();
        let mut context = if is_unattached_fill {
            self.modifier_chain.fill_context(None)
        } else {
            self.modifier_chain.context(self.id.get())
        };
        let (sync_kind, modifier_local_invalidations) =
            reconcile(&mut self.modifier_chain, &mut resolver, &mut context);
        if is_unattached_fill {
            let curr_caps = self.modifier_capabilities();
            match shape {
                ChainShape::Packed => {
                    if curr_caps.intersects(NodeCapabilities::DRAW) {
                        self.mark_modifier_slices_dirty();
                    }
                }
                ChainShape::Elements => self.mark_modifier_slices_dirty(),
            }
            if curr_caps.contains(NodeCapabilities::WINDOW_ROOT) {
                self.note_semantics_layout_change();
            }
            for invalidation in context.invalidations() {
                match invalidation.kind() {
                    InvalidationKind::PointerInput
                        if curr_caps.contains(NodeCapabilities::POINTER_INPUT) =>
                    {
                        self.mark_needs_pointer_pass();
                        crate::request_pointer_invalidation();
                    }
                    InvalidationKind::Focus if curr_caps.contains(NodeCapabilities::FOCUS) => {
                        self.mark_needs_focus_sync();
                        crate::request_focus_invalidation();
                    }
                    _ => {}
                }
            }
            return true;
        }
        self.finish_chain_sync(
            prev_caps,
            prev_len,
            sync_kind,
            context,
            modifier_local_invalidations,
        )
    }

    fn finish_chain_sync(
        &self,
        prev_caps: NodeCapabilities,
        prev_len: usize,
        sync_kind: ChainSyncKind,
        mut context: cranpose_foundation::BasicModifierNodeContext,
        modifier_local_invalidations: ModifierInvalidations,
    ) -> bool {
        let curr_caps = self.modifier_capabilities();
        let structural = prev_len != self.modifier_chain.chain().len() || prev_caps != curr_caps;
        if structural {
            if prev_caps.contains(NodeCapabilities::WINDOW_ROOT)
                != curr_caps.contains(NodeCapabilities::WINDOW_ROOT)
            {
                self.note_semantics_layout_change();
            }
            let touched = prev_caps | curr_caps;
            if touched.intersects(NodeCapabilities::LAYOUT | NodeCapabilities::WINDOW_ROOT) {
                self.parts.cache().mark_modifier_dirty();
            }
            if touched.contains(NodeCapabilities::PARENT_DATA) {
                self.parts.record().mark_parent_data_dirty();
            }
        }
        let in_place = sync_kind.is_in_place();
        // An element updated in place reaches nothing, so the update leaves
        // the chain's reach as it was, and the modal count does not read it
        // again.
        if !in_place {
            self.forget_semantics_reach();
        }
        let mut invalidations = context.take_invalidations();
        // Most chains read no modifier locals: an extend by an empty list
        // still moves the list.
        if !modifier_local_invalidations.is_empty() {
            invalidations.extend(modifier_local_invalidations);
        }
        let non_draw_change = structural
            || invalidations
                .iter()
                .any(|inv| inv.kind() != InvalidationKind::Draw);
        self.dispatch_chain_update(&invalidations, prev_caps, sync_kind);
        // An update in place leaves the node's parent, capabilities and
        // modifier locals as the registry holds them.
        if !in_place {
            self.refresh_registry_state();
        }
        non_draw_change
    }

    // Dispatches `invalidations`, what an update of the chain asked for. An
    // update in place keeps the slices the chain gave, unless they are stale
    // already.
    fn dispatch_chain_update(
        &self,
        invalidations: &[ModifierInvalidation],
        prev_caps: NodeCapabilities,
        sync_kind: ChainSyncKind,
    ) {
        let keep_slices = sync_kind.is_in_place() && !self.flag(super::FLAG_SLICES_STALE);
        if !keep_slices {
            self.mark_modifier_slices_dirty();
        }
        let dispatch = match (keep_slices, sync_kind == ChainSyncKind::InPlaceNode) {
            (false, false) => InvalidationDispatch::Full,
            (true, false) => InvalidationDispatch::KeepSlices,
            (true, true) => InvalidationDispatch::KeepSlicesAndLayout,
            (false, true) => InvalidationDispatch::KeepLayout,
        };
        self.dispatch_modifier_invalidations_with_prev(invalidations, prev_caps, dispatch);
    }

    // Takes an update its caller made in place to the values of the chain's
    // last node, whose capabilities stay: what the node's capabilities
    // invalidate, a new measurement and new semantics.
    pub(crate) fn note_last_node_updated(&mut self) {
        let prev_caps = self.modifier_capabilities();
        let mut context = self.modifier_chain.context(self.id.get());
        self.modifier_chain.invalidate_last(&mut context);
        self.dispatch_chain_update(
            &context.take_invalidations(),
            prev_caps,
            ChainSyncKind::InPlaceNode,
        );
        self.parts.clear_cache();
        self.request_semantics_update();
    }

    #[inline]
    fn slices_freshness(&self) -> slice_storage::SlicesFreshness {
        if self.flag(super::FLAG_SLICES_STALE) {
            slice_storage::SlicesFreshness::Stale
        } else {
            slice_storage::SlicesFreshness::Fresh
        }
    }

    /// Collects the node's modifier slices when its modifier chain changed after the last
    /// collection. A scene calls it, so that reads find current slices.
    #[inline]
    pub fn update_modifier_slices(&mut self) {
        let freshness = self.slices_freshness();
        if slice_storage::update_node_slices(
            &mut self.modifier_chain,
            &self.parts,
            slice_storage::DensitySource::Id(self.density_id),
            freshness,
        ) {
            self.set_flag(super::FLAG_SLICES_STALE, false);
        }
    }

    /// Refreshes stale modifier slices if needed and returns a [`NodeSlices`]
    /// view alongside the node's child list in a single pass.
    #[inline]
    pub fn refresh_scene_slices_and_children(
        &mut self,
    ) -> (NodeSlices<'_>, crate::widgets::ChildIds<'_>) {
        let freshness = self.slices_freshness();
        let slices = slice_storage::refresh_node_slices(
            &mut self.modifier_chain,
            &self.parts,
            slice_storage::DensitySource::Id(self.density_id),
            freshness,
        );
        if freshness == slice_storage::SlicesFreshness::Stale {
            self.flags.set(self.flags.get() & !super::FLAG_SLICES_STALE);
        }
        (slices, self.children.ids())
    }

    /// Returns a [`NodeSlicesGuard`] for scene lowering without mutating the
    /// cached slices.
    #[inline]
    pub fn scene_slices(&self) -> NodeSlicesGuard<'_> {
        slice_storage::read_node_slices(
            &self.modifier_chain,
            &self.parts,
            slice_storage::DensitySource::Id(self.density_id),
            self.slices_freshness(),
        )
    }

    /// Whether the node's modifier chain changed after its modifier slices were last
    /// collected.
    #[inline]
    pub fn modifier_slices_stale(&self) -> bool {
        self.flag(super::FLAG_SLICES_STALE)
    }

    #[inline]
    pub(crate) fn mark_modifier_slices_dirty(&self) {
        self.set_flag(super::FLAG_SLICES_STALE, true);
    }

    /// Returns the node's current modifier slices without allocating a shared `Rc`
    /// for simple chains. After its chain changed and before the next scene collects
    /// them, it collects them for this read alone.
    pub fn modifier_slices(&self) -> ModifierSlicesRef {
        slice_storage::borrow_node_slices(
            &self.modifier_chain,
            &self.parts,
            self.density().density(),
            self.slices_freshness(),
        )
    }

    /// Returns the draw commands, pointer input handlers, text and graphics layer data collected
    /// from the modifier nodes. After its chain changed and before the next scene
    /// collects them, it collects them for this read alone.
    pub fn modifier_slices_snapshot(&mut self) -> Rc<ModifierNodeSlices> {
        let density = self.density().density();
        let freshness = self.slices_freshness();
        slice_storage::snapshot_node_slices(
            &mut self.modifier_chain,
            &self.parts,
            density,
            freshness,
        )
    }
}
