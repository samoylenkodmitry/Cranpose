// The type-erased modifier element a chain reconciles with: what it tells of
// the node it makes, and how two compare.

use std::{
    any::{Any, TypeId, type_name},
    cell::{Cell, RefCell},
    fmt,
    hash::Hasher,
    marker::PhantomData,
    rc::Rc,
};

use cranpose_core::{PackedU64, ProvidedValue, hash::default};

use super::{
    InvalidationKind, ModifierNode, ModifierNodeElement, NodeCapabilities, PlainFns, PlainValue,
    PlainWords, WeakNodeHandle,
};

/// Type-erased modifier element used by the runtime to reconcile chains.
pub trait AnyModifierElement: fmt::Debug {
    /// The type of the element itself.
    fn element_type(&self) -> TypeId;

    /// How a chain keeps the element: by a node it makes, or as a value.
    fn maker(&self) -> ElementMaker<'_>;

    /// The key that tells apart several elements of one type, or `None` when the element has none.
    fn key(&self) -> Option<u64>;

    /// The capabilities of the nodes that the element creates.
    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::default()
    }

    /// The hash of the element, computed once when the element was wrapped.
    fn hash_code(&self) -> u64;

    /// Whether `other` is an element of the same type with equal data.
    fn equals_element(&self, other: &dyn AnyModifierElement) -> bool;

    /// The name that inspector tooling shows for the element.
    fn inspector_name(&self) -> &'static str;

    /// Reports each inspector property of the element to `visitor` as a name and a value.
    fn record_inspector_properties(&self, visitor: &mut dyn FnMut(&'static str, String));

    /// Whether the node must be updated even when the new element equals the old one.
    fn requires_update(&self) -> bool;

    /// Whether updating an existing node invalidates all pipeline stages that its capabilities
    /// cover.
    fn auto_invalidates_on_update(&self) -> bool;

    /// The one pipeline stage that an update invalidates, or `None` to invalidate by capabilities.
    fn update_invalidation_kind(&self) -> Option<InvalidationKind>;

    /// Whether this element has composition locals for its content.
    fn provides_composition_locals(&self) -> bool {
        false
    }

    /// The composition locals this element hands to its content.
    fn provided_composition_locals(&self) -> Vec<ProvidedValue> {
        Vec::new()
    }

    /// Returns the element as `Any`, for downcasting to its concrete type.
    fn as_any(&self) -> &dyn Any;

    /// Whether `node` is of this element's node type and keeps an element
    /// equal to this one: always `false` for an element whose node keeps
    /// none.
    fn equals_node(&self, _node: &dyn ModifierNode) -> bool {
        false
    }

    /// Whether `words`, the value of a plain element of the type `fns`
    /// tells, hold a value equal to this element: always `false` for an
    /// element that is not plain.
    fn equals_plain(&self, _fns: &PlainFns, _words: &[u32]) -> bool {
        false
    }
}

/// How a chain keeps an element.
pub enum ElementMaker<'a> {
    /// By a node the element makes and updates.
    Node(&'a dyn NodeMaker),
    /// As words in the element's chain entry: see [`super::PlainElement`].
    Plain(&'a dyn PlainValue),
}

/// An element that makes a node and updates it.
pub trait NodeMaker {
    /// The type of node that the element creates.
    fn node_type(&self) -> TypeId;

    /// A new node for this element, in the shared cell its chain entry keeps.
    fn create_node(&self) -> Rc<RefCell<dyn ModifierNode>>;

    /// Whether `node` is of the type that this element updates.
    fn can_update_node(&self, node: &dyn ModifierNode) -> bool;

    /// Brings `node` up to date with the data of this element.
    fn update_node(&self, node: &mut dyn ModifierNode);

    /// What stands for the element beside its node when the node keeps
    /// every value of it: see [`ModifierNodeElement::FROM_NODE`].
    fn held_by_node(&self) -> Option<NodeHeld> {
        None
    }
}

/// What a chain keeps of an element whose node keeps every value of it, in
/// place of the element: its type, and how to read it from the node. One
/// word, so an entry keeps it where it keeps an element.
#[derive(Clone, Copy)]
pub struct NodeHeld(&'static HeldFns);

impl fmt::Debug for NodeHeld {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeHeld").finish_non_exhaustive()
    }
}

impl NodeHeld {
    pub(crate) const fn of<E: ModifierNodeElement>() -> Option<Self> {
        if E::FROM_NODE.is_some() {
            Some(Self(&HeldBy::<E>::FNS))
        } else {
            None
        }
    }

    pub(crate) fn element_type(self) -> TypeId {
        (self.0.element_type)()
    }

    #[inline]
    pub(crate) fn node_type(self) -> TypeId {
        (self.0.node_type)()
    }

    // The hash of the element `node` holds, as the element itself hashes.
    pub(crate) fn hash_code(self, node: &dyn ModifierNode) -> u64 {
        (self.0.hash_code)(node)
    }

    // The element `node` holds, made again.
    pub(crate) fn element(self, node: &dyn ModifierNode) -> DynModifierElement {
        (self.0.element)(node)
    }
}

struct HeldFns {
    element_type: fn() -> TypeId,
    node_type: fn() -> TypeId,
    hash_code: fn(&dyn ModifierNode) -> u64,
    element: fn(&dyn ModifierNode) -> DynModifierElement,
}

struct HeldBy<E>(PhantomData<fn() -> E>);

impl<E: ModifierNodeElement> HeldBy<E> {
    const FNS: HeldFns = HeldFns {
        element_type: TypeId::of::<E>,
        node_type: TypeId::of::<E::Node>,
        hash_code: Self::hash_code,
        element: Self::element,
    };

    // The element `node` holds. A chain keeps a `NodeHeld` only beside a
    // node of the element's node type.
    fn of(node: &dyn ModifierNode) -> E {
        let from_node = E::FROM_NODE.expect("a node-held element makes itself from its node");
        from_node(
            node.as_any()
                .downcast_ref::<E::Node>()
                .expect("a node-held element's node is of its node type"),
        )
    }

    fn hash_code(node: &dyn ModifierNode) -> u64 {
        let mut hasher = default::new();
        Self::of(node).hash(&mut hasher);
        hasher.finish()
    }

    fn element(node: &dyn ModifierNode) -> DynModifierElement {
        modifier_element(Self::of(node))
    }
}

pub(crate) struct TypedModifierElement<E: ModifierNodeElement> {
    element: E,
    // The element's hash, worked out the first time a chain rebuilding
    // asks for it: most elements are built for a recomposition and only
    // compared with the last ones.
    hash: Cell<Option<PackedU64>>,
    provides_locals: bool,
}

impl<E: ModifierNodeElement> TypedModifierElement<E> {
    pub(crate) fn new(element: E) -> Self {
        let provides_locals = !element.provided_composition_locals().is_empty();
        Self {
            element,
            hash: Cell::new(None),
            provides_locals,
        }
    }

    pub(crate) fn into_inner(self) -> E {
        self.element
    }
}

impl<E> fmt::Debug for TypedModifierElement<E>
where
    E: ModifierNodeElement,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TypedModifierElement")
            .field("type", &type_name::<E>())
            .finish()
    }
}

