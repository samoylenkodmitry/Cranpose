// How a modifier's elements compare with the elements held before them, in
// order: those of an earlier modifier, or those a node's chain holds.

use cranpose_foundation::{DynModifierElement, HeldElement, NodeCapabilities};

use super::{InPlaceReach, InPlaceUpdate, Modifier};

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
    held: impl ExactSizeIterator<Item = HeldElement<'a>>,
    modifier: &Modifier,
    rule: ElementMatch,
) -> bool {
    if held.len() != modifier.element_count() {
        return false;
    }
    modifier.with_elements(|elements| {
        held.len() == elements.len() && held.zip(elements).all(|(a, b)| element_matches(a, b, rule))
    })
}

// Whether `held` are `modifier`'s elements, one for one, as `rule` compares them,
// and one element more after them.
#[inline(never)]
pub(crate) fn elements_match_but_last<'a>(
    held: impl ExactSizeIterator<Item = HeldElement<'a>>,
    modifier: &Modifier,
    rule: ElementMatch,
) -> bool {
    if held.len() != modifier.element_count() + 1 {
        return false;
    }
    modifier.with_elements(|elements| {
        held.len() == elements.len() + 1
            && held.zip(elements).all(|(a, b)| element_matches(a, b, rule))
    })
}

// Whether `a` and `b` hold equal elements as `rule` compares them: those of
// one shared list or equal packed encoding without comparing them element by element.
pub(crate) fn modifiers_match(a: &Modifier, b: &Modifier, rule: ElementMatch) -> bool {
    if a.kind.shares_storage(&b.kind) {
        return true;
    }
    modifiers_match_slow(a, b, rule)
}

#[inline(never)]
fn modifiers_match_slow(a: &Modifier, b: &Modifier, rule: ElementMatch) -> bool {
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

// How a modifier's elements compare with the elements a chain holds, from
// one walk of both: what a set of the modifier needs to know.
pub(crate) struct SetMatch {
    pub(crate) equal: bool,
    pub(crate) structural: bool,
    pub(crate) in_place: Option<InPlaceUpdate>,
}

// Compares `held` with `elements`, each pair once.
pub(crate) fn match_elements_for_set<'a>(
    held: impl ExactSizeIterator<Item = HeldElement<'a>>,
    elements: &[DynModifierElement],
) -> SetMatch {
    let count = held.len();
    let mut matched = SetMatch {
        equal: count == elements.len(),
        structural: count == elements.len(),
        in_place: (count == elements.len() && count <= u64::BITS as usize).then_some(
            InPlaceUpdate {
                reach: InPlaceReach::Node,
                elements: 0,
            },
        ),
    };
    if !matched.structural {
        return matched;
    }
    for (index, (a, b)) in held.zip(elements).enumerate() {
        if a.is_kept_by_value() && a.matches(b) {
            continue;
        }
        let shared = a.is(b);
        let asks_update = a.requires_update() || b.requires_update();
        if shared || (!asks_update && !a.is_kept_by_value() && a.equals(&**b)) {
            if asks_update {
                matched.in_place = None;
            }
            continue;
        }
        matched.differ_at(index, a, b, asks_update);
        if !matched.structural && matched.in_place.is_none() {
            break;
        }
    }
    matched
}

impl SetMatch {
    fn differ_at(
        &mut self,
        index: usize,
        a: HeldElement<'_>,
        b: &DynModifierElement,
        asks_update: bool,
    ) {
        self.equal = false;
        let same = asks_update && a.equals(&**b);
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
