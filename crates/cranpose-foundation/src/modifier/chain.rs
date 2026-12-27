//! The chain of modifier nodes a layout node holds, and its reconciliation
//! with the node's modifier.

use std::{any::TypeId, cell::RefCell, rc::Rc};

// Compact inline chain storage lives in `packed`.
use super::{
    AnyModifierElement, DynModifierElement, ElementMaker, InvalidationKind, MAX_DELEGATE_DEPTH,
    ModifierChainIter, ModifierChainNodeRef, ModifierNode, ModifierNodeContext,
    ModifierNodeElement, NodeCapabilities, NodeHeld, NodeMaker, NodePath, SemanticsSources,
    WeakNodeHandle, any_element::TypedModifierElement, chain_node_ref::ChainPosition,
    modifier_element,
};
mod entry;
mod entry_element;
mod header;
mod in_place;
mod node_tree;
mod packed;
mod plain;
use entry::ModifierNodeEntry;
use entry_element::EntryElement;
pub use entry_element::HeldElement;
use header::ChainHeader;
use in_place::{
    InPlace, ReconcileScratch, request_auto_invalidations, request_update_auto_invalidations,
    update_entry_in_place,
};
use node_tree::{
    attach_node_tree, detach_node_tree, nth_delegate, nth_delegate_mut, reset_node_tree,
};
use packed::ChainEntries;
pub use packed::{
    PACKED_CHAIN_WORDS, PackedChainCodec, PackedDiffInvalidationsFn, PackedPlainEntry,
    PackedPlainLayout, PlainEntryWords,
};
pub(crate) use plain::PlainWords;
pub use plain::{
    PLAIN_WORDS_MAX, PlainElement, PlainFns, PlainIntrinsic, PlainLayout, PlainLayoutFns,
    PlainValue, PrepareAt, plain_element,
};

/// Borrowed reference to the sole modifier node in a single-node
/// [`ModifierNodeChain`], deferring the `RefCell` borrow until visited.
#[derive(Clone, Copy)]
pub struct SingleNodeRef<'a>(&'a Rc<RefCell<dyn ModifierNode>>);

impl SingleNodeRef<'_> {
    /// Borrows the modifier node for the duration of `f`.
    #[inline]
    pub fn with_node<R>(self, f: impl FnOnce(&dyn ModifierNode) -> R) -> R {
        f(&*self.0.borrow())
    }
}

/// Chain of modifier nodes attached to a layout node.
///
/// The chain tracks ownership of modifier nodes and reuses them across
/// updates when the incoming element list still contains a node of the
/// same type. Removed nodes detach automatically so callers do not need
/// to manually manage their lifetimes.
pub struct ModifierNodeChain {
    entries: ChainEntries,
}

const _: () = assert!(
    size_of::<ModifierNodeChain>() <= 40,
    "ModifierNodeChain stays at most 40 B"
);

impl Default for ModifierNodeChain {
    fn default() -> Self {
        Self::new()
    }
}

struct EntryMatchQuery<'a> {
    element_type: TypeId,
    node_type: TypeId,
    key: Option<u64>,
    hash_code: u64,
    element: &'a DynModifierElement,
}

// The first old entry no element took yet that `query` may take over: one
// of its types and key, or, for an unkeyed element, an equal unkeyed one of
// its types, else any unkeyed one of its types. A chain holds a few entries,
// so a scan takes less than an index would.
fn find_match(
    entries: &[ModifierNodeEntry],
    used: &[bool],
    query: &EntryMatchQuery<'_>,
) -> Option<usize> {
    let candidates = || {
        entries
            .iter()
            .zip(used)
            .enumerate()
            .filter(|(_, (entry, used))| {
                let held = entry.held();
                !**used
                    && held.element_type() == query.element_type
                    && held.node_type() == query.node_type
            })
            .map(|(index, (entry, _))| (index, entry))
    };
    match query.key {
        Some(key) => candidates()
            .find(|(_, entry)| entry.key() == Some(key))
            .map(|(index, _)| index),
        None => {
            let mut unkeyed = candidates().filter(|(_, entry)| entry.key().is_none());
            let first = unkeyed.next()?;
            std::iter::once(first)
                .chain(unkeyed)
                .find(|(_, entry)| {
                    let held = entry.held();
                    held.hash_code() == query.hash_code && held.equals(&**query.element)
                })
                .map_or(Some(first.0), |(index, _)| Some(index))
        }
    }
}

