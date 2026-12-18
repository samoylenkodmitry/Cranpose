//! Sparse thread-local storage for rare per-chain state on `ModifierChainHandle`.

use cranpose_foundation::ModifierInvalidations;

use super::{ModifierLocalsHandle, SharedParentData};

#[derive(Default)]
pub(crate) struct RareChainState {
    pub(super) pending_invalidations: ModifierInvalidations,
    pub(super) modifier_locals: Option<ModifierLocalsHandle>,
    pub(super) parent_data: SharedParentData,
    pub(super) debug_logging: bool,
}
