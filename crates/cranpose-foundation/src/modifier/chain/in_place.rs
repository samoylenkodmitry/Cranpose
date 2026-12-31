use std::{any::TypeId, cell::RefCell};

use super::{
    AnyModifierElement, DynModifierElement, ElementMaker, EntryElement, ModifierNode,
    ModifierNodeChain, ModifierNodeContext, ModifierNodeElement, ModifierNodeEntry,
    NodeCapabilities, NodeHeld, NodeMaker, SlabNode, TypedModifierElement, WeakNodeHandle,
    modifier_element, new_entry, new_node_entry, packed::ChainEntries,
};
use crate::DelegatableNode;

pub(super) struct EntryMatchQuery<'a> {
    pub(super) element_type: TypeId,
    pub(super) node_type: TypeId,
    pub(super) key: Option<u64>,
    pub(super) hash_code: u64,
    pub(super) element: &'a DynModifierElement,
}

// The first old entry no element took yet that `query` may take over: one
// of its types and key, or, for an unkeyed element, an equal unkeyed one of
// its types, else any unkeyed one of its types. A chain holds a few entries,
// so a scan takes less than an index would.
pub(super) fn find_match(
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

// Buffers the reconciliation of a chain reuses, held per thread rather than
// per chain: a chain kept its own after its first reconciliation, a few
// hundred bytes on every node of a tree.
#[derive(Default)]
pub(super) struct ReconcileScratch {
    pub(super) old_used: Vec<bool>,
    pub(super) match_order: Vec<Option<usize>>,
    pub(super) final_slots: Vec<Option<ModifierNodeEntry>>,
    pub(super) elements: Vec<DynModifierElement>,
}

thread_local! {
    static RECONCILE_SCRATCH: RefCell<ReconcileScratch> = RefCell::default();
}

impl ReconcileScratch {
    pub(super) fn take() -> Self {
        RECONCILE_SCRATCH
            .try_with(|scratch| std::mem::take(&mut *scratch.borrow_mut()))
            .unwrap_or_default()
    }

    #[inline(never)]
    pub(super) fn restore(mut self) {
        self.elements.clear();
        self.final_slots.clear();
        let _ = RECONCILE_SCRATCH.try_with(|slot| *slot.borrow_mut() = self);
    }
}

// What updating an entry in place did to the chain's links.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum InPlace {
    // The links and capability aggregates stand as they were.
    LinksHold,
    // The entry's capabilities changed, or its updated node delegates and
    // may have changed its delegates: the chain links again.
    Relink,
}

enum EntrySource<'a> {
    Shared(&'a DynModifierElement),
    Stack(NodeHeld),
}

fn update_node_entry_in_place(
    entry: &mut ModifierNodeEntry,
    element: &dyn AnyModifierElement,
    maker: &dyn NodeMaker,
    source: EntrySource<'_>,
    context: &mut dyn ModifierNodeContext,
) -> Option<InPlace> {
    let ModifierNodeEntry::Node {
        element: held,
        node,
        capabilities: held_capabilities,
        ..
    } = entry
    else {
        return None;
    };
    let view = held.view(node, *held_capabilities);
    if view.element_type() != element.element_type()
        || view.node_type() != maker.node_type()
        || held.key() != element.key()
        || !maker.can_update_node(&*node.borrow())
    {
        return None;
    }
    let same_element = view.equals(element);
    let capabilities = element.capabilities();
    let mut outcome = if capabilities == *held_capabilities {
        InPlace::LinksHold
    } else {
        InPlace::Relink
    };
    if !same_element || element.requires_update() {
        maker.update_node(&mut *node.borrow_mut());
        *held = match source {
            EntrySource::Shared(shared) => EntryElement::new(shared, maker),
            EntrySource::Stack(node_held) => EntryElement::InNode(node_held),
        };
        request_update_auto_invalidations(element, context, capabilities);
        node.borrow()
            .for_each_delegate(&mut |_| outcome = InPlace::Relink);
    }
    *held_capabilities = capabilities;
    node.borrow().node_state().set_capabilities(capabilities);
    Some(outcome)
}

// Updates `entry` for `element` where it is, when the element is of the
// entry's type and key and the entry can take it: an element of a node's
// type and key updates the node whatever its content, as Compose does, and
// a plain element writes its words over the entry's. `None`
// leaves the entry as it was.
pub(super) fn update_entry_in_place(
    entry: &mut ModifierNodeEntry,
    element: &DynModifierElement,
    context: &mut dyn ModifierNodeContext,
) -> Option<InPlace> {
    match (entry, element.maker()) {
        (ModifierNodeEntry::Plain { fns, words, .. }, ElementMaker::Plain(value)) => {
            if fns.element_type() != value.fns().element_type() {
                return None;
            }
            let words = &mut words[..fns.words()];
            if !value.equals_words(words) {
                value.write_words(words);
                request_update_auto_invalidations(&**element, context, fns.capabilities());
            }
            Some(InPlace::LinksHold)
        }
        (entry, ElementMaker::Node(maker)) => update_node_entry_in_place(
            entry,
            &**element,
            maker,
            EntrySource::Shared(element),
            context,
        ),
        _ => None,
    }
}

