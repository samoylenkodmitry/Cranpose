use std::{cell::Cell, rc::Rc};

use cranpose_core::{NodeId, NodeIdCell, RecyclableShell};
use cranpose_foundation::{
    InvalidationKind, ModifierInvalidation, ModifierInvalidations, NodeCapabilities,
    SemanticsConfiguration,
};
use cranpose_ui_layout::MeasurePolicy;

use super::layout_invalidation_diag::log_layout_invalidation_dispatch;

mod modifier_sync;
mod tree_node;
use crate::{
    modifier::{
        Modifier, ModifierChainHandle, ModifierLocalsHandle, ModifierNodeSlices, Point,
        ResolvedModifiers, Size,
    },
    render_state::AppContext,
    widgets::{
        layout::{LayoutEnvironment, ModifierApply},
        nodes::{
            ChildPlacement, LayoutParts, LayoutState, NodeChildren, OwnedParts, PartsHandle,
            PartsIndex, PartsRef,
            layout_node_registry::{
                register_layout_node, resolve_modifier_local_from_parent_chain,
                unregister_layout_node,
            },
        },
    },
};

const FLAG_IS_VIRTUAL: u8 = 1 << 0;
const FLAG_NEEDS_SEMANTICS: u8 = 1 << 1;
const FLAG_DESCENDANT_NEEDS_SEMANTICS: u8 = 1 << 2;
const FLAG_NEEDS_REDRAW: u8 = 1 << 3;
const FLAG_NEEDS_POINTER_PASS: u8 = 1 << 4;
const FLAG_NEEDS_FOCUS_SYNC: u8 = 1 << 5;
const FLAG_DEBUG_MODIFIERS: u8 = 1 << 6;
const FLAG_SLICES_STALE: u8 = 1 << 7;

const REACH_PRESENT_BIT: u8 = 1 << 0;
const REACH_MODAL_BIT: u8 = 1 << 1;
const REACH_HIDDEN_BIT: u8 = 1 << 2;
const REACH_LIVE_STATE_BIT: u8 = 1 << 3;
const REACH_MASK: u8 =
    REACH_PRESENT_BIT | REACH_MODAL_BIT | REACH_HIDDEN_BIT | REACH_LIVE_STATE_BIT;
// Set when `set_parent_for_bubbling` set `parent` on an unattached node
// without a direct folded parent (`folded_parent()` returns `None`).
const BUBBLING_PARENT_ONLY_BIT: u8 = 1 << 4;
// Set while this node's runtime state holds `StoredMeasurePolicy::empty()`,
// so recomposition of `EmptyMeasurePolicy` skips the slab borrow completely.
const EMPTY_POLICY_BIT: u8 = 1 << 5;

#[derive(Clone, Copy, Default)]
struct PackedSemanticsReach(u8);

impl PackedSemanticsReach {
    const NONE: Self = Self(0);

    #[inline]
    fn with_reach(self, reach: cranpose_foundation::SemanticsReach) -> Self {
        let mut bits = (self.0 & !REACH_MASK) | REACH_PRESENT_BIT;
        if reach.is_modal {
            bits |= REACH_MODAL_BIT;
        }
        if reach.hidden {
            bits |= REACH_HIDDEN_BIT;
        }
        if reach.merges_live_state {
            bits |= REACH_LIVE_STATE_BIT;
        }
        Self(bits)
    }

    #[inline]
    fn clear_reach(self) -> Self {
        Self(self.0 & !REACH_MASK)
    }

    #[inline]
    fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[inline]
    fn bit(self, mask: u8) -> bool {
        (self.0 & mask) != 0
    }

    #[inline]
    fn set_bit(self, mask: u8) -> Self {
        Self(self.0 | mask)
    }

    #[inline]
    fn clear_bit(self, mask: u8) -> Self {
        Self(self.0 & !mask)
    }

    #[inline]
    fn get(self) -> Option<cranpose_foundation::SemanticsReach> {
        ((self.0 & REACH_PRESENT_BIT) != 0).then_some(cranpose_foundation::SemanticsReach {
            is_modal: (self.0 & REACH_MODAL_BIT) != 0,
            hidden: (self.0 & REACH_HIDDEN_BIT) != 0,
            merges_live_state: (self.0 & REACH_LIVE_STATE_BIT) != 0,
        })
    }
}

