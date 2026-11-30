use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{NodeId, NodeIdCell, RecyclableShell};
use cranpose_foundation::{
    InvalidationKind, ModifierInvalidation, ModifierInvalidations, NodeCapabilities,
    SemanticsConfiguration,
};
use cranpose_ui_layout::MeasurePolicy;

use super::layout_invalidation_diag::log_layout_invalidation_dispatch;

mod tree_node;
use crate::{
    layout::LayoutRuntimeState,
    modifier::{
        Modifier, ModifierChainHandle, ModifierLocalToken, ModifierLocalsHandle,
        ModifierNodeSlices, ModifierSync, Point, ResolvedModifiers, Size,
    },
    render_state::AppContext,
    text_modifier_node::TextModifierElement,
    widgets::{
        layout::LayoutEnvironment,
        nodes::{
            ChildPlacement, LayoutDirt, LayoutParts, LayoutState, NodeCache,
            layout_node_registry::{
                register_layout_node, resolve_modifier_local_from_parent_chain,
                unregister_layout_node,
            },
        },
    },
};

/// A node of the layout tree.
///
/// Its fields keep the order they are declared in: what a layout pass reads
/// for every child it binds comes first and fits one cache line, then what
/// measuring the node reads, then what composition reads. Layout reads
/// thousands of nodes a frame, and on a phone its cost is the lines it loads.
#[repr(C)]
pub struct LayoutNode {
    parts: Rc<LayoutParts>,
    // The actual children of this node (folded view - includes virtual nodes as-is)
    pub(crate) children: Vec<NodeId>,

    /// Where the chain's layout modifiers put their content, written by
    /// layout and read by the draws and text the slices collect.
    density: Rc<crate::density::Density>,
    is_virtual: bool,
    needs_semantics: Cell<bool>,
    /// The semantics tree has to read this node again, though its own
    /// semantics are unchanged: a node below it changed, or its placement
    /// or children did.
    descendant_needs_semantics: Cell<bool>,
    needs_redraw: Cell<bool>,
    needs_pointer_pass: Cell<bool>,
    needs_focus_sync: Cell<bool>,
    modifier_slices_dirty: Cell<bool>,
    debug_modifiers: Cell<bool>,

    id: NodeIdCell,
    parent: NodeIdCell,
    folded_parent: NodeIdCell,
    modifier_slices_snapshot: crate::modifier::SlicesSnapshot,

    /// The chain's modal and hidden flags, read by the modal count and the
    /// modal walk: dropped whenever the chain syncs or semantics are
    /// invalidated, the two ways its semantics change.
    semantics_reach: Cell<Option<cranpose_foundation::SemanticsReach>>,
    owner_context_id: Cell<Option<crate::render_state::AppContextId>>,
    // The node's modifier nodes, with the elements of the modifier last set:
    // the node keeps no modifier of its own.
    modifier_chain: ModifierChainHandle,
    /// Composable definitions responsible for this node, captured only for inspection builds.
    #[cfg(feature = "inspection")]
    pub source_trace: Rc<[cranpose_core::source_trace::SourceLocation]>,
}

pub(crate) enum LayoutCacheInvalidation {
    Keep,
    Clear,
}

pub(crate) fn empty_measure_policy() -> Rc<dyn MeasurePolicy> {
    crate::thread_state::with(|state| {
        Rc::clone(
            state
                .empty_measure_policy
                .get_or_init(|| Rc::new(crate::layout::policies::EmptyMeasurePolicy)),
        )
    })
}

impl LayoutNode {
    /// Creates a node with `modifier` whose children `measure_policy` measures and places.
    pub fn new(modifier: Modifier, measure_policy: Rc<dyn MeasurePolicy>) -> Self {
        Self::new_with_virtual(
            modifier,
            measure_policy,
            false,
            LayoutEnvironment::default(),
        )
    }

    /// Create a virtual LayoutNode for subcomposition slot containers.
    /// Virtual nodes are transparent - their children are flattened into parent's children list.
    pub fn new_virtual() -> Self {
        Self::new_with_virtual(
            Modifier::empty(),
            empty_measure_policy(),
            true,
            LayoutEnvironment::default(),
        )
    }