pub(super) struct StackTail<'a> {
    pub(super) held: NodeHeld,
    pub(super) element: &'a dyn AnyModifierElement,
    pub(super) maker: &'a dyn NodeMaker,
    pub(super) capabilities: NodeCapabilities,
}

impl StackTail<'_> {
    pub(super) fn update_in_place(
        self,
        entry: &mut ModifierNodeEntry,
        context: &mut dyn ModifierNodeContext,
    ) -> Option<InPlace> {
        update_node_entry_in_place(
            entry,
            self.element,
            self.maker,
            EntrySource::Stack(self.held),
            context,
        )
    }

    fn build_entry(
        self,
        attached: bool,
        context: &mut dyn ModifierNodeContext,
    ) -> (ModifierNodeEntry, bool) {
        new_node_entry(
            EntryElement::InNode(self.held),
            self.maker,
            self.capabilities,
            context,
            attached,
        )
    }
}

// Reconciles `chain` against `elements` and an optional stack-held `tail`.
// Returns `Some((fail_idx, scratch))` only when `tail` is `Some` and the
// chain fell off the fast path so the caller can box `tail` and finish
// rebuilding via `finish_tail_rebuild`.
pub(super) fn update_from_iter<'a, I>(
    chain: &mut ModifierNodeChain,
    elements: I,
    tail: Option<StackTail<'_>>,
    context: &mut dyn ModifierNodeContext,
) -> Option<(usize, ReconcileScratch)>
where
    I: Iterator<Item = &'a DynModifierElement>,
{
    if chain.entries.is_empty() {
        build_entries(chain, elements, tail, context);
        return None;
    }
    if chain.entries.is_packed() {
        chain.entries.materialize_packed();
    }
    let has_tail = tail.is_some();
    let mut scratch = ReconcileScratch::take();
    if let Some(fail_idx) = chain.reconcile(elements, tail, context, &mut scratch) {
        if has_tail {
            return Some((fail_idx, scratch));
        }
        chain.rebuild_tail(fail_idx, context, &mut scratch);
    }
    scratch.restore();
    None
}

#[inline(never)]
pub(super) fn update_from_slice_inner(
    chain: &mut ModifierNodeChain,
    elements: &[DynModifierElement],
    tail: Option<StackTail<'_>>,
    context: &mut dyn ModifierNodeContext,
) -> Option<(usize, ReconcileScratch)> {
    update_from_iter(chain, elements.iter(), tail, context)
}

#[cold]
#[inline(never)]
fn finish_tail_rebuild(
    chain: &mut ModifierNodeChain,
    fail_idx: usize,
    tail: DynModifierElement,
    mut scratch: ReconcileScratch,
    context: &mut dyn ModifierNodeContext,
) {
    scratch.elements.push(tail);
    chain.rebuild_tail(fail_idx, context, &mut scratch);
    scratch.restore();
}

#[cold]
#[inline(never)]
fn update_from_slice_boxed_tail(
    chain: &mut ModifierNodeChain,
    elements: &[DynModifierElement],
    tail: DynModifierElement,
    context: &mut dyn ModifierNodeContext,
) {
    let mut combined = Vec::with_capacity(elements.len() + 1);
    combined.extend_from_slice(elements);
    combined.push(tail);
    update_from_slice_inner(chain, &combined, None, context);
}

fn build_entries<'a, I>(
    chain: &mut ModifierNodeChain,
    elements: I,
    tail: Option<StackTail<'_>>,
    context: &mut dyn ModifierNodeContext,
) where
    I: Iterator<Item = &'a DynModifierElement>,
{
    chain
        .entries
        .reserve_exact(elements.size_hint().0 + usize::from(tail.is_some()));
    let attached = chain.is_attached();
    let mut capabilities = NodeCapabilities::empty();
    let mut delegating = false;
    for element in elements {
        let (entry, delegated) = new_entry(element, context, attached);
        capabilities |= entry.capabilities();
        delegating |= delegated;
        chain.entries.push(entry);
    }
    if let Some(tail) = tail {
        let (tail_entry, tail_delegating) = tail.build_entry(attached, context);
        capabilities |= tail_entry.capabilities();
        delegating |= tail_delegating;
        chain.entries.push(tail_entry);
    }
    request_auto_invalidations(context, capabilities);
    if delegating {
        chain.order_with_delegates();
    } else {
        chain.entries.clear_delegated_order();
    }
    chain.link_aggregates();
}