/// A node of the layout tree.
///
/// Its fields keep the order they are declared in: what a layout pass reads
/// for every child it binds comes first and fits one cache line, then what
/// measuring the node reads, then what composition reads. Layout reads
/// thousands of nodes a frame, and on a phone its cost is the lines it loads.
#[repr(C)]
pub struct LayoutNode {
    parts: OwnedParts,
    // The actual children of this node (folded view - includes virtual nodes as-is)
    pub(crate) children: NodeChildren,

    // Packed `FLAG_*` bits: virtual kind, dirty flags, debug flag, and slices staleness.
    flags: Cell<u8>,
    // The chain's modal and hidden flags, read by the modal count and the
    // modal walk: dropped whenever the chain syncs or semantics are
    // invalidated, the two ways its semantics change.
    semantics_reach: Cell<PackedSemanticsReach>,
    // Interned `Density` id (`0` = `Density::default()`), read by layout and slices.
    density_id: u16,
    owner_context_id: Cell<Option<crate::render_state::AppContextId>>,

    id: NodeIdCell,
    parent: NodeIdCell,
    modifier_slices: crate::modifier::SlicesStorage,
    // The node's modifier nodes, with the elements of the modifier last set:
    // the node keeps no modifier of its own.
    modifier_chain: ModifierChainHandle,
    /// Composable definitions responsible for this node, captured only for inspection builds.
    #[cfg(feature = "inspection")]
    pub source_trace: Rc<[cranpose_core::source_trace::SourceLocation]>,
}

#[cfg(not(feature = "inspection"))]
const _: () = assert!(
    size_of::<LayoutNode>() <= 112,
    "LayoutNode stays at most 112 B"
);

#[expect(
    clippy::multiple_inherent_impl,
    reason = "modifier sync in its own module"
)]
impl LayoutNode {
    /// Creates a node with `modifier` whose children `measure_policy` measures and places.
    pub fn new(modifier: Modifier, measure_policy: Rc<dyn MeasurePolicy>) -> Self {
        Self::new_with_virtual(
            modifier,
            crate::widgets::held_policy::StoredMeasurePolicy::from_rc(measure_policy),
            false,
            LayoutEnvironment::default(),
        )
    }

    /// Create a virtual LayoutNode for subcomposition slot containers.
    /// Virtual nodes are transparent - their children are flattened into parent's children list.
    pub fn new_virtual() -> Self {
        Self::new_with_virtual(
            Modifier::empty(),
            crate::widgets::held_policy::StoredMeasurePolicy::empty(),
            true,
            LayoutEnvironment::default(),
        )
    }

    // A node that waits in a recycle pool for the node that takes its place
    // whole. It holds no parts slot of its own and no chain: `OwnedParts::EMPTY`
    // avoids any TLS touch until `fill` allocates a slot.
    #[inline]
    fn flag(&self, bit: u8) -> bool {
        (self.flags.get() & bit) != 0
    }

    #[inline]
    fn set_flag(&self, bit: u8, value: bool) {
        let bits = self.flags.get();
        self.flags.set(if value { bits | bit } else { bits & !bit });
    }

    #[inline]
    fn new_recycled_shell(is_virtual: bool) -> Self {
        let shell = Self::without_modifier(
            OwnedParts::EMPTY,
            crate::density::DEFAULT_DENSITY_ID,
            is_virtual,
            LayoutEnvironment::default().direction,
        );
        shell
            .flags
            .set(if is_virtual { FLAG_IS_VIRTUAL } else { 0 });
        shell
    }

    // A shell for an emit that finds none pooled to fill.
    #[inline]
    pub(crate) fn bare_shell() -> Self {
        Self::new_recycled_shell(false)
    }

    // Makes this shell, which `shell` names, the node a composition makes in
    // `environment` with `modifier` and `measure_policy`, in the place it
    // lies, so its box takes no new node whole. A shell holds a made node's
    // values in every field but these, and holds `OwnedParts::EMPTY` until
    // filled.
    pub(crate) fn fill(
        &mut self,
        measure_policy: crate::widgets::held_policy::StoredMeasurePolicy,
        environment: LayoutEnvironment,
        _shell: RecyclableShell,
    ) {
        let Self {
            parts,
            children,
            flags,
            semantics_reach,
            density_id,
            owner_context_id,
            id,
            parent,
            modifier_slices: _,
            modifier_chain,
            #[cfg(feature = "inspection")]
            source_trace,
        } = self;
        debug_assert!(
            children.is_empty()
                && id.get().is_none()
                && parent.get().is_none()
                && owner_context_id.get().is_none()
                && semantics_reach.get().is_empty()
                && (flags.get() & !FLAG_IS_VIRTUAL) == 0,
            "only a shell fills"
        );
        let is_empty_policy = measure_policy.is_empty();
        *parts = OwnedParts::new(measure_policy);
        if is_empty_policy {
            semantics_reach.set(semantics_reach.get().set_bit(EMPTY_POLICY_BIT));
        }
        *density_id = crate::density::intern_density(environment.density);
        flags.set(FLAG_NEEDS_SEMANTICS | FLAG_NEEDS_REDRAW);
        modifier_chain.set_layout_direction(environment.direction);
        #[cfg(feature = "inspection")]
        {
            *source_trace = cranpose_core::source_trace::current_source_trace();
        }
    }