    // A node that waits in a recycle pool for the node that takes its place
    // whole. It holds no parts of its own and no chain: the shells of a
    // thread share one clean, empty block of parts.
    fn new_recycled_shell(is_virtual: bool) -> Self {
        let parts = crate::thread_state::with(|state| {
            Rc::clone(state.shell_parts.get_or_init(|| {
                let parts = Rc::new(LayoutParts::empty());
                parts.cache().set_dirt(LayoutDirt::CLEAN);
                parts
            }))
        });
        let shell = Self::without_modifier(parts, is_virtual, LayoutEnvironment::default());
        shell.needs_semantics.set(false);
        shell.needs_redraw.set(false);
        shell
    }

    // A shell for an emit that finds none pooled to fill.
    pub(crate) fn bare_shell() -> Self {
        Self::new_recycled_shell(false)
    }

    // Makes this shell, which `shell` names, the node a composition makes in
    // `environment` with `modifier` and `measure_policy`, in the place it
    // lies, so its box takes no new node whole. A shell holds a made node's
    // values in every field but these. A pooled shell's parts take the node
    // when nothing else holds them; a fresh shell shares the thread's.
    pub(crate) fn fill(
        &mut self,
        sync: ModifierSync<'_>,
        measure_policy: Rc<dyn MeasurePolicy>,
        environment: LayoutEnvironment,
        shell: RecyclableShell,
    ) {
        let Self {
            parts,
            children,
            density,
            is_virtual,
            needs_semantics,
            descendant_needs_semantics,
            needs_redraw,
            needs_pointer_pass,
            needs_focus_sync,
            modifier_slices_dirty,
            debug_modifiers,
            id,
            parent,
            folded_parent,
            modifier_slices_snapshot: _,
            semantics_reach,
            owner_context_id,
            modifier_chain,
            #[cfg(feature = "inspection")]
            source_trace,
        } = self;
        debug_assert!(
            children.is_empty()
                && id.get().is_none()
                && parent.get().is_none()
                && folded_parent.get().is_none()
                && owner_context_id.get().is_none()
                && semantics_reach.get().is_none()
                && !descendant_needs_semantics.get()
                && !needs_pointer_pass.get()
                && !needs_focus_sync.get()
                && !debug_modifiers.get()
                && modifier_slices_dirty.get(),
            "only a shell fills"
        );
        let measure_policy = match shell {
            RecyclableShell::Fresh => Err(measure_policy),
            RecyclableShell::Pooled => LayoutParts::refill(parts, measure_policy),
        };
        if let Err(measure_policy) = measure_policy {
            *parts = Rc::new(LayoutParts::new(LayoutRuntimeState::new(measure_policy)));
        }
        *density = crate::density::shared_density(environment.density);
        *is_virtual = false;
        needs_semantics.set(true);
        needs_redraw.set(true);
        modifier_chain.set_layout_direction(environment.direction);
        #[cfg(feature = "inspection")]
        {
            *source_trace = cranpose_core::source_trace::current_source_trace();
        }
        self.sync_modifier_chain(sync);
    }

    fn new_with_virtual(
        modifier: Modifier,
        measure_policy: Rc<dyn MeasurePolicy>,
        is_virtual: bool,
        environment: LayoutEnvironment,
    ) -> Self {
        let parts = Rc::new(LayoutParts::new(LayoutRuntimeState::new(measure_policy)));
        let mut node = Self::without_modifier(parts, is_virtual, environment);
        node.sync_modifier_chain(ModifierSync::Whole(&modifier, None));
        node
    }

    // A node with `parts` whose chain no modifier has reached yet.
    fn without_modifier(
        parts: Rc<LayoutParts>,
        is_virtual: bool,
        environment: LayoutEnvironment,
    ) -> Self {
        Self {
            #[cfg(feature = "inspection")]
            source_trace: cranpose_core::source_trace::current_source_trace(),
            modifier_chain: ModifierChainHandle::detached(environment.direction),
            density: crate::density::shared_density(environment.density),
            children: Vec::new(),
            needs_semantics: Cell::new(true),
            descendant_needs_semantics: Cell::new(false),
            semantics_reach: Cell::new(None),
            needs_redraw: Cell::new(true),
            needs_pointer_pass: Cell::new(false),
            needs_focus_sync: Cell::new(false),
            parent: NodeIdCell::new(None),
            folded_parent: NodeIdCell::new(None),
            id: NodeIdCell::new(None),
            owner_context_id: Cell::new(None),
            debug_modifiers: Cell::new(false),
            is_virtual,
            modifier_slices_snapshot: crate::modifier::SlicesSnapshot::default(),
            modifier_slices_dirty: Cell::new(true),
            parts,
        }
    }

