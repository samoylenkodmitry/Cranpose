use super::{
    InvalidationKind, ModifierInvalidation, ModifierInvalidations, ModifierNodeContext,
    NodeCapabilities,
};

/// Lightweight [`ModifierNodeContext`] implementation that records
/// invalidation requests and update signals.
///
/// The context intentionally avoids leaking runtime details so the core
/// crate can evolve independently from higher level UI crates. It simply
/// stores the sequence of requested invalidation kinds and whether an
/// explicit update was requested. Callers can inspect or drain this state
/// after driving a [`super::ModifierNodeChain`] reconciliation pass.
#[derive(Debug, Clone)]
pub struct BasicModifierNodeContext {
    invalidations: ModifierInvalidations,
    invalidation_slots: [u8; 5],
    update_requested: bool,
    any_invalidation: bool,
    recorded_capabilities: NodeCapabilities,
    active_capabilities: smallvec::SmallVec<[NodeCapabilities; 4]>,
    node_id: Option<cranpose_core::NodeId>,
}

impl Default for BasicModifierNodeContext {
    fn default() -> Self {
        Self {
            invalidations: ModifierInvalidations::new(),
            invalidation_slots: [0; 5],
            update_requested: false,
            any_invalidation: false,
            recorded_capabilities: NodeCapabilities::from_raw(NodeCapabilities::ALL_KNOWN_BITS),
            active_capabilities: smallvec::SmallVec::new(),
            node_id: None,
        }
    }
}

impl BasicModifierNodeContext {
    /// Creates a new empty context.
    pub fn new() -> Self {
        Self::default()
    }

    /// A context for filling an unattached node, recording only pointer-input
    /// and focus invalidations that initial fill dispatches.
    pub fn for_fill(node_id: Option<cranpose_core::NodeId>) -> Self {
        Self {
            recorded_capabilities: NodeCapabilities::POINTER_INPUT | NodeCapabilities::FOCUS,
            node_id,
            ..Self::default()
        }
    }

    /// A context for mounting a newly made node under a newly made parent,
    /// recording only draw, pointer-input and focus invalidations.
    pub fn for_made_mount(node_id: cranpose_core::NodeId) -> Self {
        Self {
            recorded_capabilities: NodeCapabilities::DRAW
                | NodeCapabilities::POINTER_INPUT
                | NodeCapabilities::FOCUS,
            node_id: Some(node_id),
            ..Self::default()
        }
    }

    /// A context for the modifier nodes of node `node_id`, holding
    /// `invalidations` an earlier operation left for this one to report.
    pub fn for_node(
        node_id: Option<cranpose_core::NodeId>,
        invalidations: ModifierInvalidations,
    ) -> Self {
        let mut invalidation_slots = [0_u8; 5];
        for (i, entry) in invalidations.iter().enumerate() {
            if let Ok(slot) = u8::try_from(i + 1) {
                invalidation_slots[entry.kind() as usize] = slot;
            }
        }
        let any_invalidation = !invalidations.is_empty();
        Self {
            invalidations,
            invalidation_slots,
            any_invalidation,
            node_id,
            ..Self::default()
        }
    }

    /// Returns the ordered list of invalidation kinds that were requested
    /// since the last call to `clear_invalidations`. Duplicate requests for
    /// the same kind are coalesced.
    pub fn invalidations(&self) -> &[ModifierInvalidation] {
        &self.invalidations
    }

    /// Returns whether any invalidation was requested since the last clear or
    /// take, including kinds filtered out by [`Self::for_fill`].
    pub fn has_invalidations(&self) -> bool {
        self.any_invalidation
    }

    /// Removes all currently recorded invalidation kinds.
    pub fn clear_invalidations(&mut self) {
        self.invalidations.clear();
        self.invalidation_slots = [0; 5];
        self.any_invalidation = false;
    }

