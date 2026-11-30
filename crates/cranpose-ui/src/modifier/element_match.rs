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

// Whether `held` are `elements`, one for one, as `rule` compares them. The
// callers take a modifier's elements once: each take decodes its kind.
pub(crate) fn elements_match<'a>(
    held: impl ExactSizeIterator<Item = HeldElement<'a>>,
    elements: &[DynModifierElement],
    rule: ElementMatch,
) -> bool {
    held.len() == elements.len() && held.zip(elements).all(|(a, b)| element_matches(a, b, rule))
}

// Whether `held` are `elements`, one for one, as `rule` compares them, and
// one element more after them.
pub(crate) fn elements_match_but_last<'a>(
    held: impl ExactSizeIterator<Item = HeldElement<'a>>,
    elements: &[DynModifierElement],
    rule: ElementMatch,
) -> bool {
    held.len() == elements.len() + 1 && held.zip(elements).all(|(a, b)| element_matches(a, b, rule))
}

// Whether `a` and `b` hold equal elements as `rule` compares them: those of
// one shared list without comparing them.
pub(crate) fn modifiers_match(a: &Modifier, b: &Modifier, rule: ElementMatch) -> bool {
    a.kind.shares_storage(&b.kind)
        || elements_match(
            a.as_elements().iter().map(HeldElement::from),
            b.as_elements(),
            rule,
        )
}

#[inline(never)]
fn element_matches(a: HeldElement<'_>, b: &DynModifierElement, rule: ElementMatch) -> bool {
    match rule {
        ElementMatch::Equal => a.matches(b),
        // One element in both, as a kept chain shares them, matches too.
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
    // Whether the chain holds the modifier's elements as `ElementMatch::Equal`
    // compares them.
    pub(crate) equal: bool,
    // Whether it holds them as `ElementMatch::Structural` compares them.
    pub(crate) structural: bool,
    // The update in place from the chain's elements to the modifier's, when
    // they line up one for one and are equal except elements that
    // `InPlaceReach::of` accepts: how far it reaches, and the elements it
    // updates. `None` when another element differs, or the chain is too
    // long to name its elements; an element that asks for an update on
    // every set counts as different.
    pub(crate) in_place: Option<InPlaceUpdate>,
}

// Compares `held` with `modifier`'s elements, each pair once.
pub(crate) fn match_for_set<'a>(
    held: impl ExactSizeIterator<Item = HeldElement<'a>>,
    modifier: &Modifier,
) -> SetMatch {
    let elements = modifier.as_elements();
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
        // Most pairs are equal values the chain keeps: one compare tells,
        // and an equal element asks for no update either.
        if a.is_kept_by_value() && a.matches(b) {
            continue;
        }
        // One element in both, as a kept chain shares them.
        let shared = a.is(b);
        let asks_update = a.requires_update() || b.requires_update();
        // Most pairs are equal: they leave everything as it is. An update
        // in place skips them, as it would find them equal again.
        if shared || (!asks_update && !a.is_kept_by_value() && a.equals(&**b)) {
            if asks_update {
                matched.in_place = None;
            }
            continue;
        }
        matched.differ_at(index, (a, b), asks_update);
        if !matched.structural && matched.in_place.is_none() {
            break;
        }
    }
    matched
}

impl SetMatch {
    // Takes in the pair `a` and `b` at `index`, which differ or ask for an
    // update on every set, as `asks_update` tells.
    fn differ_at(
        &mut self,
        index: usize,
        (a, b): (HeldElement<'_>, &DynModifierElement),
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
                    // A parent data change of another element reaches further.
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
