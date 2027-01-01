//! Safe chunked slab storage hooks for single-node modifier chains.

use std::{any::Any, cell::RefCell, fmt, rc::Rc};

use super::ModifierNode;

/// Capability token passed to [`SlabChunk::attach_node_state`] so chunk
/// implementations can mark a matching node attached without indirect dispatch.
#[derive(Clone, Copy)]
pub struct SlabAttachToken(());

impl SlabAttachToken {
    #[inline]
    pub(crate) const fn new() -> Self {
        Self(())
    }

    /// Marks `state` attached during single-leaf slab attachment.
    #[inline]
    pub fn attach(self, state: &super::NodeState) {
        state.set_attached(true);
    }
}

/// Backing storage for modifier nodes allocated inside a fixed-size slab chunk.
pub trait SlabChunk: Any {
    /// Returns the modifier-node cell stored at `slot`.
    fn cell(&self, slot: u8) -> &RefCell<dyn ModifierNode>;

    /// Increments the reference count for `slot`.
    fn inc_ref(&self, slot: u8);

    /// Decrements the reference count for `slot`, recycling it when zero.
    fn dec_ref(&self, slot: u8);

    /// Promotes the node at `slot` into a standalone `Rc<RefCell<dyn ModifierNode>>`.
    fn promote_to_rc(&self, slot: u8) -> Rc<RefCell<dyn ModifierNode>>;

    /// Passes the node's [`NodeState`](super::NodeState) at `slot` to `visit`
    /// when its concrete type matches `node_type`, returning whether it matched.
    fn visit_node_state(
        &self,
        slot: u8,
        node_type: std::any::TypeId,
        visit: fn(&super::NodeState),
    ) -> bool {
        let borrowed = self.cell(slot).borrow();
        if borrowed.as_any().type_id() != node_type {
            return false;
        }
        visit(borrowed.node_state());
        true
    }

    /// Marks the node at `slot` attached when its concrete type matches
    /// `node_type`, returning whether it matched.
    fn attach_node_state(
        &self,
        slot: u8,
        node_type: std::any::TypeId,
        token: SlabAttachToken,
    ) -> bool {
        let borrowed = self.cell(slot).borrow();
        if borrowed.as_any().type_id() != node_type {
            return false;
        }
        token.attach(borrowed.node_state());
        true
    }
}

/// Reference-counted handle to one modifier-node slot inside a [`SlabChunk`].
#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
pub struct SlabNode {
    chunk: Rc<dyn SlabChunk>,
    slot: u8,
}

#[cfg(any(target_arch = "wasm32", target_os = "espidf"))]
enum Never {}

/// Reference-counted handle to one modifier-node slot inside a [`SlabChunk`].
///
/// Uninhabited on `wasm32` and ESP-IDF, where single-node chains keep the
/// standard `Rc` path, so small web pages and board images hold no code of
/// chunked slabs.
#[cfg(any(target_arch = "wasm32", target_os = "espidf"))]
pub struct SlabNode(Never);

const _: () = assert!(size_of::<SlabNode>() <= 24, "SlabNode stays at most 24 B");

#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
impl SlabNode {
    /// Wraps a newly allocated `(chunk, slot)` whose slot refcount is already 1.
    #[inline]
    pub fn new(chunk: Rc<dyn SlabChunk>, slot: u8) -> Self {
        Self { chunk, slot }
    }

    /// Borrows the modifier-node cell at this slot without touching refcounts.
    #[inline]
    pub fn cell(&self) -> &RefCell<dyn ModifierNode> {
        self.chunk.cell(self.slot)
    }

    /// Returns the backing chunk handle.
    #[inline]
    pub fn chunk(&self) -> &Rc<dyn SlabChunk> {
        &self.chunk
    }

    /// Returns the slot index inside the backing chunk.
    #[inline]
    pub fn slot(&self) -> u8 {
        self.slot
    }

    // Promotes the node to a standalone `Rc<RefCell<dyn ModifierNode>>`.
    #[inline]
    pub(crate) fn promote_to_rc(&self) -> Rc<RefCell<dyn ModifierNode>> {
        self.chunk.promote_to_rc(self.slot)
    }