    /// The node's children, in the order they were inserted, virtual nodes as they are.
    pub fn children(&self) -> &[NodeId] {
        &self.children
    }

    /// Returns the modifier that was last set on this node.
    pub fn modifier(&self) -> Modifier {
        self.modifier_chain.modifier()
    }

    fn record_source_trace(&mut self) {
        #[cfg(feature = "inspection")]
        {
            let trace = cranpose_core::source_trace::current_source_trace();
            if !trace.is_empty() {
                self.source_trace = trace;
            }
        }
    }

    fn reads_modifier_locals(&self) -> bool {
        self.modifier_capabilities()
            .contains(NodeCapabilities::MODIFIER_LOCALS)
    }

    /// Replaces the node's modifier and updates its modifier chain, invalidating the work that the
    /// change affects.
    pub fn set_modifier(&mut self, modifier: Modifier) {
        self.record_source_trace();
        // An equal modifier leaves every element's node as it was. Only a
        // chain reading modifier locals resyncs, since its parent may now
        // provide others.
        let matched = self.modifier_chain.match_for_set(&modifier);
        if matched.equal && !self.reads_modifier_locals() {
            return;
        }
        // A change only in elements nothing else reads, as a ticker's text
        // or an animated size, keeps the slices the chain gave.
        let update = matched.in_place;
        let modifier_changed = update.is_some() || !matched.structural;
        self.sync_modifier_chain(ModifierSync::Whole(&modifier, update));
        if modifier_changed {
            self.parts.cache().clear();
            self.request_semantics_update();
        }
    }

    #[inline(never)]
    pub(crate) fn set_modifier_with_text(
        &mut self,
        modifier: &Modifier,
        text: TextModifierElement,
        cache: LayoutCacheInvalidation,
    ) {
        self.record_source_trace();
        self.sync_modifier_chain(ModifierSync::WithText(modifier, text));
        if matches!(cache, LayoutCacheInvalidation::Clear) {
            self.parts.cache().clear();
            self.request_semantics_update();
        }
    }

    // The node after `modifier`'s elements, when the chain holds them and that
    // one node more (`Equal` returns `None` if the chain reads modifier locals).
    pub(crate) fn node_after(
        &self,
        modifier: &Modifier,
        rule: crate::modifier::ElementMatch,
    ) -> Option<&Rc<RefCell<dyn cranpose_foundation::ModifierNode>>> {
        if rule == crate::modifier::ElementMatch::Equal && self.reads_modifier_locals() {
            return None;
        }
        self.modifier_chain.node_after_matching(modifier, rule)
    }

    // Reconciles the chain with `sync`; an in-place update keeps the current slices.
    #[inline(never)]
    fn sync_modifier_chain(&mut self, sync: ModifierSync<'_>) {
        let prev_caps = self.modifier_capabilities();
        let start_parent = self.parent();
        let mut resolver = move |token: &ModifierLocalToken| {
            resolve_modifier_local_from_parent_chain(start_parent, token)
        };
        self.modifier_chain
            .set_debug_logging(self.debug_modifiers.get());
        let mut context = self.modifier_chain.context(self.id.get());
        let (in_place, modifier_local_invalidations) =
            self.modifier_chain
                .apply_sync(sync, &mut resolver, &mut context);
        if prev_caps.contains(NodeCapabilities::WINDOW_ROOT) != self.is_window_root() {
            self.note_semantics_layout_change();
        }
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
        self.dispatch_chain_update(&invalidations, prev_caps, in_place);
        // An update in place leaves the node's parent, capabilities and
        // modifier locals as the registry holds them.
        if !in_place {
            self.refresh_registry_state();
        }
    }

    // Dispatches `invalidations`, what an update of the chain asked for. An
    // update in place keeps the slices the chain gave, unless they are stale
    // already.
    fn dispatch_chain_update(
        &self,
        invalidations: &[ModifierInvalidation],
        prev_caps: NodeCapabilities,
        in_place: bool,
    ) {
        let keep_slices = in_place && !self.modifier_slices_dirty.get();
        if !keep_slices {
            self.modifier_slices_dirty.set(true);
        }
        self.dispatch_modifier_invalidations_with_prev(invalidations, prev_caps, keep_slices);
    }