impl<E> NodeMaker for TypedModifierElement<E>
where
    E: ModifierNodeElement,
{
    fn node_type(&self) -> TypeId {
        TypeId::of::<E::Node>()
    }

    fn create_node(&self) -> Rc<RefCell<dyn ModifierNode>> {
        if E::NEEDS_SELF_HANDLE {
            let node: Rc<RefCell<E::Node>> = Rc::new_cyclic(|weak| {
                let handle = WeakNodeHandle::from_weak(std::rc::Weak::clone(weak));
                RefCell::new(self.element.create_with_handle(&handle))
            });
            node
        } else {
            Rc::new(RefCell::new(self.element.create()))
        }
    }

    fn can_update_node(&self, node: &dyn ModifierNode) -> bool {
        node.as_any().is::<E::Node>()
    }

    fn update_node(&self, node: &mut dyn ModifierNode) {
        if let Some(typed) = node.as_any_mut().downcast_mut::<E::Node>() {
            self.element.update(typed);
        }
    }

    fn held_by_node(&self) -> Option<NodeHeld> {
        E::FROM_NODE.map(|_| NodeHeld(&HeldBy::<E>::FNS))
    }
}

impl<E> AnyModifierElement for TypedModifierElement<E>
where
    E: ModifierNodeElement,
{
    fn element_type(&self) -> TypeId {
        TypeId::of::<E>()
    }

    fn maker(&self) -> ElementMaker<'_> {
        ElementMaker::Node(self)
    }

    fn key(&self) -> Option<u64> {
        self.element.key()
    }

    fn capabilities(&self) -> NodeCapabilities {
        self.element.capabilities()
    }

    fn provides_composition_locals(&self) -> bool {
        self.provides_locals
    }

    fn provided_composition_locals(&self) -> Vec<ProvidedValue> {
        self.element.provided_composition_locals()
    }

    fn hash_code(&self) -> u64 {
        if let Some(hash) = self.hash.get() {
            return hash.get();
        }
        let mut hasher = default::new();
        self.element.hash(&mut hasher);
        let hash = hasher.finish();
        self.hash.set(Some(PackedU64::new(hash)));
        hash
    }

    fn equals_element(&self, other: &dyn AnyModifierElement) -> bool {
        other
            .as_any()
            .downcast_ref::<Self>()
            .is_some_and(|typed| typed.element == self.element)
    }

    fn inspector_name(&self) -> &'static str {
        self.element.inspector_name()
    }

    fn record_inspector_properties(&self, visitor: &mut dyn FnMut(&'static str, String)) {
        self.element.inspector_properties(visitor);
    }

    fn requires_update(&self) -> bool {
        self.element.always_update()
    }

    fn auto_invalidates_on_update(&self) -> bool {
        self.element.auto_invalidate_on_update()
    }

    fn update_invalidation_kind(&self) -> Option<InvalidationKind> {
        self.element.update_invalidation_kind()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn equals_node(&self, node: &dyn ModifierNode) -> bool {
        node.as_any()
            .downcast_ref::<E::Node>()
            .is_some_and(|node| self.element.equals_node(node))
    }
}

/// Convenience helper for callers to construct a type-erased modifier
/// element without having to mention the internal wrapper type.
pub fn modifier_element<E: ModifierNodeElement>(element: E) -> DynModifierElement {
    let element = TypedModifierElement::new(element);
    let provides_locals = element.provides_locals;
    DynModifierElement(Repr::Shared(SharedModifierElement {
        element: Rc::new(element),
        provides_locals,
    }))
}

/// A shared, reference-counted modifier element that caches whether it
/// provides composition locals.
#[derive(Clone)]
pub struct SharedModifierElement {
    element: Rc<dyn AnyModifierElement>,
    provides_locals: bool,
}

impl SharedModifierElement {
    /// Whether this element has composition locals for its content.
    #[inline]
    pub fn provides_composition_locals(&self) -> bool {
        self.provides_locals
    }

    /// Whether `other` refers to the same shared element allocation.
    #[inline]
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.element, &other.element)
    }

    pub(crate) fn element(&self) -> &Rc<dyn AnyModifierElement> {
        &self.element
    }
}

