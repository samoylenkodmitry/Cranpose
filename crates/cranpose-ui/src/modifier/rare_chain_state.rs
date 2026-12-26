//! Sparse thread-local storage for rare per-chain state on `ModifierChainHandle`.

use std::num::NonZeroU32;

use cranpose_foundation::ModifierInvalidations;

use super::{ModifierLocalsHandle, SharedParentData, chain::ChainLog};

#[derive(Default)]
pub(super) struct RareChainState {
    pub(super) pending_invalidations: ModifierInvalidations,
    pub(super) modifier_locals: Option<ModifierLocalsHandle>,
    pub(super) parent_data: SharedParentData,
    pub(super) debug_log: Option<ChainLog>,
}

pub(crate) struct RareChainStates {
    entries: Vec<Option<RareChainState>>,
    free: Vec<u32>,
}

impl RareChainStates {
    pub(crate) const fn new() -> Self {
        Self {
            entries: Vec::new(),
            free: Vec::new(),
        }
    }

    pub(super) fn alloc(&mut self) -> NonZeroU32 {
        if let Some(slot) = self.free.pop() {
            self.entries[slot as usize] = Some(RareChainState::default());
            return NonZeroU32::new(slot + 1).expect("rare chain slot + 1 is non-zero");
        }
        let slot = u32::try_from(self.entries.len()).expect("rare chain states fit in u32");
        self.entries.push(Some(RareChainState::default()));
        NonZeroU32::new(slot + 1).expect("rare chain slot + 1 is non-zero")
    }

    pub(super) fn entry(&self, id: NonZeroU32) -> Option<&RareChainState> {
        self.entries
            .get((id.get() - 1) as usize)
            .and_then(Option::as_ref)
    }

    pub(super) fn entry_mut(&mut self, id: NonZeroU32) -> Option<&mut RareChainState> {
        self.entries
            .get_mut((id.get() - 1) as usize)
            .and_then(Option::as_mut)
    }

    pub(super) fn free(&mut self, id: NonZeroU32) {
        let slot = id.get() - 1;
        if let Some(entry) = self.entries.get_mut(slot as usize)
            && entry.take().is_some()
        {
            self.free.push(slot);
        }
    }
}