    fn new_with_virtual(
        modifier: Modifier,
        measure_policy: crate::widgets::held_policy::StoredMeasurePolicy,
        is_virtual: bool,
        environment: LayoutEnvironment,
    ) -> Self {
        let is_empty_policy = measure_policy.is_empty();
        let parts = OwnedParts::new(measure_policy);
        let density_id = crate::density::intern_density(environment.density);
        let mut node = Self::without_modifier(parts, density_id, is_virtual, environment.direction);
        if is_empty_policy {
            node.semantics_reach
                .set(node.semantics_reach.get().set_bit(EMPTY_POLICY_BIT));
        }
        node.sync_modifier_chain(&modifier, None, None, ModifierApply::Set);
        node
    }

    // A node with `parts` whose chain no modifier has reached yet.
    #[inline]
    fn without_modifier(
        parts: OwnedParts,
        density_id: u16,
        is_virtual: bool,
        direction: cranpose_ui_layout::LayoutDirection,
    ) -> Self {
        let initial_flags =
            FLAG_NEEDS_SEMANTICS | FLAG_NEEDS_REDRAW | if is_virtual { FLAG_IS_VIRTUAL } else { 0 };
        Self {
            #[cfg(feature = "inspection")]
            source_trace: cranpose_core::source_trace::current_source_trace(),
            modifier_chain: ModifierChainHandle::detached(direction),
            density_id,
            children: NodeChildren::Empty,
            flags: Cell::new(initial_flags),
            semantics_reach: Cell::new(PackedSemanticsReach::NONE),
            parent: NodeIdCell::new(None),
            id: NodeIdCell::new(None),
            owner_context_id: Cell::new(None),
            modifier_slices: crate::modifier::SlicesStorage::default(),
            parts,
        }
    }