// Reconciles `chain` against `elements` followed by `tail` without boxing
// `tail` into an `Rc` when `tail` is held by its node (`FROM_NODE`) and the
// chain either builds fresh or updates every slot in place.
pub(super) fn update_from_slice_with_tail<E: ModifierNodeElement>(
    chain: &mut ModifierNodeChain,
    elements: &[DynModifierElement],
    tail: E,
    context: &mut dyn ModifierNodeContext,
) {
    let Some(held) = NodeHeld::of::<E>() else {
        update_from_slice_boxed_tail(chain, elements, modifier_element(tail), context);
        return;
    };
    if tail.key().is_some() {
        update_from_slice_boxed_tail(chain, elements, modifier_element(tail), context);
        return;
    }
    let typed = TypedModifierElement::new(tail);
    let stack_tail = StackTail {
        held,
        element: &typed,
        maker: &typed,
        capabilities: typed.capabilities(),
    };
    if let Some((fail_idx, scratch)) =
        update_from_slice_inner(chain, elements, Some(stack_tail), context)
    {
        finish_tail_rebuild(
            chain,
            fail_idx,
            modifier_element(typed.into_inner()),
            scratch,
            context,
        );
    }
}

pub(super) fn request_update_auto_invalidations(
    element: &dyn AnyModifierElement,
    context: &mut dyn ModifierNodeContext,
    capabilities: NodeCapabilities,
) {
    if let Some(kind) = element.update_invalidation_kind() {
        context.invalidate_capabilities(NodeCapabilities::for_invalidation(kind));
    } else if element.auto_invalidates_on_update() {
        context.invalidate_capabilities(capabilities);
    }
}

pub(super) fn request_auto_invalidations(
    context: &mut dyn ModifierNodeContext,
    capabilities: NodeCapabilities,
) {
    context.invalidate_capabilities(capabilities);
}

pub(super) fn init_single_node_with<E: ModifierNodeElement>(
    chain: &mut ModifierNodeChain,
    capabilities: NodeCapabilities,
    build: impl FnOnce(WeakNodeHandle<E::Node>) -> E::Node,
) -> bool {
    if !chain.entries.is_empty() || chain.entries.header().attached() {
        return false;
    }
    let Some(held) = NodeHeld::of::<E>() else {
        return false;
    };
    let node: std::rc::Rc<RefCell<E::Node>> = std::rc::Rc::new_cyclic(|weak| {
        let handle = WeakNodeHandle::from_weak(std::rc::Weak::clone(weak));
        let built = build(handle);
        built.node_state().set_capabilities(capabilities);
        RefCell::new(built)
    });
    let node: std::rc::Rc<RefCell<dyn ModifierNode>> = node;
    let mut header = chain.entries.header().clone_meta();
    header.set_capabilities(capabilities);
    let old = std::mem::replace(
        &mut chain.entries,
        ChainEntries::OneNode {
            header,
            element: EntryElement::InNode(held),
            node,
        },
    );
    if matches!(old, ChainEntries::Empty(_)) {
        std::mem::forget(old);
    } else {
        drop(old);
    }
    true
}

pub(super) fn init_single_slab_node<E: ModifierNodeElement>(
    chain: &mut ModifierNodeChain,
    capabilities: NodeCapabilities,
    slab: SlabNode,
) -> bool {
    init_single_slab_with::<E>(chain, capabilities, slab, |slab| {
        slab.cell()
            .borrow()
            .node_state()
            .set_capabilities(capabilities);
    })
}

pub(super) fn init_prepared_single_slab_node<E: ModifierNodeElement>(
    chain: &mut ModifierNodeChain,
    capabilities: NodeCapabilities,
    slab: SlabNode,
) -> bool {
    init_single_slab_with::<E>(chain, capabilities, slab, |slab| {
        debug_assert_eq!(
            slab.cell().borrow().node_state().capabilities(),
            capabilities,
            "prepared slab node must already carry its capabilities"
        );
    })
}

#[inline]
fn init_single_slab_with<E: ModifierNodeElement>(
    chain: &mut ModifierNodeChain,
    capabilities: NodeCapabilities,
    slab: SlabNode,
    prepare: impl FnOnce(&SlabNode),
) -> bool {
    let ChainEntries::Empty(header) = &chain.entries else {
        return false;
    };
    if header.attached() {
        return false;
    }
    let Some(held) = NodeHeld::of::<E>() else {
        return false;
    };
    prepare(&slab);
    let mut header = chain.entries.header().clone_meta();
    header.set_capabilities(capabilities);
    let old = std::mem::replace(
        &mut chain.entries,
        ChainEntries::OneSlab { header, held, slab },
    );
    if matches!(old, ChainEntries::Empty(_)) {
        std::mem::forget(old);
    } else {
        drop(old);
    }
    true
}

fn mark_single_leaf_attached(state: &crate::modifier::NodeState) {
    state.set_attached(true);
}

pub(super) fn attach_unattached_single_leaf<N: ModifierNode + 'static>(
    chain: &mut ModifierNodeChain,
) -> bool {
    if chain.entries.header().attached() {
        return false;
    }
    let header = match &mut chain.entries {
        ChainEntries::OneSlab { header, slab, .. } => {
            if !slab.chunk().visit_node_state(
                slab.slot(),
                TypeId::of::<N>(),
                mark_single_leaf_attached,
            ) {
                return false;
            }
            header
        }
        ChainEntries::OneNode { header, node, .. } => {
            let borrowed = node.borrow();
            if !borrowed.as_any().is::<N>() {
                return false;
            }
            borrowed.node_state().set_attached(true);
            header
        }
        _ => return false,
    };
    header.set_attached(true);
    true
}
