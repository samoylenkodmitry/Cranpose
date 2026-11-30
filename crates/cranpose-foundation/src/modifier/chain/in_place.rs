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

pub(super) fn update_from_dyn_iter<'a>(
    chain: &mut ModifierNodeChain,
    elements: &mut dyn Iterator<Item = &'a DynModifierElement>,
    context: &mut dyn ModifierNodeContext,
) {
    if chain.entries.is_empty() {
        build_entries(chain, elements, None, context);
        return;
    }
    let mut scratch = RECONCILE_SCRATCH
        .try_with(|scratch| std::mem::take(&mut *scratch.borrow_mut()))
        .unwrap_or_default();
    chain.reconcile(elements, context, &mut scratch);
    scratch.elements.clear();
    scratch.final_slots.clear();
    let _ = RECONCILE_SCRATCH.try_with(|slot| *slot.borrow_mut() = scratch);
}

fn build_entries<'a>(
    chain: &mut ModifierNodeChain,
    elements: &mut dyn Iterator<Item = &'a DynModifierElement>,
    tail: Option<(ModifierNodeEntry, bool)>,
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
    if let Some((tail_entry, tail_delegating)) = tail {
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

fn try_update_with_stack_tail(
    chain: &mut ModifierNodeChain,
    elements: &[DynModifierElement],
    held_tail: EntryElement,
    tail_element: &dyn AnyModifierElement,
    tail_maker: &dyn NodeMaker,
    tail_caps: NodeCapabilities,
    context: &mut dyn ModifierNodeContext,
) -> Result<(), Option<usize>> {
    if chain.entries.is_empty() {
        let tail_entry = ModifierNodeEntry::of_stack_node(held_tail, tail_maker, tail_caps);
        let tail_delegating = tail_entry.node().is_some_and(|node| {
            let mut node = node.borrow_mut();
            if chain.attached {
                attach_node_tree(&mut *node, context);
            }
            tail_maker.update_node(&mut *node);
            delegates(&*node)
        });
        let mut iter = elements.iter();
        build_entries(
            chain,
            &mut iter,
            Some((tail_entry, tail_delegating)),
            context,
        );
        return Ok(());
    }
    if chain.entries.len() != elements.len() + 1 {
        return Err(None);
    }
    let mut relink = false;
    for (idx, element) in elements.iter().enumerate() {
        match update_entry_in_place(&mut chain.entries[idx], element, context) {
            Some(outcome) => relink |= outcome == InPlace::Relink,
            None => return Err(Some(idx)),
        }
    }
    let Some(outcome) = update_node_entry_in_place(
        &mut chain.entries[elements.len()],
        tail_element,
        tail_maker,
        || held_tail,
        context,
    ) else {
        return Err(Some(elements.len()));
    };
    if relink || outcome == InPlace::Relink {
        chain.sync_chain_links();
    }
    Ok(())
}

#[cold]
fn rebuild_slice_from(
    chain: &mut ModifierNodeChain,
    fail_idx: usize,
    rest: &[DynModifierElement],
    tail: DynModifierElement,
    context: &mut dyn ModifierNodeContext,
) {
    let mut scratch = RECONCILE_SCRATCH
        .try_with(|scratch| std::mem::take(&mut *scratch.borrow_mut()))
        .unwrap_or_default();
    scratch.elements.clear();
    scratch.elements.extend(rest.iter().cloned());
    scratch.elements.push(tail);
    chain.rebuild_tail(fail_idx, context, &mut scratch);
    scratch.elements.clear();
    scratch.final_slots.clear();
    let _ = RECONCILE_SCRATCH.try_with(|slot| *slot.borrow_mut() = scratch);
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
        let tail = modifier_element(tail);
        chain.update_slice_with_boxed_tail(elements, Some(&tail), context);
        return;
    }
    let typed = TypedModifierElement::new(tail);
    let Some(held_tail) = EntryElement::new_stack(&typed) else {
        let tail = modifier_element(typed.into_inner());
        chain.update_slice_with_boxed_tail(elements, Some(&tail), context);
        return;
    };
    match try_update_with_stack_tail(
        chain,
        elements,
        held_tail,
        &typed,
        &typed,
        typed.capabilities(),
        context,
    ) {
        Ok(()) => {}
        Err(Some(fail_at)) => {
            let tail = modifier_element(typed.into_inner());
            rebuild_slice_from(chain, fail_at, &elements[fail_at..], tail, context);
        }
        Err(None) => {
            let tail = modifier_element(typed.into_inner());
            chain.update_slice_with_boxed_tail(elements, Some(&tail), context);
        }
    }
}