    /// Whether `self` and `other` point to the same slab slot.
    #[inline]
    pub fn same_slot(&self, other: &Self) -> bool {
        self.slot == other.slot && Rc::ptr_eq(&self.chunk, &other.chunk)
    }
}

#[cfg(any(target_arch = "wasm32", target_os = "espidf"))]
impl SlabNode {
    /// Borrows the modifier-node cell at this slot without touching refcounts.
    #[inline]
    pub fn cell(&self) -> &RefCell<dyn ModifierNode> {
        match self.0 {}
    }

    /// Returns the backing chunk handle.
    #[inline]
    pub fn chunk(&self) -> &Rc<dyn SlabChunk> {
        match self.0 {}
    }

    /// Returns the slot index inside the backing chunk.
    #[inline]
    pub fn slot(&self) -> u8 {
        match self.0 {}
    }

    #[inline]
    pub(crate) fn promote_to_rc(&self) -> Rc<RefCell<dyn ModifierNode>> {
        match self.0 {}
    }

    /// Whether `self` and `other` point to the same slab slot.
    #[inline]
    pub fn same_slot(&self, _other: &Self) -> bool {
        match self.0 {}
    }
}

#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
impl Clone for SlabNode {
    #[inline]
    fn clone(&self) -> Self {
        self.chunk.inc_ref(self.slot);
        Self {
            chunk: Rc::clone(&self.chunk),
            slot: self.slot,
        }
    }
}

#[cfg(any(target_arch = "wasm32", target_os = "espidf"))]
impl Clone for SlabNode {
    #[inline]
    fn clone(&self) -> Self {
        match self.0 {}
    }
}

#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
impl Drop for SlabNode {
    #[inline]
    fn drop(&mut self) {
        self.chunk.dec_ref(self.slot);
    }
}

impl fmt::Debug for SlabNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
        {
            f.debug_struct("SlabNode")
                .field("slot", &self.slot)
                .finish()
        }
        #[cfg(any(target_arch = "wasm32", target_os = "espidf"))]
        {
            let _ = f;
            match self.0 {}
        }
    }
}

/// Borrowed reference to the sole modifier node in a single-node
/// [`super::ModifierNodeChain`], deferring both slab resolution and `RefCell`
/// borrowing until visited.
#[derive(Clone, Copy)]
pub enum SingleNodeRef<'a> {
    /// Reference to an `Rc`-backed node entry in the chain.
    Rc(&'a Rc<RefCell<dyn ModifierNode>>),
    /// Reference to a slab-backed node entry in the chain.
    Slab(&'a SlabNode),
}

const _: () = assert!(
    size_of::<SingleNodeRef<'_>>() <= 16,
    "SingleNodeRef stays at most 16 B"
);

impl SingleNodeRef<'_> {
    /// Borrows the modifier node for the duration of `f`.
    #[inline]
    pub fn with_node<R>(self, f: impl FnOnce(&dyn ModifierNode) -> R) -> R {
        match self {
            Self::Rc(node) => f(&*node.borrow()),
            Self::Slab(slab) => f(&*slab.cell().borrow()),
        }
    }
}

/// Borrowed reference to the sole modifier node in a chain, either standing
/// alone or preceded by plain layout modifiers.
#[derive(Clone, Copy)]
pub enum SoleChainNode<'a> {
    /// Sole entry in a single-node chain (`OneNode` or `OneSlab`).
    Single(SingleNodeRef<'a>),
    /// Sole node entry in a multi-entry chain preceded by `ordinal` plain
    /// layout modifiers.
    Placed {
        /// Shared node handle inside the chain.
        node: &'a Rc<RefCell<dyn ModifierNode>>,
        /// Preceding layout-coordinator ordinal.
        ordinal: u32,
    },
}

impl SoleChainNode<'_> {
    /// Borrows the modifier node for the duration of `f`.
    #[inline]
    pub fn with_node<R>(self, f: impl FnOnce(&dyn ModifierNode) -> R) -> R {
        match self {
            Self::Single(node) => node.with_node(f),
            Self::Placed { node, .. } => f(&*node.borrow()),
        }
    }

    /// Preceding layout-coordinator ordinal, or `None` when sole entry.
    #[inline]
    pub fn ordinal(self) -> Option<u32> {
        match self {
            Self::Single(_) => None,
            Self::Placed { ordinal, .. } => Some(ordinal),
        }
    }
}