impl std::ops::Deref for SharedModifierElement {
    type Target = dyn AnyModifierElement;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &*self.element
    }
}

/// A type-erased modifier element, as a modifier holds it: a plain
/// element's value in place, or a shared element that makes a node. A plain
/// element takes no allocation of its own.
#[derive(Clone)]
pub struct DynModifierElement(Repr);

// What a `DynModifierElement` holds. A shared element keeps beside it
// whether it has composition locals, in bytes the plain value's room leaves,
// so a modifier of one element tells without a call.
#[derive(Clone)]
pub(crate) enum Repr {
    Plain(PlainWords),
    Shared(SharedModifierElement),
}

impl DynModifierElement {
    pub(crate) fn plain(words: PlainWords) -> Self {
        Self(Repr::Plain(words))
    }

    pub(crate) fn of_shared(element: Rc<dyn AnyModifierElement>) -> Self {
        let provides_locals = element.provides_composition_locals();
        Self(Repr::Shared(SharedModifierElement {
            element,
            provides_locals,
        }))
    }

    /// Reconstructs a type-erased element from a [`SharedModifierElement`].
    #[inline]
    pub fn from_shared(shared: SharedModifierElement) -> Self {
        Self(Repr::Shared(shared))
    }

    /// Unwraps a shared element, or returns `Err(self)` for a plain element.
    #[inline]
    pub fn into_shared(self) -> Result<SharedModifierElement, Self> {
        match self.0 {
            Repr::Shared(shared) => Ok(shared),
            Repr::Plain(_) => Err(self),
        }
    }

    pub(crate) fn repr(&self) -> &Repr {
        &self.0
    }

    // The shared element, or `None` for a plain one, which is a value.
    pub(crate) fn shared(&self) -> Option<&Rc<dyn AnyModifierElement>> {
        match &self.0 {
            Repr::Plain(_) => None,
            Repr::Shared(shared) => Some(shared.element()),
        }
    }

    // The element as a shared one, which a plain value becomes by a copy in
    // an allocation of its own.
    pub(crate) fn to_shared(&self) -> Rc<dyn AnyModifierElement> {
        match &self.0 {
            Repr::Plain(words) => Rc::new(*words),
            Repr::Shared(shared) => Rc::clone(shared.element()),
        }
    }

    /// Whether this element has composition locals for its content. A plain
    /// element has none, which this tells without a call.
    #[inline]
    pub fn provides_composition_locals(&self) -> bool {
        match &self.0 {
            Repr::Plain(_) => false,
            Repr::Shared(shared) => shared.provides_composition_locals(),
        }
    }

    /// Whether `other` is this element itself, not only an equal one: two
    /// plain elements are values, which are never one element.
    pub fn is(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Repr::Shared(a), Repr::Shared(b)) => a.ptr_eq(b),
            _ => false,
        }
    }
}

impl std::ops::Deref for DynModifierElement {
    type Target = dyn AnyModifierElement;

    #[inline]
    fn deref(&self) -> &Self::Target {
        match &self.0 {
            Repr::Plain(words) => words,
            Repr::Shared(shared) => &**shared,
        }
    }
}

impl fmt::Debug for DynModifierElement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}