fn new_node_entry(
    element: EntryElement,
    maker: &dyn NodeMaker,
    capabilities: NodeCapabilities,
    context: &mut dyn ModifierNodeContext,
    attach: bool,
) -> (ModifierNodeEntry, bool) {
    let entry = ModifierNodeEntry::of_node(element, maker, capabilities);
    let delegating = entry.node().is_some_and(|node| {
        let mut node = node.borrow_mut();
        if attach {
            attach_node_tree(&mut *node, context);
        }
        maker.update_node(&mut *node);
        delegates(&*node)
    });
    (entry, delegating)
}

// A new entry for `element`: its node, updated, and attached when `attach`,
// as it joins an attached chain, or its words. The flag tells whether the
// node delegates, asked while the node is borrowed for its update.
fn new_entry(
    element: &DynModifierElement,
    context: &mut dyn ModifierNodeContext,
    attach: bool,
) -> (ModifierNodeEntry, bool) {
    match element.maker() {
        ElementMaker::Plain(value) => (ModifierNodeEntry::of_plain(value), false),
        ElementMaker::Node(maker) => new_node_entry(
            EntryElement::new(element, maker),
            maker,
            element.capabilities(),
            context,
            attach,
        ),
    }
}

// `new_entry` for an element that joins a chain of entries already there:
// the stages its node takes part in are invalidated.
fn fresh_entry(
    element: &DynModifierElement,
    context: &mut dyn ModifierNodeContext,
    attach: bool,
) -> ModifierNodeEntry {
    let (entry, _) = new_entry(element, context, attach);
    request_auto_invalidations(context, entry.capabilities());
    entry
}

// Whether `node` delegates to another node.
fn delegates(node: &dyn ModifierNode) -> bool {
    let mut delegates = false;
    node.for_each_delegate(&mut |_| delegates = true);
    delegates
}

// Matches `element`, at `new_pos` of the rebuilt tail, against the old
// entries: one of its type and key that can
// take it is updated and marked for `new_pos`, and `None` is returned;
// otherwise the element's new entry is, attached when `attach`.
fn reconcile_element(
    element: DynModifierElement,
    new_pos: usize,
    old_entries: &mut [ModifierNodeEntry],
    (used, match_order): (&mut [bool], &mut [Option<usize>]),
    context: &mut dyn ModifierNodeContext,
    attach: bool,
) -> Option<ModifierNodeEntry> {
    let maker = element.maker();
    let key = element.key();
    let query = EntryMatchQuery {
        element_type: element.element_type(),
        node_type: match maker {
            ElementMaker::Node(maker) => maker.node_type(),
            ElementMaker::Plain(value) => value.fns().element_type(),
        },
        key,
        // Only an unkeyed element is matched by its hash.
        hash_code: if key.is_none() {
            element.hash_code()
        } else {
            0
        },
        element: &element,
    };
    let capabilities = element.capabilities();
    let Some(idx) = find_match(old_entries, used, &query) else {
        return Some(fresh_entry(&element, context, attach));
    };
    let entry = &mut old_entries[idx];
    match (&mut *entry, maker) {
        (ModifierNodeEntry::Plain { fns, words, .. }, ElementMaker::Plain(value)) => {
            let held = &mut words[..fns.words()];
            if !value.equals_words(held) {
                value.write_words(held);
                request_update_auto_invalidations(&*element, context, capabilities);
            }
        }
        (
            ModifierNodeEntry::Node {
                element: held,
                node,
                capabilities: held_capabilities,
                ..
            },
            ElementMaker::Node(maker),
        ) if maker.can_update_node(&*node.borrow()) => {
            let same_element = held.view(node, *held_capabilities).equals(&*element);
            if !same_element || element.requires_update() {
                maker.update_node(&mut *node.borrow_mut());
                request_update_auto_invalidations(&*element, context, capabilities);
                *held = EntryElement::new(&element, maker);
            }
            *held_capabilities = capabilities;
            node.borrow().node_state().set_capabilities(capabilities);
        }
        _ => return Some(fresh_entry(&element, context, attach)),
    }

    used[idx] = true;
    match_order[idx] = Some(new_pos);
    if idx != new_pos {
        request_auto_invalidations(context, capabilities);
    }
    None
}