    // Takes an update its caller made in place to the values of the chain's
    // last node, whose capabilities stay: what the node's capabilities
    // invalidate, a new measurement and new semantics.
    pub(crate) fn note_last_node_updated(&mut self) {
        let prev_caps = self.modifier_capabilities();
        let mut context = self.modifier_chain.context(self.id.get());
        self.modifier_chain.invalidate_last(&mut context);
        self.dispatch_chain_update(&context.take_invalidations(), prev_caps, true);
        self.parts.cache().clear();
        self.request_semantics_update();
    }

    fn update_modifier_slices_cache(&self) {
        self.modifier_slices_snapshot.collect(
            self.modifier_chain.chain(),
            Some(&self.parts),
            self.density.density(),
        );
        self.modifier_slices_dirty.set(false);
    }

    /// Whether the modifier slices are built and current.
    #[cfg(test)]
    pub(crate) fn modifier_slices_ready(&self) -> bool {
        !self.modifier_slices_dirty.get()
    }

    pub(crate) fn mark_modifier_slices_dirty(&self) {
        self.modifier_slices_dirty.set(true);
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
                self.modifier_slices_dirty.set(true);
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
    pub fn density(&self) -> crate::density::Density {
        *self.density
    }

    /// Records the grid the composition provided, re-measuring if it moved.
    pub fn set_density(&mut self, density: crate::density::Density) {
        if *self.density != density {
            self.density = crate::density::shared_density(density);
            self.parts.cache().clear();
            self.modifier_slices_dirty.set(true);
            self.mark_needs_measure();
        }
    }

    /// Updates relative modifier placement for this node's composition scope.
    pub fn set_layout_direction(&mut self, direction: crate::LayoutDirection) {
        if self.modifier_chain.set_layout_direction(direction) {
            self.parts.cache().clear();
            self.modifier_slices_dirty.set(true);
            self.mark_needs_measure();
        }
    }

    /// Replaces the measure policy and schedules a measure. Does nothing if `policy` is the same
    /// `Rc` as the current one.
    pub fn set_measure_policy(&mut self, policy: Rc<dyn MeasurePolicy>) {
        if self
            .parts
            .runtime_state()
            .borrow_mut()
            .replace_measure_policy(policy)
        {
            self.parts.cache().clear();
            self.mark_needs_measure();
            if let Some(id) = self.id.get() {
                cranpose_core::bubble_measure_dirty_in_composer(id);
            }
        }
    }

    /// Mark this node as needing measure. Also marks it as needing layout.
    pub fn mark_needs_measure(&self) {
        self.parts.cache().mark_needs_measure();
    }

    /// Mark this node as needing layout (but not necessarily measure).
    pub fn mark_needs_layout(&self) {
        self.parts.cache().mark_needs_layout();
    }

    /// Mark this node as needing redraw without forcing measure/layout.
    pub fn mark_needs_redraw(&self) {
        self.needs_redraw.set(true);
        if let Some(id) = self.id.get() {
            crate::schedule_draw_repass(id);
        }
        crate::request_render_invalidation();
    }

    /// Check if this node needs measure.
    pub fn needs_measure(&self) -> bool {
        self.parts.cache().dirt().measure
    }

    /// Check if this node needs layout.
    pub fn needs_layout(&self) -> bool {
        self.parts.cache().dirt().layout
    }

    /// Mark this node as needing semantics recomputation.
    pub fn mark_needs_semantics(&self) {
        self.needs_semantics.set(true);
        self.forget_semantics_reach();
    }

    pub(crate) fn clear_needs_semantics(&self) {
        self.needs_semantics.set(false);
        self.descendant_needs_semantics.set(false);
    }

    /// Returns true when this node's semantics or a descendant's need to be
    /// recomputed.
    pub fn needs_semantics(&self) -> bool {
        self.needs_semantics.get() || self.descendant_needs_semantics.get()
    }

    /// Whether this node's own semantics changed since the tree last read
    /// them, as opposed to only a descendant's.
    pub(crate) fn semantics_changed(&self) -> bool {
        self.needs_semantics.get()
    }

    /// Returns true when this node requested a redraw since the last render pass.
    pub fn needs_redraw(&self) -> bool {
        self.needs_redraw.get()
    }

    /// Clears the pending redraw flag once the node has been drawn.
    pub fn clear_needs_redraw(&self) {
        self.needs_redraw.set(false);
    }

    fn request_semantics_update(&self) {
        let already_dirty = self.needs_semantics.replace(true);
        if already_dirty {
            return;
        }

        if let Some(id) = self.id.get() {
            cranpose_core::queue_semantics_invalidation(id);
        }
    }

    pub(crate) fn clear_needs_measure(&self) {
        self.parts.cache().clear_needs_measure();
    }

    /// Clears the node's layout flag and its descendants': a layout pass
    /// visited them.
    pub(crate) fn clear_needs_layout(&self) {
        self.parts.cache().clear_layout_dirt();
    }

    /// Marks this node as needing a fresh pointer-input pass.
    pub fn mark_needs_pointer_pass(&self) {
        self.needs_pointer_pass.set(true);
    }

    /// Returns true when pointer-input state needs to be recomputed.
    pub fn needs_pointer_pass(&self) -> bool {
        self.needs_pointer_pass.get()
    }

    /// Clears the pointer-input dirty flag after hosts service it.
    pub fn clear_needs_pointer_pass(&self) {
        self.needs_pointer_pass.set(false);
    }

    /// Marks this node as needing a focus synchronization.
    pub fn mark_needs_focus_sync(&self) {
        self.needs_focus_sync.set(true);
    }

    /// Returns true when focus state needs to be synchronized.
    pub fn needs_focus_sync(&self) -> bool {
        self.needs_focus_sync.get()
    }

    /// Clears the focus dirty flag after the focus manager processes it.
    pub fn clear_needs_focus_sync(&self) {
        self.needs_focus_sync.set(false);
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
        self.folded_parent.set(Some(parent));
        let invalidations = self.take_node_id(id);
        self.dispatch_made_node_invalidations(&invalidations);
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

        let mut context = self.modifier_chain.context(Some(id));
        self.modifier_chain.move_to_node(previous, &mut context);
        // The slices carry the node's id; they are collected again when next read.
        self.modifier_slices_dirty.set(true);
        context.take_invalidations()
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
        if self.parent.get() == Some(parent) && self.folded_parent.get() == Some(parent) {
            return;
        }
        self.folded_parent.set(Some(parent));
        self.parent.set(Some(parent));
        self.refresh_registry_state();
    }

    /// Clear this node's parent (called when node is removed from parent).
    pub fn clear_parent(&self) {
        self.folded_parent.set(None);
        self.parent.set(None);
        self.refresh_registry_state();
    }

    /// Get this node's parent for dirty flag bubbling (may skip virtual nodes).
    pub fn parent(&self) -> Option<NodeId> {
        self.parent.get()
    }

    /// Get this node's direct parent (may be a virtual node).
    pub fn folded_parent(&self) -> Option<NodeId> {
        self.folded_parent.get()
    }

    pub(crate) fn cache(&self) -> &NodeCache {
        self.parts.cache()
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
        self.debug_modifiers.set(enabled);
        self.modifier_chain.set_debug_logging(enabled);
    }

    /// Returns whether debug logging of the modifier chain is on.
    pub fn debug_modifiers_enabled(&self) -> bool {
        self.debug_modifiers.get()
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

    /// Returns the draw commands, pointer input handlers, text and graphics layer data collected
    /// from the modifier nodes. The snapshot is rebuilt after the chain changed.
    pub fn modifier_slices_snapshot(&self) -> Rc<ModifierNodeSlices> {
        if self.modifier_slices_dirty.get() {
            self.update_modifier_slices_cache();
        }
        self.modifier_slices_snapshot.get()
    }

    /// Returns a clone of the current layout state.
    pub fn layout_state(&self) -> LayoutState {
        self.parts.layout_state().snapshot()
    }

    /// Returns the measured size of this node.
    pub fn measured_size(&self) -> Size {
        self.parts.layout_state().size()
    }

    /// Returns the position of this node relative to its parent.
    pub fn position(&self) -> Point {
        self.parts.layout_state().position()
    }

    /// Returns true if this node has been placed in the current layout pass.
    pub fn is_placed(&self) -> bool {
        self.parts.layout_state().is_placed()
    }

    /// Updates the measured size of this node. Called during measurement. An
    /// actual change reports itself to the scene phase.
    pub fn set_measured_size(&self, size: Size, context: &AppContext) {
        self.parts.set_size(self.id.get(), size, context);
    }

    // Updates the position of this node, which `placer` placed. Called
    // during placement. `LayoutState::place` self-reports actual moves to
    // the scene phase.
    pub(crate) fn place(&self, at: ChildPlacement, placer: Option<NodeId>, context: &AppContext) {
        self.parts.place(self.id.get(), at, placer, context);
    }

    /// Records the content offset (e.g. from padding).
    pub fn set_content_offset(&self, offset: Point) {
        self.parts
            .layout_state()
            .set_content_offset(self.id.get(), offset);
    }

    /// Clears the is_placed flag. Called at the start of a layout pass.
    pub fn clear_placed(&self, context: &AppContext) {
        self.parts.clear_placed(self.id.get(), context);
    }

    fn note_semantics_layout_change(&self) {
        self.parts
            .layout_state()
            .note_semantics_change(self.id.get());
    }

    /// Returns the semantics that the modifier chain reports, or `None` if it reports none.
    pub fn semantics_configuration(&self) -> Option<SemanticsConfiguration> {
        crate::modifier::collect_semantics_from_chain(self.modifier_chain.chain())
    }

    /// Drops the cached reach and queues the node for the modal count.
    fn forget_semantics_reach(&self) {
        self.semantics_reach.set(None);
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
        if let Some(reach) = self.semantics_reach.get() {
            return reach;
        }
        let reach = crate::modifier::semantics_reach_of_chain(self.modifier_chain.chain());
        self.semantics_reach.set(Some(reach));
        reach
    }

    pub(crate) fn modifier_chain(&self) -> &ModifierChainHandle {
        &self.modifier_chain
    }

    /// Runs `read` on the node's layout state.
    pub fn with_layout_state<R>(&self, read: impl FnOnce(&LayoutState) -> R) -> R {
        read(&self.parts.layout_state().snapshot())
    }

    pub(crate) fn layout_parts(&self) -> &Rc<LayoutParts> {
        &self.parts
    }

    pub(crate) fn layout_runtime_state(&self) -> &RefCell<LayoutRuntimeState> {
        self.parts.runtime_state()
    }
}
impl Clone for LayoutNode {
    fn clone(&self) -> Self {
        let mut node = Self {
            #[cfg(feature = "inspection")]
            source_trace: Rc::clone(&self.source_trace),
            modifier_chain: ModifierChainHandle::for_layout_direction(
                self.modifier_chain.layout_direction(),
            ),
            density: Rc::clone(&self.density),
            children: self.children.clone(),
            needs_semantics: Cell::new(self.needs_semantics.get()),
            descendant_needs_semantics: Cell::new(self.descendant_needs_semantics.get()),
            semantics_reach: Cell::new(None),
            needs_redraw: Cell::new(self.needs_redraw.get()),
            needs_pointer_pass: Cell::new(self.needs_pointer_pass.get()),
            needs_focus_sync: Cell::new(self.needs_focus_sync.get()),
            parent: NodeIdCell::new(self.parent.get()),
            folded_parent: NodeIdCell::new(self.folded_parent.get()),
            id: NodeIdCell::new(None),
            owner_context_id: Cell::new(None),
            debug_modifiers: Cell::new(self.debug_modifiers.get()),
            is_virtual: self.is_virtual,
            modifier_slices_snapshot: crate::modifier::SlicesSnapshot::default(),
            modifier_slices_dirty: Cell::new(true),
            parts: Rc::clone(&self.parts),
        };
        node.sync_modifier_chain(ModifierSync::Whole(&self.modifier(), None));
        node
    }
}

impl Drop for LayoutNode {
    fn drop(&mut self) {
        self.parts.cache().advance_revision();
        if let (Some(id), Some(owner_context_id)) = (self.id.get(), self.owner_context_id.get()) {
            unregister_layout_node(owner_context_id, id);
        }
    }
}

#[cfg(test)]
#[path = "tests/layout_node_tests.rs"]
mod tests;
