// Runtime state tracked for every modifier node: its capability flags and
// attachment bit packed into a single 4-byte `Cell<u32>`.

use std::{cell::Cell, fmt};

use super::NodeCapabilities;

const NODE_STATE_ATTACHED_BIT: u32 = 1 << 31;

const _: () = assert!(
    (NodeCapabilities::ALL_KNOWN_BITS & NODE_STATE_ATTACHED_BIT) == 0,
    "NodeCapabilities must not collide with NodeState attached bit"
);

/// Runtime state tracked for every [`crate::ModifierNode`].
///
/// This type is part of the internal node system API and should not be directly
/// constructed or manipulated by external code. Modifier nodes automatically receive
/// and manage their NodeState through the modifier chain infrastructure.
pub struct NodeState {
    bits: Cell<u32>,
}

const _: () = assert!(size_of::<NodeState>() == 4, "NodeState stays 4 B");

impl fmt::Debug for NodeState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeState")
            .field("capabilities", &self.capabilities())
            .field("attached", &self.is_attached())
            .finish()
    }
}

impl Default for NodeState {
    fn default() -> Self {
        Self::new()
    }
}

impl NodeState {
    /// Creates the state of a node that is not attached to a chain yet and has no capabilities.
    pub const fn new() -> Self {
        Self { bits: Cell::new(0) }
    }

    /// Records the capabilities of the node that owns this state. The chain calls it when it adds
    /// or updates the node.
    pub fn set_capabilities(&self, capabilities: NodeCapabilities) {
        let attached = self.bits.get() & NODE_STATE_ATTACHED_BIT;
        self.bits
            .set(attached | (capabilities.bits() & !NODE_STATE_ATTACHED_BIT));
    }

    /// The capabilities of the node that owns this state.
    #[inline]
    pub fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::from_raw(self.bits.get() & !NODE_STATE_ATTACHED_BIT)
    }

    // The chain marks a node attached before `on_attach` and detached after `on_detach`.
    pub(crate) fn set_attached(&self, attached: bool) {
        let caps = self.bits.get() & !NODE_STATE_ATTACHED_BIT;
        self.bits.set(if attached {
            caps | NODE_STATE_ATTACHED_BIT
        } else {
            caps
        });
    }

    /// Whether the node is attached to a chain. It is true after `on_attach` ran and before
    /// `on_detach` runs.
    #[inline]
    pub fn is_attached(&self) -> bool {
        (self.bits.get() & NODE_STATE_ATTACHED_BIT) != 0
    }
}