impl ModifierNodeChain {
    /// An attached chain: its nodes attach as they join it.
    pub fn new() -> Self {
        let mut chain = Self::detached();
        chain.entries.header_mut().set_attached(true);
        chain
    }

    /// A detached chain: its nodes attach at [`Self::attach_nodes`], as a
    /// layout node's do once the node has its id.
    pub fn detached() -> Self {
        Self {
            entries: ChainEntries::empty(),
        }
    }

    /// The layout direction associated with this chain.
    #[inline]
    pub fn layout_direction(&self) -> cranpose_ui_layout::LayoutDirection {
        self.entries.header().layout_direction()
    }

    /// Updates the layout direction associated with this chain and reports
    /// whether it changed.
    #[inline]
    pub fn set_layout_direction(&mut self, direction: cranpose_ui_layout::LayoutDirection) -> bool {
        self.entries.header_mut().set_layout_direction(direction)
    }

    /// Marks the modifier entries in `mask` as updated in place since
    /// coordinators last synced.
    #[inline]
    pub fn mark_changed_in_place(&self, mask: u16) {
        self.entries.header().mark_changed_in_place(mask);
    }

    /// Returns and clears the bitmask of modifier entries updated in place.
    #[inline]
    pub fn take_changed_in_place(&self) -> u16 {
        self.entries.header().take_changed_in_place()
    }

    /// Detaches all nodes in the chain.
    pub fn detach_nodes(&mut self) {
        if !self.entries.header().attached() {
            return;
        }
        self.entries.header_mut().set_attached(false);
        self.entries.for_each_node(|node| {
            detach_node_tree(&mut *node.borrow_mut());
        });
    }

    /// Whether the chain's nodes are attached.
    pub fn is_attached(&self) -> bool {
        self.entries.header().attached()
    }

    /// Whether the chain holds any modifier node entries (as opposed to being
    /// empty or holding only packed plain elements).
    pub fn has_node_entries(&self) -> bool {
        self.entries.has_materialized()
    }

    /// Marks an empty or pure-packed chain as attached without traversing
    /// nonexistent node entries.
    pub fn mark_attached_without_nodes(&mut self) {
        debug_assert!(!self.has_node_entries(), "chain has node entries to attach");
        self.entries.header_mut().set_attached(true);
    }

    /// Initializes an empty detached chain with one non-delegating node whose
    /// element values live on the node (`FROM_NODE`), avoiding element boxing
    /// and a redundant post-creation `update` call.
    pub fn init_single_node_with<E: ModifierNodeElement>(
        &mut self,
        capabilities: NodeCapabilities,
        build: impl FnOnce(WeakNodeHandle<E::Node>) -> E::Node,
    ) -> bool {
        in_place::init_single_node_with::<E>(self, capabilities, build)
    }