    /// Drains the recorded invalidations and returns them to the caller.
    pub fn take_invalidations(&mut self) -> ModifierInvalidations {
        self.invalidation_slots = [0; 5];
        self.any_invalidation = false;
        std::mem::take(&mut self.invalidations)
    }

    /// Returns whether an update was requested since the last call to
    /// `take_update_requested`.
    pub fn update_requested(&self) -> bool {
        self.update_requested
    }

    /// Returns whether an update was requested and clears the flag.
    pub fn take_update_requested(&mut self) -> bool {
        std::mem::take(&mut self.update_requested)
    }

    /// Sets the node ID associated with this context.
    pub fn set_node_id(&mut self, id: Option<cranpose_core::NodeId>) {
        self.node_id = id;
    }

    fn push_invalidation(&mut self, kind: InvalidationKind) {
        let base = self.current_capabilities();
        self.push_invalidation_with_capabilities(kind, base);
    }

    fn push_invalidation_with_capabilities(
        &mut self,
        kind: InvalidationKind,
        base: NodeCapabilities,
    ) {
        self.any_invalidation = true;
        let kind_cap = NodeCapabilities::for_invalidation(kind);
        if !self.recorded_capabilities.contains(kind_cap) {
            return;
        }
        let capabilities = base | kind_cap;
        let slot = &mut self.invalidation_slots[kind as usize];
        if *slot == 0 {
            if let Ok(next) = u8::try_from(self.invalidations.len() + 1) {
                *slot = next;
            }
            self.invalidations
                .push(ModifierInvalidation::new(kind, capabilities));
        } else {
            let existing = &mut self.invalidations[usize::from(*slot - 1)];
            *existing = ModifierInvalidation::new(kind, existing.capabilities() | capabilities);
        }
    }

    fn current_capabilities(&self) -> NodeCapabilities {
        self.active_capabilities
            .last()
            .copied()
            .unwrap_or_else(NodeCapabilities::empty)
    }
}

impl ModifierNodeContext for BasicModifierNodeContext {
    fn invalidate(&mut self, kind: InvalidationKind) {
        self.push_invalidation(kind);
    }

    fn invalidate_capabilities(&mut self, capabilities: NodeCapabilities) {
        const INVALIDATING_BITS: u32 = NodeCapabilities::LAYOUT.bits()
            | NodeCapabilities::DRAW.bits()
            | NodeCapabilities::POINTER_INPUT.bits()
            | NodeCapabilities::SEMANTICS.bits()
            | NodeCapabilities::FOCUS.bits();
        if (capabilities.bits() & INVALIDATING_BITS) != 0 {
            self.any_invalidation = true;
        }
        let capabilities =
            NodeCapabilities::from_raw(capabilities.bits() & self.recorded_capabilities.bits());
        if capabilities.is_empty() {
            return;
        }
        if capabilities.contains(NodeCapabilities::LAYOUT) {
            self.push_invalidation_with_capabilities(InvalidationKind::Layout, capabilities);
        }
        if capabilities.contains(NodeCapabilities::DRAW) {
            self.push_invalidation_with_capabilities(InvalidationKind::Draw, capabilities);
        }
        if capabilities.contains(NodeCapabilities::POINTER_INPUT) {
            self.push_invalidation_with_capabilities(InvalidationKind::PointerInput, capabilities);
        }
        if capabilities.contains(NodeCapabilities::SEMANTICS) {
            self.push_invalidation_with_capabilities(InvalidationKind::Semantics, capabilities);
        }
        if capabilities.contains(NodeCapabilities::FOCUS) {
            self.push_invalidation_with_capabilities(InvalidationKind::Focus, capabilities);
        }
    }

    fn request_update(&mut self) {
        self.update_requested = true;
    }

    fn push_active_capabilities(&mut self, capabilities: NodeCapabilities) {
        self.active_capabilities.push(capabilities);
    }

    fn pop_active_capabilities(&mut self) {
        self.active_capabilities.pop();
    }

    fn node_id(&self) -> Option<cranpose_core::NodeId> {
        self.node_id
    }
}
