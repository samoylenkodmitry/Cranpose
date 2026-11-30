use super::{
    AnyModifierElement, DynModifierElement, ElementMaker, EntryElement, ModifierNodeChain,
    ModifierNodeContext, ModifierNodeElement, ModifierNodeEntry, NodeCapabilities, NodeMaker,
    RECONCILE_SCRATCH, TypedModifierElement, attach_node_tree, delegates, modifier_element,
    new_entry, request_auto_invalidations, request_update_auto_invalidations,
};

// What updating an entry in place did to the chain's links.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum InPlace {
    // The links and capability aggregates stand as they were.
    LinksHold,
    // The entry's capabilities changed, or its updated node delegates and
    // may have changed its delegates: the chain links again.
    Relink,
}

fn update_node_entry_in_place(
    entry: &mut ModifierNodeEntry,
    element: &dyn AnyModifierElement,
    maker: &dyn NodeMaker,
    new_held: impl FnOnce() -> EntryElement,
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
        *held = new_held();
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
            || EntryElement::new(element, maker),
            context,
        ),
        _ => None,
    }
}

pub(super) struct StackTail<'a> {
    pub(super) held: EntryElement,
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
        update_node_entry_in_place(entry, self.element, self.maker, || self.held, context)
    }

    fn build_entry(
        self,
        attached: bool,
        context: &mut dyn ModifierNodeContext,
    ) -> (ModifierNodeEntry, bool) {
        let entry = ModifierNodeEntry::of_stack_node(self.held, self.maker, self.capabilities);
        let delegating = entry.node().is_some_and(|node| {
            let mut node = node.borrow_mut();
            if attached {
                attach_node_tree(&mut *node, context);
            }
            self.maker.update_node(&mut *node);
            delegates(&*node)
        });
        (entry, delegating)
    }
}

pub(super) fn update_from_dyn_iter<'a>(
    chain: &mut ModifierNodeChain,
    elements: &mut dyn Iterator<Item = &'a DynModifierElement>,
    tail: Option<StackTail<'_>>,
    context: &mut dyn ModifierNodeContext,
) {
    if chain.entries.is_empty() {
        build_entries(chain, elements, tail, context);
        return;
    }
    let mut scratch = RECONCILE_SCRATCH
        .try_with(|scratch| std::mem::take(&mut *scratch.borrow_mut()))
        .unwrap_or_default();
    if let Some(fail_idx) = chain.reconcile(elements, tail, context, &mut scratch) {
        chain.rebuild_tail(fail_idx, context, &mut scratch);
    }
    scratch.elements.clear();
    scratch.final_slots.clear();
    let _ = RECONCILE_SCRATCH.try_with(|slot| *slot.borrow_mut() = scratch);
}

fn build_entries<'a>(
    chain: &mut ModifierNodeChain,
    elements: &mut dyn Iterator<Item = &'a DynModifierElement>,
    tail: Option<StackTail<'_>>,
    context: &mut dyn ModifierNodeContext,
) {
    chain
        .entries
        .reserve_exact(elements.size_hint().0 + usize::from(tail.is_some()));
    let mut capabilities = NodeCapabilities::empty();
    let mut delegating = false;
    for element in elements {
        let (entry, delegated) = new_entry(element, context, chain.attached);
        capabilities |= entry.capabilities();
        delegating |= delegated;
        chain.entries.push(entry);
    }
    if let Some(tail) = tail {
        let (tail_entry, tail_delegating) = tail.build_entry(chain.attached, context);
        capabilities |= tail_entry.capabilities();
        delegating |= tail_delegating;
        chain.entries.push(tail_entry);
    }
    request_auto_invalidations(context, capabilities);
    if delegating {
        chain.order_with_delegates();
    } else {
        chain.delegated_order = None;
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
    if E::FROM_NODE.is_none() || tail.key().is_some() {
        let boxed = modifier_element(tail);
        let mut iter = elements.iter().chain(std::iter::once(&boxed));
        update_from_dyn_iter(chain, &mut iter, None, context);
        return;
    }
    let typed = TypedModifierElement::new(tail);
    let Some(held) = EntryElement::new_stack(&typed) else {
        let boxed = modifier_element(typed.into_inner());
        let mut iter = elements.iter().chain(std::iter::once(&boxed));
        update_from_dyn_iter(chain, &mut iter, None, context);
        return;
    };
    let stack_tail = StackTail {
        held,
        element: &typed,
        maker: &typed,
        capabilities: typed.capabilities(),
    };
    if chain.entries.is_empty() {
        let mut iter = elements.iter();
        build_entries(chain, &mut iter, Some(stack_tail), context);
        return;
    }
    let mut scratch = RECONCILE_SCRATCH
        .try_with(|scratch| std::mem::take(&mut *scratch.borrow_mut()))
        .unwrap_or_default();
    let failed = {
        let mut iter = elements.iter();
        chain.reconcile(&mut iter, Some(stack_tail), context, &mut scratch)
    };
    if let Some(fail_idx) = failed {
        scratch.elements.push(modifier_element(typed.into_inner()));
        chain.rebuild_tail(fail_idx, context, &mut scratch);
    }
    scratch.elements.clear();
    scratch.final_slots.clear();
    let _ = RECONCILE_SCRATCH.try_with(|slot| *slot.borrow_mut() = scratch);
}