    /// Marks a sole unattached leaf node of type `N` as attached without
    /// traversing delegates or constructing a context, for callers that handle
    /// the node's attach invalidations directly.
    pub fn attach_unattached_single_leaf<N: ModifierNode + 'static>(&mut self) -> bool {
        in_place::attach_unattached_single_leaf::<N>(self)
    }

    /// Attaches all nodes in the chain.
    pub fn attach_nodes(&mut self, context: &mut dyn ModifierNodeContext) {
        if self.entries.header().attached() {
            return;
        }
        self.entries.header_mut().set_attached(true);
        self.entries.for_each_node(|node| {
            attach_node_tree(&mut *node.borrow_mut(), context);
        });
    }

    /// Stores a 32-byte packed pure-plain chain inline with no heap allocation,
    /// requesting only the invalidations that differ from the previous chain.
    pub fn update_from_packed(
        &mut self,
        codec: &'static PackedChainCodec,
        words: [u32; PACKED_CHAIN_WORDS],
        context: &mut dyn ModifierNodeContext,
    ) {
        packed::update_from_packed(self, codec, words, context);
    }

    /// Returns the inline packed words when this chain stores a packed chain
    /// encoded with `codec`.
    #[inline]
    pub fn packed_words(
        &self,
        codec: &'static PackedChainCodec,
    ) -> Option<&[u32; PACKED_CHAIN_WORDS]> {
        self.entries.packed_words(codec)
    }

    /// Reconcile the chain against the provided elements, attaching newly
    /// created nodes and detaching nodes that are no longer required.
    pub fn update_from_slice(
        &mut self,
        elements: &[DynModifierElement],
        context: &mut dyn ModifierNodeContext,
    ) {
        in_place::update_from_slice_inner(self, elements, None, context);
    }

    /// Reconciles the chain against `elements` followed by `tail`, keeping
    /// `tail` on the stack when its node holds its values (`FROM_NODE`).
    pub fn update_from_slice_with_tail<E: ModifierNodeElement>(
        &mut self,
        elements: &[DynModifierElement],
        tail: E,
        context: &mut dyn ModifierNodeContext,
    ) {
        in_place::update_from_slice_with_tail(self, elements, tail, context);
    }

    /// Updates in place the entries `changed` names, one bit an index, for
    /// `elements` that differ from the chain's only in those: entries and
    /// elements line up one to one, and every other entry stays as it is.
    /// `false` when they do not line up or an entry cannot take its element;
    /// a full update then reconciles the chain.
    pub fn update_entries_in_place<'a, I>(
        &mut self,
        elements: I,
        element_count: usize,
        changed: u64,
        context: &mut dyn ModifierNodeContext,
    ) -> bool
    where
        I: Iterator<Item = &'a DynModifierElement>,
    {
        if element_count != self.entries.len() {
            return false;
        }
        if self.entries.is_packed() {
            self.entries.materialize_packed();
        }
        let mut relink = false;
        let mut updated = true;
        for (index, element) in elements.enumerate() {
            let bit_set = u32::try_from(index)
                .ok()
                .and_then(|bit| changed.checked_shr(bit))
                .is_some_and(|rest| rest & 1 == 1);
            if !bit_set {
                continue;
            }
            match self.entries.update_at(index, |entry| {
                update_entry_in_place(entry, element, context)
            }) {
                Some(outcome) => relink |= outcome == InPlace::Relink,
                None => {
                    updated = false;
                    break;
                }
            }
        }
        if relink {
            self.sync_chain_links();
        }
        updated
    }

    /// Asks `context` for what an update of the last node's values
    /// invalidates, by the node's capabilities, after its caller updated the
    /// node in place and left its capabilities as they were.
    pub fn invalidate_last(&self, context: &mut dyn ModifierNodeContext) {
        if let Some(capabilities) = self.entries.last_capabilities() {
            request_auto_invalidations(context, capabilities);
        }
    }

    /// Reconciles the chain against the elements that `elements` yields, without collecting them
    /// first. See `update_from_slice`.
    pub fn update_from_ref_iter<'a, I>(
        &mut self,
        elements: I,
        context: &mut dyn ModifierNodeContext,
    ) where
        I: Iterator<Item = &'a DynModifierElement>,
    {
        in_place::update_from_iter(self, elements, None, context);
    }

    fn reconcile<'a, I>(
        &mut self,
        elements: I,
        tail: Option<in_place::StackTail<'_>>,
        context: &mut dyn ModifierNodeContext,
        scratch: &mut ReconcileScratch,
    ) -> Option<usize>
    where
        I: Iterator<Item = &'a DynModifierElement>,
    {
        let old_len = self.entries.len();
        let mut fast_path_failed_at: Option<usize> = None;
        let mut elements_count = 0;
        // Entries updated where they are keep the links between them, unless
        // their capabilities or delegates change.
        let mut relink = false;

        scratch.elements.clear();

        for (idx, element) in elements.enumerate() {
            elements_count = idx + 1;
            if fast_path_failed_at.is_none() && idx < old_len {
                if let Some(outcome) = self
                    .entries
                    .update_at(idx, |entry| update_entry_in_place(entry, element, context))
                {
                    relink |= outcome == InPlace::Relink;
                    continue;
                }
                fast_path_failed_at = Some(idx);
            }
            scratch.elements.push(element.clone());
        }

        let mut tail_needs_rebuild = false;
        if let Some(tail) = tail {
            let idx = elements_count;
            elements_count += 1;
            if fast_path_failed_at.is_none() && idx < old_len {
                if let Some(outcome) = self
                    .entries
                    .update_at(idx, |entry| tail.update_in_place(entry, context))
                {
                    relink |= outcome == InPlace::Relink;
                } else {
                    fast_path_failed_at = Some(idx);
                    tail_needs_rebuild = true;
                }
            } else {
                tail_needs_rebuild = true;
            }
        }

        if fast_path_failed_at.is_none() && scratch.elements.is_empty() && !tail_needs_rebuild {
            if elements_count < self.entries.len() {
                self.entries.truncate_with(elements_count, |entry| {
                    request_auto_invalidations(context, entry.capabilities());
                    entry.detach();
                });
                relink = true;
            }
            if relink {
                self.sync_chain_links();
            }
            return None;
        }

        Some(fast_path_failed_at.unwrap_or(old_len))
    }

    // Rebuilds the chain from `fail_idx` for the elements in `scratch`:
    // each takes over an old entry of its type and key, wherever it was,
    // or gets a node of its own; old entries nothing took over detach.
    fn rebuild_tail(
        &mut self,
        fail_idx: usize,
        context: &mut dyn ModifierNodeContext,
        scratch: &mut ReconcileScratch,
    ) {
        // No old entry to take over, as for elements that join the end of a
        // chain: every element gets an entry of its own, with no query for a
        // match.
        if fail_idx == self.entries.len() {
            self.entries.reserve_exact(scratch.elements.len());
            let attached = self.entries.header().attached();
            for element in scratch.elements.drain(..) {
                self.entries.push(fresh_entry(&element, context, attached));
            }
            self.sync_chain_links();
            return;
        }
        let mut old_entries = self.entries.split_off_vec(fail_idx);
        let processed_entries_len = self.entries.len();
        let old_len = old_entries.len();

        scratch.old_used.clear();
        scratch.old_used.resize(old_len, false);

        scratch.match_order.clear();
        scratch.match_order.resize(old_len, None);

        let new_elements_count = scratch.elements.len();
        scratch.final_slots.clear();
        scratch.final_slots.reserve(new_elements_count);

        for (new_pos, element) in scratch.elements.drain(..).enumerate() {
            let fresh = reconcile_element(
                element,
                new_pos,
                &mut old_entries,
                (&mut scratch.old_used, &mut scratch.match_order),
                context,
                self.entries.header().attached(),
            );
            scratch.final_slots.push(fresh);
        }

        for (i, entry) in old_entries.into_iter().enumerate() {
            match scratch.match_order[i] {
                Some(pos) if scratch.old_used[i] => scratch.final_slots[pos] = Some(entry),
                _ => {
                    request_auto_invalidations(context, entry.capabilities());
                    entry.detach();
                }
            }
        }

        // Exactly: a chain is rebuilt only when its modifiers change, and
        // most hold one to three entries, where growth would make room for
        // four.
        self.entries.reserve_exact(scratch.final_slots.len());
        for slot in scratch.final_slots.drain(..) {
            if let Some(entry) = slot {
                self.entries.push(entry);
            } else {
                log::error!("modifier reconciliation produced an empty final slot");
            }
        }

        debug_assert_eq!(
            self.entries.len(),
            processed_entries_len + new_elements_count,
            "reconciled chain entry count matches processed plus newly added entries"
        );
        self.sync_chain_links();
    }

    /// Convenience wrapper that accepts any iterator of type-erased
    /// modifier elements. Elements are collected into a temporary vector
    /// before reconciliation.
    pub fn update<I>(&mut self, elements: I, context: &mut dyn ModifierNodeContext)
    where
        I: IntoIterator<Item = DynModifierElement>,
    {
        let collected: Vec<DynModifierElement> = elements.into_iter().collect();
        self.update_from_slice(&collected, context);
    }

    /// Resets all nodes in the chain. This mirrors the behaviour of
    /// Jetpack Compose's `onReset` callback.
    pub fn reset(&mut self) {
        self.entries.for_each_node(|node| {
            reset_node_tree(&mut *node.borrow_mut());
        });
    }

    /// Detaches every node in the chain and clears internal storage.
    pub fn detach_all(&mut self) {
        self.entries.detach_and_clear();
        self.sync_chain_links();
    }

    /// The number of entries in the chain: its nodes and its plain elements.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the chain holds no nodes.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns a borrowed reference to the sole modifier node of `node_type`
    /// together with its preceding layout-coordinator ordinal (`None` when it
    /// is the only entry in the chain) when every other entry in the chain is
    /// a plain non-draw, non-pointer element and no entry before the node has
    /// element type `disallowed_plain_before`, without borrowing the node itself.
    #[inline]
    pub fn sole_node_with_plain_layout(
        &self,
        node_type: TypeId,
        disallowed_plain_before: TypeId,
    ) -> Option<(SingleNodeRef<'_>, Option<u32>)> {
        self.entries
            .sole_node_with_plain_layout(node_type, disallowed_plain_before)
    }

    /// Visits the sole modifier node when the chain consists of a single
    /// `OneNode` entry, returning `None` otherwise.
    #[inline]
    pub fn with_single_node<R>(&self, f: impl FnOnce(&dyn ModifierNode) -> R) -> Option<R> {
        match &self.entries {
            ChainEntries::OneNode { node, .. } => Some(f(&*node.borrow())),
            _ => None,
        }
    }

    /// Passes the node at `index` (or the sole `OneNode` entry when `index` is
    /// `None`) mutably to `f` when no entry reads modifier locals.
    #[inline]
    pub fn with_node_mut_without_locals<T: ModifierNode + 'static, R>(
        &self,
        index: Option<usize>,
        f: impl FnOnce(&mut T) -> R,
    ) -> Option<R> {
        let node = match index {
            None => self.entries.single_node_without_locals()?,
            Some(index) => {
                if self
                    .entries
                    .capabilities()
                    .contains(NodeCapabilities::MODIFIER_LOCALS)
                {
                    return None;
                }
                self.entries.node_rc(index)?
            }
        };
        let mut guard = node.borrow_mut();
        guard.as_any_mut().downcast_mut::<T>().map(f)
    }

    /// Returns whether the chain holds a single non-delegating node entry.
    #[inline]
    pub fn is_single_node(&self) -> bool {
        matches!(self.entries, ChainEntries::OneNode { .. })
    }

    /// The elements of the chain's nodes, one for each in chain order: those
    /// the chain was last updated from, or equal ones it kept, or the nodes
    /// that hold every value of them.
    pub fn held_elements(&self) -> impl ExactSizeIterator<Item = HeldElement<'_>> {
        (0..self.entries.len()).map(|index| self.entries.held(index))
    }

    /// Returns the aggregated capability mask for the entire chain.
    pub fn capabilities(&self) -> NodeCapabilities {
        self.entries.capabilities()
    }

    /// Returns true if the chain contains at least one node with the requested capability.
    pub fn has_capability(&self, capability: NodeCapabilities) -> bool {
        self.entries.capabilities().contains(capability)
    }

    /// Returns the sentinel head reference for traversal.
    pub fn head(&self) -> ModifierChainNodeRef<'_> {
        self.node_ref(ChainPosition::Head)
    }

    /// Returns the sentinel tail reference for traversal.
    pub fn tail(&self) -> ModifierChainNodeRef<'_> {
        self.node_ref(ChainPosition::Tail)
    }

    /// Iterates over the chain from head to tail, skipping sentinels.
    pub fn head_to_tail(&self) -> ModifierChainIter<'_> {
        ModifierChainIter::forward(self)
    }

    /// Iterates over the chain from tail to head, skipping sentinels.
    pub fn tail_to_head(&self) -> ModifierChainIter<'_> {
        ModifierChainIter::backward(self)
    }

    /// Calls `f` for every node in insertion order.
    pub fn for_each_forward<F>(&self, mut f: F)
    where
        F: FnMut(ModifierChainNodeRef<'_>),
    {
        for node in self.head_to_tail() {
            f(node);
        }
    }

    /// Calls `f` for every node containing any capability from `mask`.
    pub fn for_each_forward_matching<F>(&self, mask: NodeCapabilities, mut f: F)
    where
        F: FnMut(ModifierChainNodeRef<'_>),
    {
        if mask.is_empty() {
            self.for_each_forward(f);
            return;
        }

        if !self.head().aggregate_child_capabilities().intersects(mask) {
            return;
        }

        for node in self.head_to_tail() {
            if node.kind_set().intersects(mask) {
                f(node);
            }
        }
    }

    /// Calls `f` for every node containing any capability from `mask`, providing the node ref.
    pub fn for_each_node_with_capability<F>(&self, mask: NodeCapabilities, mut f: F)
    where
        F: FnMut(ModifierChainNodeRef<'_>, &dyn ModifierNode),
    {
        self.for_each_forward_matching(mask, |node_ref| {
            node_ref.with_node(|node| f(node_ref.clone(), node));
        });
    }

    /// The nodes that report semantics, for a caller to ask once it has ended
    /// its borrow of the tree that holds this chain.
    pub fn semantics_sources(&self) -> SemanticsSources {
        let mut sources = SemanticsSources::default();
        if self.has_capability(NodeCapabilities::SEMANTICS) {
            self.entries.for_each_node(|node| sources.add(node));
        }
        sources
    }

    /// Calls `f` for every node in reverse insertion order.
    pub fn for_each_backward<F>(&self, mut f: F)
    where
        F: FnMut(ModifierChainNodeRef<'_>),
    {
        for node in self.tail_to_head() {
            f(node);
        }
    }

    /// Returns the node reference that owns `node`.
    pub fn find_node_ref(&self, node: &dyn ModifierNode) -> Option<ModifierChainNodeRef<'_>> {
        fn node_data_ptr(node: &dyn ModifierNode) -> *const () {
            node as *const dyn ModifierNode as *const ()
        }

        let target = node_data_ptr(node);
        // A node comes before its delegates, so a delegate that starts its
        // node's memory finds the node.
        (0..self.order_len())
            .find(|&index| {
                self.with_path(self.order_at(index).0, |node| node_data_ptr(node) == target)
                    .unwrap_or(false)
            })
            .map(|index| self.node_ref(ChainPosition::Node(index)))
    }

    /// Downcasts the node at `index` to the requested type.
    /// Returns a `Ref` guard that dereferences to the node type.
    pub fn node<N: ModifierNode + 'static>(&self, index: usize) -> Option<std::cell::Ref<'_, N>> {
        self.get_node_rc(index).and_then(|node| {
            std::cell::Ref::filter_map(node.borrow(), |boxed_node| {
                boxed_node.as_any().downcast_ref::<N>()
            })
            .ok()
        })
    }

    /// Downcasts the node at `index` to the requested mutable type.
    /// Returns a `RefMut` guard that dereferences to the node type.
    pub fn node_mut<N: ModifierNode + 'static>(
        &self,
        index: usize,
    ) -> Option<std::cell::RefMut<'_, N>> {
        self.get_node_rc(index).and_then(|node| {
            std::cell::RefMut::filter_map(node.borrow_mut(), |boxed_node| {
                boxed_node.as_any_mut().downcast_mut::<N>()
            })
            .ok()
        })
    }

    /// Returns the shared node at the given index, `None` for a plain
    /// element, which has none. Coordinators compare it with the node they
    /// hold and clone it only to hold a new one.
    #[inline]
    pub fn get_node_rc(&self, index: usize) -> Option<&Rc<RefCell<dyn ModifierNode>>> {
        self.entries.node_rc(index)
    }

    /// The table and the words of the plain element at `index`.
    #[inline]
    pub fn plain_words(&self, index: usize) -> Option<(&'static PlainFns, PlainEntryWords<'_>)> {
        self.entries.plain_words(index)
    }

    /// How the plain element at `index` measures, with every word of its
    /// entry: the words past the element's own are zero.
    #[inline]
    pub fn plain_layout(
        &self,
        index: usize,
    ) -> Option<(Option<&'static PlainLayoutFns>, [u32; PLAIN_WORDS_MAX])> {
        self.entries.plain_layout(index)
    }

    /// The value of the plain element at `index`, when it is an `E`.
    #[inline]
    pub fn plain<E: PlainElement>(&self, index: usize) -> Option<E> {
        let (fns, words) = self.entries.plain_words(index)?;
        fns.read(&words)
    }

    /// Returns true if the chain contains any nodes matching the given invalidation kind.
    pub fn has_nodes_for_invalidation(&self, kind: InvalidationKind) -> bool {
        self.entries
            .capabilities()
            .contains(NodeCapabilities::for_invalidation(kind))
    }

    /// Visits every node mutably in insertion order together with its capability mask.
    pub fn visit_nodes_mut<F>(&mut self, mut f: F)
    where
        F: FnMut(&mut dyn ModifierNode, NodeCapabilities),
    {
        if self.entries.is_packed() {
            return;
        }
        for index in 0..self.order_len() {
            let (path, cached_caps, _agg) = self.order_at(index);
            let Some(node) = self.entries.node_rc(path.entry()) else {
                continue;
            };
            let mut node_borrow = node.borrow_mut();
            let mut current: &mut dyn ModifierNode = &mut *node_borrow;
            for &delegate_index in path.delegates() {
                match nth_delegate_mut(current, delegate_index as usize) {
                    Some(delegate) => current = delegate,
                    None => return,
                }
            }
            f(current, cached_caps);
        }
    }

    pub(super) fn node_ref(&self, position: ChainPosition) -> ModifierChainNodeRef<'_> {
        ModifierChainNodeRef {
            chain: self,
            position,
        }
    }

    // Runs `f` on the node at `path`; `None` when a delegate of it is gone.
    pub(super) fn with_path<R>(
        &self,
        path: NodePath,
        f: impl FnOnce(&dyn ModifierNode) -> R,
    ) -> Option<R> {
        let node_borrow = self.entries.node_rc(path.entry())?.borrow();
        let mut current: &dyn ModifierNode = &*node_borrow;
        for &delegate_index in path.delegates() {
            current = nth_delegate(current, delegate_index as usize)?;
        }
        Some(f(current))
    }

    // How many nodes the chain's order holds, delegates included.
    pub(super) fn order_len(&self) -> usize {
        self.entries
            .delegated_order()
            .map_or(self.entries.len(), <[_]>::len)
    }

    // The node at `index` of the chain's order: its path, its capabilities
    // and the union of capabilities from it to the tail.
    #[inline]
    pub(super) fn order_at(&self, index: usize) -> (NodePath, NodeCapabilities, NodeCapabilities) {
        self.entries.order_at(index)
    }

    // Orders the nodes again and works out the union of capabilities from
    // each node to the tail.
    fn sync_chain_links(&mut self) {
        let delegating = self.entries.any_node(|node| delegates(&*node.borrow()));
        if delegating {
            self.order_with_delegates();
        } else {
            self.entries.clear_delegated_order();
        }
        self.link_aggregates();
    }

    // Works out the union of capabilities from each node to the tail.
    fn link_aggregates(&mut self) {
        self.entries.link_aggregates();
    }

    // Orders the nodes of a chain of which a node delegates, each delegate
    // after the node that delegates to it.
    fn order_with_delegates(&mut self) {
        let (entries, order) = self.entries.ensure_delegated();
        let mut path_buf = [0usize; MAX_DELEGATE_DEPTH];
        for (index, entry) in entries.iter().enumerate() {
            match entry.node() {
                Some(node) => {
                    Self::enumerate_link_order(&*node.borrow(), index, &mut path_buf, 0, order);
                }
                None => order.push((
                    NodePath::root(index),
                    entry.capabilities(),
                    NodeCapabilities::empty(),
                )),
            }
        }
    }

    fn enumerate_link_order(
        node: &dyn ModifierNode,
        entry: usize,
        path_buf: &mut [usize; MAX_DELEGATE_DEPTH],
        path_len: usize,
        out: &mut Vec<(NodePath, NodeCapabilities, NodeCapabilities)>,
    ) {
        let caps = node.node_state().capabilities();
        out.push((
            NodePath::from_slice(entry, &path_buf[..path_len]),
            caps,
            NodeCapabilities::empty(),
        ));
        let mut delegate_index = 0usize;
        node.for_each_delegate(&mut |child| {
            if path_len < MAX_DELEGATE_DEPTH {
                path_buf[path_len] = delegate_index;
                Self::enumerate_link_order(child, entry, path_buf, path_len + 1, out);
            }
            delegate_index += 1;
        });
    }
}
