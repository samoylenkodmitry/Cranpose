use cranpose_core::NodeId;
use cranpose_foundation::PointerId;

use super::AppContext;

/// How a node claims an active pointer press from other gesture targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub enum PointerClaimKind {
    /// Cancels every target in the hit path, including other handlers on the
    /// claiming node, as a long press does so a sibling clickable cannot click.
    CancelAll,
    /// Cancels and exits every other target in the hit path while leaving the
    /// claiming node active, as a scroller or draggable does past touch slop.
    KeepClaimant,
}

/// A pending claim of an active pointer press by one node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub struct PointerClaim {
    /// The layout node taking ownership of the press.
    pub node: NodeId,
    /// The pointer whose active press is being claimed.
    pub pointer: PointerId,
    /// Whether the claiming node itself is also cancelled.
    pub kind: PointerClaimKind,
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl AppContext {
    // Gives the rest of the press that `pointer` holds to `node` alone,
    // cancelling every target including other handlers on `node`. Returns
    // false, and claims nothing, while an earlier claim is still to be applied.
    pub(crate) fn claim_pointer(&self, node: NodeId, pointer: PointerId) -> bool {
        if self.pointer_claim.get().is_some() {
            return false;
        }
        self.pointer_claim.set(Some(PointerClaim {
            node,
            pointer,
            kind: PointerClaimKind::CancelAll,
        }));
        true
    }

    // Gives the rest of the press that `pointer` holds to `node` alone,
    // cancelling and exiting other targets while keeping `node` active.
    pub(crate) fn claim_pointer_keeping_owner(&self, node: NodeId, pointer: PointerId) {
        self.pointer_claim.set(Some(PointerClaim {
            node,
            pointer,
            kind: PointerClaimKind::KeepClaimant,
        }));
    }

    /// Takes the pointer claim made since the last call.
    #[doc(hidden)]
    pub fn take_pointer_claim(&self) -> Option<PointerClaim> {
        self.pointer_claim.take()
    }
}
