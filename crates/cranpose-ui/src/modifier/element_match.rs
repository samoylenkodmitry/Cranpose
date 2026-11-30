// How a modifier's elements compare with the elements held before them, in
// order: those of an earlier modifier, or those a node's chain holds.

use cranpose_foundation::{
    AnyModifierElement, DynModifierElement, HeldElement, NodeCapabilities, SharedModifierElement,
};

use super::{InPlaceReach, InPlaceUpdate, Modifier, elements::ModifierKind};

// Which differences between two elements a comparison passes over.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ElementMatch {
    // None: two elements match when they are one element or compare equal,
    // and an element that asks for an update on every set matches only
    // itself.
    Equal,
    // Those layout does not read: two elements of one type that only draw
    // match whatever they draw.
    Structural,
}

// Whether `held` are `modifier`'s elements, one for one, as `rule` compares them.
pub(crate) fn elements_match<'a>(
    mut held: impl ExactSizeIterator<Item = HeldElement<'a>>,
    modifier: &Modifier,
    rule: ElementMatch,
) -> bool {
    match &modifier.kind {
        ModifierKind::Empty => held.len() == 0,
        ModifierKind::Packed(packed) => {
            held.len() == packed.len()
                && held
                    .zip(packed.iter())
                    .all(|(a, b)| element_matches(a, &b.to_dyn_element(), rule))
        }
        ModifierKind::Shared(shared) => {
            held.len() == 1
                && held
                    .next()
                    .is_some_and(|a| shared_element_matches(a, shared, rule))
        }
        ModifierKind::Many(chain) => {
            let elements = &chain.elements;
            held.len() == elements.len()
                && held.zip(elements).all(|(a, b)| element_matches(a, b, rule))
        }
    }
}

// Whether `held` are `modifier`'s elements, one for one, as `rule` compares them,
// and one element more after them.
pub(crate) fn elements_match_but_last<'a>(
    mut held: impl ExactSizeIterator<Item = HeldElement<'a>>,
    modifier: &Modifier,
    rule: ElementMatch,
) -> bool {
    match &modifier.kind {
        ModifierKind::Empty => held.len() == 1,
        ModifierKind::Packed(packed) => {
            held.len() == packed.len() + 1
                && held
                    .zip(packed.iter())
                    .all(|(a, b)| element_matches(a, &b.to_dyn_element(), rule))
        }
        ModifierKind::Shared(shared) => {
            held.len() == 2
                && held
                    .next()
                    .is_some_and(|a| shared_element_matches(a, shared, rule))
        }
        ModifierKind::Many(chain) => {
            let elements = &chain.elements;
            held.len() == elements.len() + 1
                && held.zip(elements).all(|(a, b)| element_matches(a, b, rule))
        }
    }
}

// Whether `a` and `b` hold equal elements as `rule` compares them: those of
// one shared list or equal packed encoding without comparing them element by element.
pub(crate) fn modifiers_match(a: &Modifier, b: &Modifier, rule: ElementMatch) -> bool {
    if a.kind.shares_storage(&b.kind) {
        return true;
    }
    a.with_elements(|left| elements_match(left.iter().map(HeldElement::from), b, rule))
}

fn element_matches(a: HeldElement<'_>, b: &DynModifierElement, rule: ElementMatch) -> bool {
    match rule {
        ElementMatch::Equal => a.matches(b),
        ElementMatch::Structural => {
            a.is(b)
                || (a.element_type() == b.element_type()
                    && a.capabilities() == NodeCapabilities::DRAW
                    && b.capabilities() == NodeCapabilities::DRAW)
                || a.equals(&**b)
        }
    }
}

fn shared_element_matches(
    a: HeldElement<'_>,
    b: &SharedModifierElement,
    rule: ElementMatch,
) -> bool {
    match rule {
        ElementMatch::Equal => a.matches_shared(b),
        ElementMatch::Structural => {
            a.is_shared(b)
                || (a.element_type() == b.element_type()
                    && a.capabilities() == NodeCapabilities::DRAW
                    && b.capabilities() == NodeCapabilities::DRAW)
                || a.equals(&**b)
        }
    }
}