    /// The node's children, in the order they were inserted, virtual nodes as they are.
    pub fn children(&self) -> super::ChildIds<'_> {
        self.children.ids()
    }

    /// Returns the modifier that was last set on this node.
    pub fn modifier(&self) -> Modifier {
        self.modifier_chain.modifier()
    }

    /// Collects the node's modifier slices when its modifier chain changed after the last
    /// collection. A scene calls it, so that reads find current slices.
    #[inline]
    pub fn update_modifier_slices(&mut self) {
        if self.flag(FLAG_SLICES_STALE) {
            let source = crate::modifier::SlicesSource {
                chain: self.modifier_chain.chain(),
                parts: self.parts.handle(),
                density: self.density().density(),
            };
            self.modifier_slices.collect(&source);
            self.set_flag(FLAG_SLICES_STALE, false);
        }
    }

    fn slices_source(&self) -> crate::modifier::SlicesSource<'_> {
        crate::modifier::SlicesSource {
            chain: self.modifier_chain.chain(),
            parts: self.parts.handle(),
            density: self.density().density(),
        }
    }

    /// Whether the node's modifier chain changed after its modifier slices were last
    /// collected.
    pub fn modifier_slices_stale(&self) -> bool {
        self.flag(FLAG_SLICES_STALE)
    }

    #[inline]
    pub(crate) fn mark_modifier_slices_dirty(&self) {
        self.set_flag(FLAG_SLICES_STALE, true);
    }

    #[cfg(test)]
    fn dispatch_modifier_invalidations(&self, invalidations: &[ModifierInvalidation]) {
        self.dispatch_modifier_invalidations_with_prev(
            invalidations,
            NodeCapabilities::empty(),
            false,
        );
    }

    /// Applies `invalidations` to the node. Each marks the slices for a
    /// rebuild unless `keep_slices`.
    fn dispatch_modifier_invalidations_with_prev(
        &self,
        invalidations: &[ModifierInvalidation],
        prev_caps: NodeCapabilities,
        keep_slices: bool,
    ) {
        let curr_caps = self.modifier_capabilities();
        for invalidation in invalidations {
            if !keep_slices {
                self.mark_modifier_slices_dirty();
            }
            let has_capability =
                |capability| curr_caps.contains(capability) || prev_caps.contains(capability);
            match invalidation.kind() {
                InvalidationKind::Layout => {
                    if has_capability(NodeCapabilities::LAYOUT) {
                        self.mark_needs_measure();
                        if let Some(id) = self.id.get() {
                            log_layout_invalidation_dispatch(
                                id,
                                invalidation,
                                curr_caps,
                                prev_caps,
                                &self.modifier_chain,
                            );
                            let inside_composition =
                                cranpose_core::composer_context::try_with_composer(|_| ())
                                    .is_some();
                            if inside_composition {
                                cranpose_core::bubble_measure_dirty_in_composer(id);
                            } else {
                                crate::schedule_layout_repass(id);
                            }
                        }
                    }
                }
                InvalidationKind::Draw => {
                    if has_capability(NodeCapabilities::DRAW)
                        || invalidation.capabilities().contains(NodeCapabilities::DRAW)
                    {
                        self.mark_needs_redraw();
                    }
                }
                InvalidationKind::PointerInput => {
                    if has_capability(NodeCapabilities::POINTER_INPUT) {
                        self.request_pointer_pass();
                    }
                }
                InvalidationKind::Semantics => {
                    self.request_semantics_update();
                }
                InvalidationKind::Focus => {
                    if has_capability(NodeCapabilities::FOCUS) {
                        self.request_focus_sync();
                    }
                }
            }
        }
    }

    // Applies `invalidations`, which the chain of a node made under a parent
    // made with it asked for as the node took its id. Such a node needs
    // measure, draw and semantics as it is made, and the attach of its new
    // subtree's root carries layout dirt and a structural change above it:
    // only pointer input and focus have passes of their own to tell, and the
    // frame a draw to request.
    fn dispatch_made_node_invalidations(&self, invalidations: &[ModifierInvalidation]) {
        let caps = self.modifier_capabilities();
        for invalidation in invalidations {
            match invalidation.kind() {
                InvalidationKind::Draw => {
                    if caps.contains(NodeCapabilities::DRAW)
                        || invalidation.capabilities().contains(NodeCapabilities::DRAW)
                    {
                        crate::request_render_invalidation();
                    }
                }
                InvalidationKind::PointerInput => {
                    if caps.contains(NodeCapabilities::POINTER_INPUT) {
                        self.request_pointer_pass();
                    }
                }
                InvalidationKind::Focus => {
                    if caps.contains(NodeCapabilities::FOCUS) {
                        self.request_focus_sync();
                    }
                }
                InvalidationKind::Layout | InvalidationKind::Semantics => {}
            }
        }
    }

    // Has the pointer pass read the node's pointer input again.
    fn request_pointer_pass(&self) {
        self.mark_needs_pointer_pass();
        crate::request_pointer_invalidation();
        if let Some(id) = self.id.get() {
            crate::schedule_pointer_repass(id);
        }
    }

    // Has the focus manager read the node's focus nodes again.
    fn request_focus_sync(&self) {
        self.mark_needs_focus_sync();
        crate::request_focus_invalidation();
        if let Some(id) = self.id.get() {
            crate::schedule_focus_invalidation(id);
        }
    }

    /// The grid this node was composed against.
    #[inline]
    pub fn density(&self) -> crate::density::Density {
        crate::density::density_by_id(self.density_id)
    }

    /// Records the grid the composition provided, re-measuring if it moved.
    pub fn set_density(&mut self, density: crate::density::Density) {
        let next = crate::density::intern_density(density);
        if self.density_id != next {
            self.density_id = next;
            self.parts.with(|parts, _| {
                parts.clear_cache();
                parts.cache().mark_needs_measure();
            });
            self.mark_modifier_slices_dirty();
        }
    }

    /// Updates relative modifier placement for this node's composition scope.
    pub fn set_layout_direction(&mut self, direction: crate::LayoutDirection) {
        if self.modifier_chain.set_layout_direction(direction) {
            self.parts.with(|parts, _| {
                parts.clear_cache();
                parts.cache().mark_needs_measure();
            });
            self.mark_modifier_slices_dirty();
        }
    }

    /// Replaces the measure policy and schedules a measure. Does nothing if `policy` is the same
    /// `Rc` as the current one.
    pub fn set_measure_policy(&mut self, policy: Rc<dyn MeasurePolicy>) {
        self.set_stored_measure_policy(crate::widgets::held_policy::StoredMeasurePolicy::from_rc(
            policy,
        ));
    }

    #[inline]
    pub(crate) fn has_empty_policy(&self) -> bool {
        self.semantics_reach.get().bit(EMPTY_POLICY_BIT)
    }

    pub(crate) fn set_stored_measure_policy(
        &mut self,
        policy: crate::widgets::held_policy::StoredMeasurePolicy,
    ) {
        let is_empty_policy = policy.is_empty();
        let (replaced, previous) = self.parts.with(|parts, _| {
            let (replaced, previous) = parts
                .runtime_state()
                .borrow_mut()
                .replace_measure_policy(policy);
            if replaced {
                parts.clear_cache();
                parts.cache().mark_needs_measure();
            }
            (replaced, previous)
        });
        let reach = self.semantics_reach.get();
        self.semantics_reach.set(if is_empty_policy {
            reach.set_bit(EMPTY_POLICY_BIT)
        } else {
            reach.clear_bit(EMPTY_POLICY_BIT)
        });
        // Drop any custom policy outside `PartsSlab` borrows.
        drop(previous);
        if replaced && let Some(id) = self.id.get() {
            cranpose_core::bubble_measure_dirty_in_composer(id);
        }
    }

    /// Mark this node as needing measure. Also marks it as needing layout.
    pub fn mark_needs_measure(&self) {
        self.parts
            .with(|parts, _| parts.cache().mark_needs_measure());
    }

    /// Mark this node as needing layout (but not necessarily measure).
    pub fn mark_needs_layout(&self) {
        self.parts
            .with(|parts, _| parts.cache().mark_needs_layout());
    }

    /// Mark this node as needing redraw without forcing measure/layout.
    pub fn mark_needs_redraw(&self) {
        self.set_flag(FLAG_NEEDS_REDRAW, true);
        if let Some(id) = self.id.get() {
            crate::schedule_draw_repass(id);
        }
        crate::request_render_invalidation();
    }

    /// Check if this node needs measure.
    pub fn needs_measure(&self) -> bool {
        self.parts.with(|parts, _| parts.cache().dirt().measure)
    }

    /// Check if this node needs layout.
    pub fn needs_layout(&self) -> bool {
        self.parts.with(|parts, _| parts.cache().dirt().layout)
    }

    /// Mark this node as needing semantics recomputation.
    pub fn mark_needs_semantics(&self) {
        self.set_flag(FLAG_NEEDS_SEMANTICS, true);
        self.forget_semantics_reach();
    }

    pub(crate) fn clear_needs_semantics(&self) {
        self.flags
            .set(self.flags.get() & !(FLAG_NEEDS_SEMANTICS | FLAG_DESCENDANT_NEEDS_SEMANTICS));
    }

    /// Returns true when this node's semantics or a descendant's need to be
    /// recomputed.
    pub fn needs_semantics(&self) -> bool {
        (self.flags.get() & (FLAG_NEEDS_SEMANTICS | FLAG_DESCENDANT_NEEDS_SEMANTICS)) != 0
    }

    /// Whether this node's own semantics changed since the tree last read
    /// them, as opposed to only a descendant's.
    pub(crate) fn semantics_changed(&self) -> bool {
        self.flag(FLAG_NEEDS_SEMANTICS)
    }

    /// Returns true when this node requested a redraw since the last render pass.
    pub fn needs_redraw(&self) -> bool {
        self.flag(FLAG_NEEDS_REDRAW)
    }

    /// Clears the pending redraw flag once the node has been drawn.
    pub fn clear_needs_redraw(&self) {
        self.set_flag(FLAG_NEEDS_REDRAW, false);
    }

    fn request_semantics_update(&self) {
        let bits = self.flags.get();
        let already_dirty = (bits & FLAG_NEEDS_SEMANTICS) != 0;
        self.flags.set(bits | FLAG_NEEDS_SEMANTICS);
        if already_dirty {
            return;
        }

        if let Some(id) = self.id.get() {
            cranpose_core::queue_semantics_invalidation(id);
        }
    }

    #[cfg(test)]
    pub(crate) fn clear_needs_measure(&self) {
        self.parts
            .with(|parts, _| parts.cache().clear_needs_measure());
    }

    #[cfg(test)]
    pub(crate) fn clear_needs_layout(&self) {
        self.parts
            .with(|parts, _| parts.cache().clear_layout_dirt());
    }

    /// Marks this node as needing a fresh pointer-input pass.
    pub fn mark_needs_pointer_pass(&self) {
        self.set_flag(FLAG_NEEDS_POINTER_PASS, true);
    }

    /// Returns true when pointer-input state needs to be recomputed.
    pub fn needs_pointer_pass(&self) -> bool {
        self.flag(FLAG_NEEDS_POINTER_PASS)
    }

    /// Clears the pointer-input dirty flag after hosts service it.
    pub fn clear_needs_pointer_pass(&self) {
        self.set_flag(FLAG_NEEDS_POINTER_PASS, false);
    }

    /// Marks this node as needing a focus synchronization.
    pub fn mark_needs_focus_sync(&self) {
        self.set_flag(FLAG_NEEDS_FOCUS_SYNC, true);
    }

    /// Returns true when focus state needs to be synchronized.
    pub fn needs_focus_sync(&self) -> bool {
        self.flag(FLAG_NEEDS_FOCUS_SYNC)
    }

    /// Clears the focus dirty flag after the focus manager processes it.
    pub fn clear_needs_focus_sync(&self) {
        self.set_flag(FLAG_NEEDS_FOCUS_SYNC, false);
    }

    /// Set this node's ID (called by applier after creation).
    pub fn set_node_id(&mut self, id: NodeId) {
        let invalidations = self.take_node_id(id);
        self.dispatch_modifier_invalidations_with_prev(
            &invalidations,
            NodeCapabilities::empty(),
            false,
        );
    }

    // Takes `id` and `parent` at once, as a node a pass made under a parent
    // it made takes them: the registry entry holds the parent from the
    // start, and the node joins the parent's children with no update of it.
    fn mount_under_made_parent(&mut self, parent: NodeId, id: NodeId) {
        self.parent.set(Some(parent));
        self.clear_bubbling_parent_only();
        let invalidations = self.take_node_id(id);
        if !invalidations.is_empty() {
            self.dispatch_made_node_invalidations(&invalidations);
        }
    }

    // Takes `id` as the node's id: the node registers under it and its chain
    // moves to it. Returns what the chain asks to invalidate for the move.
    fn take_node_id(&mut self, id: NodeId) -> ModifierInvalidations {
        let previous = self.id.replace(Some(id));
        if let Some(existing) = previous
            && let Some(owner_context_id) = self.owner_context_id.take()
        {
            unregister_layout_node(owner_context_id, existing);
        }
        // The new entry holds the node's parent, capabilities and modifier
        // locals as they are now.
        let owner_context_id = register_layout_node(id, self);
        self.owner_context_id.set(Some(owner_context_id));

        // The slices carry the node's id; they are collected again.
        self.set_flag(FLAG_SLICES_STALE, true);
        self.modifier_chain.move_to_node_on_mount(previous, id)
    }

    /// Get this node's ID.
    pub fn node_id(&self) -> Option<NodeId> {
        self.id.get()
    }

    /// Set this node's parent (called when node is added as child).
    /// Sets both folded_parent (direct) and parent (first non-virtual ancestor for bubbling).
    pub fn set_parent(&self, parent: NodeId) {
        // The registry holds the parent the node has; the same one again
        // changes nothing.
        if self.parent.get() == Some(parent) && !self.is_bubbling_parent_only() {
            return;
        }
        self.clear_bubbling_parent_only();
        self.parent.set(Some(parent));
        self.parts.detach_from_parent_record();
        self.refresh_registry_state();
    }

    /// Clear this node's parent (called when node is removed from parent).
    pub fn clear_parent(&self) {
        self.clear_bubbling_parent_only();
        self.parent.set(None);
        self.parts.detach_from_parent_record();
        self.refresh_registry_state();
    }

    /// Get this node's parent for dirty flag bubbling (may skip virtual nodes).
    pub fn parent(&self) -> Option<NodeId> {
        self.parent.get()
    }

    /// Get this node's direct parent (may be a virtual node).
    pub fn folded_parent(&self) -> Option<NodeId> {
        if self.is_bubbling_parent_only() {
            None
        } else {
            self.parent.get()
        }
    }

    /// Returns the padding, layout properties and offset that the modifier chain resolved to.
    pub fn resolved_modifiers(&self) -> ResolvedModifiers {
        self.modifier_chain.resolved_modifiers()
    }

    /// What the chain tells the parent's measure policy about this node.
    pub(crate) fn parent_data(&self) -> crate::modifier::SharedParentData {
        self.modifier_chain.parent_data()
    }

    /// Returns the union of the capabilities of all nodes in the modifier chain.
    pub fn modifier_capabilities(&self) -> NodeCapabilities {
        self.modifier_chain.capabilities()
    }

    /// Whether this node's modifier chain makes it the root of a separate
    /// window. Its parent lays out as if it had no size and its parent's
    /// scene skips it; its own scene starts here.
    pub fn is_window_root(&self) -> bool {
        self.modifier_capabilities()
            .contains(NodeCapabilities::WINDOW_ROOT)
    }

    /// Returns the capabilities of the chain's nodes counted from the head of the chain. Compose's
    /// `aggregateChildKindSet`.
    pub fn modifier_child_capabilities(&self) -> NodeCapabilities {
        self.modifier_chain.aggregate_child_capabilities()
    }

    /// Turns debug logging of the modifier chain on or off.
    pub fn set_debug_modifiers(&mut self, enabled: bool) {
        self.set_flag(FLAG_DEBUG_MODIFIERS, enabled);
        self.modifier_chain.set_debug_logging(enabled);
    }

    /// Returns whether debug logging of the modifier chain is on.
    pub fn debug_modifiers_enabled(&self) -> bool {
        self.flag(FLAG_DEBUG_MODIFIERS)
    }

    /// The node's modifier locals, or `None` while its modifiers have never
    /// provided or read one.
    pub fn modifier_locals_handle(&self) -> Option<ModifierLocalsHandle> {
        self.modifier_chain.modifier_locals_handle()
    }

    /// Returns whether the modifier chain contains layout modifier nodes.
    pub fn has_layout_modifier_nodes(&self) -> bool {
        self.modifier_capabilities()
            .contains(NodeCapabilities::LAYOUT)
    }

    /// Returns whether the modifier chain contains draw modifier nodes.
    pub fn has_draw_modifier_nodes(&self) -> bool {
        self.modifier_capabilities()
            .contains(NodeCapabilities::DRAW)
    }

    /// Returns whether the modifier chain contains pointer input modifier nodes.
    pub fn has_pointer_input_modifier_nodes(&self) -> bool {
        self.modifier_capabilities()
            .contains(NodeCapabilities::POINTER_INPUT)
    }

    /// Returns whether the modifier chain contains semantics modifier nodes.
    pub fn has_semantics_modifier_nodes(&self) -> bool {
        self.modifier_capabilities()
            .contains(NodeCapabilities::SEMANTICS)
    }

    /// Returns whether the modifier chain contains focus modifier nodes.
    pub fn has_focus_modifier_nodes(&self) -> bool {
        self.modifier_capabilities()
            .contains(NodeCapabilities::FOCUS)
    }

    fn refresh_registry_state(&self) {
        if let (Some(id), Some(owner_context_id)) = (self.id.get(), self.owner_context_id.get()) {
            let parent = self.parent();
            let capabilities = self.modifier_child_capabilities();
            let modifier_locals = self.modifier_locals_handle();
            let _ = crate::render_state::with_layout_node_registry_by_app_context(
                owner_context_id,
                |registry| {
                    registry.update_entry(id, parent, capabilities, modifier_locals);
                },
            );
        }
    }

    /// Borrows the node's current modifier slices without allocating a shared `Rc`. After its
    /// chain changed and before the next scene collects them, it collects them for
    /// this read alone.
    pub fn modifier_slices(&self) -> crate::modifier::ModifierSlicesRef<'_> {
        if self.flag(FLAG_SLICES_STALE) {
            return crate::modifier::ModifierSlicesRef::aside(&self.slices_source());
        }
        self.modifier_slices.borrow()
    }

    /// Returns the draw commands, pointer input handlers, text and graphics layer data collected
    /// from the modifier nodes. After its chain changed and before the next scene
    /// collects them, it collects them for this read alone.
    pub fn modifier_slices_snapshot(&mut self) -> Rc<ModifierNodeSlices> {
        if self.flag(FLAG_SLICES_STALE) {
            return crate::modifier::collect_slices_aside(&self.slices_source());
        }
        self.modifier_slices.get()
    }

    /// Returns a clone of the current layout state.
    #[cfg_attr(not(target_os = "espidf"), inline)]
    pub fn layout_state(&self) -> LayoutState {
        self.parts
            .with(|parts, key| parts.layout_state().snapshot(key))
    }

    /// Returns the measured size of this node.
    pub fn measured_size(&self) -> Size {
        self.parts.with(|parts, _| parts.layout_state().size())
    }

    /// Returns the position of this node relative to its parent.
    pub fn position(&self) -> Point {
        self.parts.with(|parts, _| parts.layout_state().position())
    }

    /// Returns true if this node has been placed in the current layout pass.
    pub fn is_placed(&self) -> bool {
        self.parts.with(|parts, _| parts.layout_state().is_placed())
    }

    /// Updates the measured size of this node. Called during measurement. An
    /// actual change reports itself to the scene phase.
    pub fn set_measured_size(&self, size: Size, context: &AppContext) {
        self.parts
            .with(|parts, _| parts.set_size(self.id.get(), size, context));
    }

    // Updates the position of this node, which `placer` placed. Called
    // during placement. `LayoutState::place` self-reports actual moves to
    // the scene phase.
    pub(crate) fn place(&self, at: ChildPlacement, placer: Option<NodeId>, context: &AppContext) {
        self.parts
            .with(|parts, key| parts.place(key, self.id.get(), at, placer, context));
    }

    /// Records the content offset (e.g. from padding).
    pub fn set_content_offset(&self, offset: Point) {
        self.parts.with(|parts, key| {
            parts
                .layout_state()
                .set_content_offset(key, self.id.get(), offset);
        });
    }

    /// Clears the is_placed flag. Called at the start of a layout pass.
    pub fn clear_placed(&self, context: &AppContext) {
        self.parts
            .with(|parts, _| parts.clear_placed(self.id.get(), context));
    }

    fn note_semantics_layout_change(&self) {
        self.parts
            .with(|parts, _| parts.layout_state().note_semantics_change(self.id.get()));
    }

    /// Returns the semantics that the modifier chain reports, or `None` if it reports none.
    pub fn semantics_configuration(&self) -> Option<SemanticsConfiguration> {
        crate::modifier::collect_semantics_from_chain(self.modifier_chain.chain())
    }

    #[inline]
    fn is_bubbling_parent_only(&self) -> bool {
        self.semantics_reach.get().bit(BUBBLING_PARENT_ONLY_BIT)
    }

    #[inline]
    fn mark_bubbling_parent_only(&self) {
        self.semantics_reach
            .set(self.semantics_reach.get().set_bit(BUBBLING_PARENT_ONLY_BIT));
    }

    #[inline]
    fn clear_bubbling_parent_only(&self) {
        self.semantics_reach.set(
            self.semantics_reach
                .get()
                .clear_bit(BUBBLING_PARENT_ONLY_BIT),
        );
    }

    // Drops the cached reach and queues the node for the modal count.
    fn forget_semantics_reach(&self) {
        self.semantics_reach
            .set(self.semantics_reach.get().clear_reach());
        crate::modal_nodes::reach_changed(self.id.get());
    }

    /// Whether this node's modifiers make it modal or hidden.
    pub fn semantics_reach(&self) -> cranpose_foundation::SemanticsReach {
        // A chain without semantics reaches nothing, known without touching it.
        if !self
            .modifier_capabilities()
            .contains(NodeCapabilities::SEMANTICS)
        {
            return cranpose_foundation::SemanticsReach::default();
        }
        if let Some(reach) = self.semantics_reach.get().get() {
            return reach;
        }
        let reach = crate::modifier::semantics_reach_of_chain(self.modifier_chain.chain());
        self.semantics_reach
            .set(self.semantics_reach.get().with_reach(reach));
        reach
    }

    pub(crate) fn modifier_chain(&self) -> &ModifierChainHandle {
        &self.modifier_chain
    }

    /// Runs `read` on the node's layout state.
    #[cfg_attr(not(target_os = "espidf"), inline)]
    pub fn with_layout_state<R>(&self, read: impl FnOnce(&LayoutState) -> R) -> R {
        let state = self.layout_state();
        read(&state)
    }

    #[inline]
    pub(crate) fn parts_handle(&self) -> PartsHandle {
        self.parts.handle()
    }

    #[inline]
    pub(crate) fn parts_ref(&self) -> PartsRef {
        self.parts.parts_ref()
    }

    #[inline]
    pub(crate) fn with_parts<R>(&self, f: impl FnOnce(&LayoutParts, PartsIndex) -> R) -> R {
        self.parts.with(f)
    }

    #[inline]
    pub(crate) fn with_live_slot<R>(&self, f: impl FnOnce(super::LivePartsSlot<'_>) -> R) -> R {
        self.parts.with_live_slot(f)
    }
}

impl Drop for LayoutNode {
    fn drop(&mut self) {
        if let (Some(id), Some(owner_context_id)) = (self.id.get(), self.owner_context_id.get()) {
            unregister_layout_node(owner_context_id, id);
        }
    }
}

#[cfg(test)]
#[path = "tests/layout_node_tests.rs"]
mod tests;
