// The elements a modifier holds, how two modifiers join, and the inspector
// metadata that travels with them.

use std::rc::Rc;

use cranpose_core::ProvidedValue;
use cranpose_foundation::{DynModifierElement, SharedModifierElement};
use smallvec::SmallVec;

use super::{
    InspectorMetadata, Modifier,
    packed::{Packed, Plain},
};

fn inspector_slice(inspector: &Option<Rc<Vec<InspectorMetadata>>>) -> &[InspectorMetadata] {
    inspector_slice_of(inspector.as_ref())
}

fn inspector_slice_of(inspector: Option<&Rc<Vec<InspectorMetadata>>>) -> &[InspectorMetadata] {
    inspector.map_or(&[], |list| list.as_slice())
}

// Cold: only a build that records inspector metadata reaches it.
#[cold]
#[inline(never)]
fn merged_inspector(
    first: &[InspectorMetadata],
    second: &[InspectorMetadata],
) -> Option<Rc<Vec<InspectorMetadata>>> {
    if first.is_empty() && second.is_empty() {
        return None;
    }
    Some(Rc::new(first.iter().chain(second).cloned().collect()))
}

// A modifier's elements, when it holds several: a chain of up to four
// lives inline in its one shared allocation.
pub(super) type ModifierElements = SmallVec<[DynModifierElement; 4]>;

// The elements of a modifier that holds several, or one with inspector
// metadata, in one shared allocation, which the chain's later links extend
// in place while it is the only owner.
#[derive(Default)]
pub(super) struct ManyElements {
    pub(super) elements: ModifierElements,
    // `None` when no element records inspector metadata, which is always
    // outside tests and modifier debugging: no allocation.
    inspector: Option<Rc<Vec<InspectorMetadata>>>,
    provides_composition_locals: bool,
}

impl ManyElements {
    // `first` followed by `more`. Elements move into the joined chain;
    // only those another modifier also holds are copied.
    #[inline(never)]
    fn joined(first: ModifierKind, more: ModifierKind) -> Rc<Self> {
        let (mut chain, first) = match first {
            ModifierKind::Many(chain) => (chain, ModifierKind::Empty),
            first => (Rc::default(), first),
        };
        if let Some(owned) = Rc::get_mut(&mut chain) {
            owned.push(first);
            owned.push(more);
            return chain;
        }
        let mut copy = Self::default();
        copy.append(&chain);
        copy.push(more);
        Rc::new(copy)
    }

    fn push(&mut self, more: ModifierKind) {
        match more {
            ModifierKind::Empty => {}
            ModifierKind::Packed(packed) => packed.unpack_into(&mut self.elements),
            ModifierKind::Shared(shared) => {
                self.provides_composition_locals |= shared.provides_composition_locals();
                self.elements.push(DynModifierElement::from_shared(shared));
            }
            ModifierKind::Many(shared) => self.append(&shared),
        }
    }

    #[inline(never)]
    fn append(&mut self, shared: &Self) {
        self.provides_composition_locals |= shared.provides_composition_locals;
        if shared.inspector.is_some() {
            self.inspector = merged_inspector(
                inspector_slice(&self.inspector),
                inspector_slice(&shared.inspector),
            );
        }
        for element in &shared.elements {
            self.elements.push(element.clone());
        }
    }
}

// What a modifier holds.
#[derive(Clone)]
pub(super) enum ModifierKind {
    Empty,
    // Up to four built-in plain elements packed inline with no allocation.
    Packed(Packed),
    // A lone node-making element without inspector metadata.
    Shared(SharedModifierElement),
    Many(Rc<ManyElements>),
}

const _: () = assert!(
    size_of::<ModifierKind>() == 32,
    "ModifierKind must stay 32 bytes"
);
const _: () = assert!(size_of::<Modifier>() == 32, "Modifier must stay 32 bytes");