// How a modifier's elements compare with the elements a chain holds, from
// one walk of both: what a set of the modifier needs to know.
pub(crate) struct SetMatch {
    pub(crate) equal: bool,
    pub(crate) structural: bool,
    pub(crate) in_place: Option<InPlaceUpdate>,
}

// Compares `held` with `modifier`'s elements, each pair once.
pub(crate) fn match_for_set<'a>(
    mut held: impl ExactSizeIterator<Item = HeldElement<'a>>,
    modifier: &Modifier,
) -> SetMatch {
    let count = held.len();
    let target_len = modifier.element_count();
    let mut matched = SetMatch {
        equal: count == target_len,
        structural: count == target_len,
        in_place: (count == target_len && count <= u64::BITS as usize).then_some(InPlaceUpdate {
            reach: InPlaceReach::Node,
            elements: 0,
        }),
    };
    if !matched.structural || count == 0 {
        return matched;
    }
    match &modifier.kind {
        ModifierKind::Empty => matched,
        ModifierKind::Packed(packed) => matched.finish_packed(held, packed),
        ModifierKind::Shared(shared) => matched.finish_shared(held, shared),
        ModifierKind::Many(chain) => matched.finish_many(held, &chain.elements),
    }
}

impl SetMatch {
    fn finish_packed<'a>(
        mut self,
        held: impl ExactSizeIterator<Item = HeldElement<'a>>,
        packed: &super::packed::Packed,
    ) -> Self {
        for (index, (a, plain)) in held.zip(packed.iter()).enumerate() {
            let b = plain.to_dyn_element();
            if a.is_kept_by_value() && a.matches(&b) {
                continue;
            }
            let asks_update = a.requires_update();
            if !asks_update && !a.is_kept_by_value() && a.equals(&*b) {
                continue;
            }
            self.differ_at_any(index, a, &*b, asks_update);
            if !self.structural && self.in_place.is_none() {
                break;
            }
        }
        self
    }

    fn finish_shared<'a>(
        mut self,
        mut held: impl ExactSizeIterator<Item = HeldElement<'a>>,
        shared: &SharedModifierElement,
    ) -> Self {
        if let Some(a) = held.next() {
            let same_shared = a.is_shared(shared);
            let asks_update = a.requires_update() || shared.requires_update();
            if same_shared || (!asks_update && a.equals(&**shared)) {
                if asks_update {
                    self.in_place = None;
                }
                return self;
            }
            self.differ_at_any(0, a, &**shared, asks_update);
        }
        self
    }

    fn finish_many<'a>(
        mut self,
        held: impl ExactSizeIterator<Item = HeldElement<'a>>,
        elements: &[DynModifierElement],
    ) -> Self {
        for (index, (a, b)) in held.zip(elements).enumerate() {
            if a.is_kept_by_value() && a.matches(b) {
                continue;
            }
            let shared = a.is(b);
            let asks_update = a.requires_update() || b.requires_update();
            if shared || (!asks_update && !a.is_kept_by_value() && a.equals(&**b)) {
                if asks_update {
                    self.in_place = None;
                }
                continue;
            }
            self.differ_at_any(index, a, &**b, asks_update);
            if !self.structural && self.in_place.is_none() {
                break;
            }
        }
        self
    }
    fn differ_at_any(
        &mut self,
        index: usize,
        a: HeldElement<'_>,
        b: &dyn AnyModifierElement,
        asks_update: bool,
    ) {
        self.equal = false;
        let same = asks_update && a.equals(b);
        let element_type = a.element_type();
        let same_type = b.element_type() == element_type;
        self.structural &= same
            || (same_type
                && a.capabilities() == NodeCapabilities::DRAW
                && b.capabilities() == NodeCapabilities::DRAW);
        if let Some(update) = &mut self.in_place {
            match InPlaceReach::of(element_type).filter(|_| same_type && !asks_update) {
                Some(InPlaceReach::Node) => update.elements |= 1 << index,
                Some(InPlaceReach::Measure) => {
                    if update.reach == InPlaceReach::Node {
                        update.reach = InPlaceReach::Measure;
                    }
                    update.elements |= 1 << index;
                }
                Some(InPlaceReach::Resolved) => {
                    update.reach = InPlaceReach::Resolved;
                    update.elements |= 1 << index;
                }
                None => self.in_place = None,
            }
        }
    }
}