impl ModifierKind {
    pub(super) fn shares_storage(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Empty, Self::Empty) => true,
            (Self::Packed(a), Self::Packed(b)) => a.same_encoding(b),
            (Self::Shared(a), Self::Shared(b)) => a.ptr_eq(b),
            (Self::Many(a), Self::Many(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
}

pub(crate) type ModifierInspectorIterator<'a> = std::slice::Iter<'a, InspectorMetadata>;

impl Modifier {
    pub(super) const fn from_const_packed(packed: Packed) -> Self {
        Self {
            kind: ModifierKind::Packed(packed),
        }
    }

    #[inline]
    pub(crate) fn as_packed(&self) -> Option<Packed> {
        match self.kind {
            ModifierKind::Packed(packed) => Some(packed),
            _ => None,
        }
    }

    /// This modifier followed by `next`.
    ///
    /// It takes `self`: a modifier built link by link owns its elements
    /// alone, so each link joins them in place instead of copying the chain.
    /// Clone a modifier first to keep using it; the join then copies it.
    // One copy: every builder call of an app's bodies joins through it.
    #[inline(never)]
    pub fn then(self, next: Self) -> Self {
        let kind = match (self.kind, next.kind) {
            (ModifierKind::Empty, kind) | (kind, ModifierKind::Empty) => kind,
            (ModifierKind::Packed(a), ModifierKind::Packed(b)) => match a.try_join(b) {
                Some(joined) => ModifierKind::Packed(joined),
                None => ModifierKind::Many(ManyElements::joined(
                    ModifierKind::Packed(a),
                    ModifierKind::Packed(b),
                )),
            },
            (first, more) => ModifierKind::Many(ManyElements::joined(first, more)),
        };
        Self { kind }
    }

    #[inline]
    pub(crate) fn has_provided_locals(&self) -> bool {
        matches!(self.kind, ModifierKind::Shared(_) | ModifierKind::Many(_))
    }

    #[inline]
    pub(crate) fn is_trivial_to_drop(&self) -> bool {
        const { assert!(!std::mem::needs_drop::<Packed>(), "Packed has no drop glue") };
        matches!(self.kind, ModifierKind::Empty | ModifierKind::Packed(_))
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn push_raw_words<const N: usize>(self, code: u32, words: [u32; N]) -> Self {
        match self.kind {
            ModifierKind::Empty => Self {
                kind: ModifierKind::Packed(Packed::from_small_words(code, words)),
            },
            ModifierKind::Packed(mut packed) => {
                if packed.try_push_small(code, words) {
                    Self {
                        kind: ModifierKind::Packed(packed),
                    }
                } else {
                    Self::push_raw_words_spill(
                        Self {
                            kind: ModifierKind::Packed(packed),
                        },
                        code,
                        words,
                    )
                }
            }
            kind => Self::push_raw_words_spill(Self { kind }, code, words),
        }
    }

    #[cold]
    #[inline(never)]
    fn push_raw_words_spill<const N: usize>(self, code: u32, words: [u32; N]) -> Self {
        self.then(Self {
            kind: ModifierKind::Packed(Packed::from_small_words(code, words)),
        })
    }

    #[inline]
    pub(super) fn push_raw_0(self, code: u32) -> Self {
        self.push_raw_words(code, [])
    }

    #[inline]
    pub(super) fn push_raw_1(self, code: u32, w0: u32) -> Self {
        self.push_raw_words(code, [w0])
    }

    #[inline]
    pub(super) fn push_raw_2(self, code: u32, w0: u32, w1: u32) -> Self {
        self.push_raw_words(code, [w0, w1])
    }

    // Appends one built-in plain element without allocating while the chain fits in `Packed`.
    #[inline(never)]
    pub(super) fn push_plain(mut self, plain: &Plain) -> Self {
        let mut buf = [0u32; 5];
        let (code, count) = plain.encode(&mut buf);
        match &mut self.kind {
            ModifierKind::Empty => {
                self.kind = ModifierKind::Packed(Packed::from_raw(code, &buf));
                return self;
            }
            ModifierKind::Packed(packed) => {
                if packed.try_push_encoded(code, &buf, count) {
                    return self;
                }
            }
            ModifierKind::Shared(_) | ModifierKind::Many(_) => {}
        }
        self.then(Self {
            kind: ModifierKind::Packed(Packed::from_raw(code, &buf)),
        })
    }

    #[inline]
    pub(super) fn push_plain_inspected(
        self,
        plain: &Plain,
        metadata: impl FnOnce() -> InspectorMetadata,
    ) -> Self {
        if super::inspector_metadata_enabled() {
            self.push_plain_with_metadata(plain, metadata())
        } else {
            self.push_plain(plain)
        }
    }

    #[cold]
    #[inline(never)]
    pub(super) fn push_plain_with_metadata(
        self,
        plain: &Plain,
        metadata: InspectorMetadata,
    ) -> Self {
        let one = Self {
            kind: ModifierKind::Packed(Packed::single(plain)),
        }
        .with_inspector_metadata(metadata);
        self.then(one)
    }

    // A modifier of `elements`, with the inspector metadata `inspector`.
    pub(super) fn of_elements(
        mut elements: ModifierElements,
        inspector: Option<Rc<Vec<InspectorMetadata>>>,
    ) -> Self {
        let kind = match (elements.len(), inspector) {
            (0, _) => ModifierKind::Empty,
            (1, None) => match elements.pop() {
                Some(element) => return Self::from_dyn_element(element),
                None => ModifierKind::Empty,
            },
            (_, inspector) => ModifierKind::Many(Rc::new(ManyElements {
                provides_composition_locals: elements
                    .iter()
                    .any(DynModifierElement::provides_composition_locals),
                elements,
                inspector,
            })),
        };
        Self { kind }
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        matches!(self.kind, ModifierKind::Empty)
    }

    #[inline]
    pub(crate) fn element_count(&self) -> usize {
        match &self.kind {
            ModifierKind::Empty => 0,
            ModifierKind::Packed(packed) => packed.len(),
            ModifierKind::Shared { .. } => 1,
            ModifierKind::Many(chain) => chain.elements.len(),
        }
    }

    #[inline(never)]
    fn elements_into<'a>(&'a self, scratch: &'a mut ModifierElements) -> &'a [DynModifierElement] {
        match &self.kind {
            ModifierKind::Empty => &[],
            ModifierKind::Packed(packed) => {
                packed.unpack_into(scratch);
                scratch.as_slice()
            }
            ModifierKind::Shared(shared) => {
                scratch.push(DynModifierElement::from_shared(shared.clone()));
                scratch.as_slice()
            }
            ModifierKind::Many(chain) => &chain.elements,
        }
    }

    // Calls `visit` with a contiguous slice of this modifier's elements without heap allocation.
    pub(crate) fn with_elements<R>(&self, visit: impl FnOnce(&[DynModifierElement]) -> R) -> R {
        let mut scratch = None;
        let slice: &[DynModifierElement] = match &self.kind {
            ModifierKind::Empty => &[],
            ModifierKind::Many(chain) => &chain.elements,
            _ => self.elements_into(scratch.insert(ModifierElements::new())),
        };
        visit(slice)
    }

    #[inline]
    fn has_provided_composition_locals(&self) -> bool {
        match &self.kind {
            ModifierKind::Empty | ModifierKind::Packed(_) => false,
            ModifierKind::Shared(shared) => shared.provides_composition_locals(),
            ModifierKind::Many(chain) => chain.provides_composition_locals,
        }
    }

    #[inline]
    pub(crate) fn provided_composition_locals(&self) -> Vec<ProvidedValue> {
        if !self.has_provided_composition_locals() {
            return Vec::new();
        }
        self.collect_provided_composition_locals()
    }

    #[cold]
    #[inline(never)]
    fn collect_provided_composition_locals(&self) -> Vec<ProvidedValue> {
        match &self.kind {
            ModifierKind::Empty | ModifierKind::Packed(_) => Vec::new(),
            ModifierKind::Shared(shared) => shared.provided_composition_locals(),
            ModifierKind::Many(chain) => {
                let mut provided = Vec::new();
                for element in &chain.elements {
                    provided.extend(element.provided_composition_locals());
                }
                provided
            }
        }
    }

    pub(super) fn inspector(&self) -> Option<&Rc<Vec<InspectorMetadata>>> {
        match &self.kind {
            ModifierKind::Empty | ModifierKind::Packed(_) | ModifierKind::Shared(_) => None,
            ModifierKind::Many(chain) => chain.inspector.as_ref(),
        }
    }

    pub(crate) fn iter_inspector_metadata(&self) -> ModifierInspectorIterator<'_> {
        inspector_slice_of(self.inspector()).iter()
    }

    #[cfg(test)]
    pub(crate) fn elements(&self) -> Vec<DynModifierElement> {
        self.with_elements(<[DynModifierElement]>::to_vec)
    }

    pub(crate) fn inspector_metadata(&self) -> Vec<InspectorMetadata> {
        inspector_slice_of(self.inspector()).to_vec()
    }

    pub(crate) fn from_dyn_element(element: DynModifierElement) -> Self {
        let kind = match element.into_shared() {
            Ok(shared) => ModifierKind::Shared(shared),
            Err(plain) => Self::many_from_one(plain),
        };
        Self { kind }
    }

    #[cold]
    #[inline(never)]
    fn many_from_one(element: DynModifierElement) -> ModifierKind {
        let mut elements = ModifierElements::new();
        elements.push(element);
        ModifierKind::Many(Rc::new(ManyElements {
            elements,
            inspector: None,
            provides_composition_locals: false,
        }))
    }

    #[inline]
    pub(crate) fn with_inspector_metadata(self, metadata: InspectorMetadata) -> Self {
        if !super::inspector_metadata_enabled() || metadata.is_empty() {
            return self;
        }
        self.attach_inspector_metadata(metadata)
    }

    #[cold]
    #[inline(never)]
    fn attach_inspector_metadata(self, metadata: InspectorMetadata) -> Self {
        let mut chain = match self.kind {
            ModifierKind::Empty => return self,
            kind @ (ModifierKind::Packed(_) | ModifierKind::Shared(_)) => {
                let mut chain = ManyElements::default();
                chain.push(kind);
                chain
            }
            ModifierKind::Many(shared) => {
                let mut chain = ManyElements::default();
                chain.append(&shared);
                chain
            }
        };
        let mut list = chain.inspector.as_deref().cloned().unwrap_or_default();
        list.push(metadata);
        chain.inspector = Some(Rc::new(list));
        Self {
            kind: ModifierKind::Many(Rc::new(chain)),
        }
    }
}
