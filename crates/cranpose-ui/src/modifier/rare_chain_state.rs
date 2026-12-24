//! Sparse thread-local storage for rare per-chain state on `ModifierChainHandle`.

use std::{num::NonZeroU32, rc::Rc};

use cranpose_foundation::ModifierInvalidations;

use super::{ModifierLocalsHandle, ModifierNodeSlices, SharedParentData};

#[derive(Default)]
pub(super) struct RareChainState {
    pub(super) pending_invalidations: ModifierInvalidations,
    pub(super) modifier_locals: Option<ModifierLocalsHandle>,
    pub(super) parent_data: SharedParentData,
    pub(super) modifier_slices: Option<Rc<ModifierNodeSlices>>,
    pub(super) debug_logging: bool,
}

impl RareChainState {
    pub(super) fn is_empty(&self) -> bool {
        self.pending_invalidations.is_empty()
            && self.modifier_locals.is_none()
            && !self.parent_data.is_some()
            && self.modifier_slices.is_none()
            && !self.debug_logging
    }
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

    pub(super) fn free(&mut self, id: NonZeroU32) -> Option<RareChainState> {
        let slot = id.get() - 1;
        let removed = self.entries.get_mut(slot as usize)?.take()?;
        self.free.push(slot);
        Some(removed)
    }

    pub(super) fn clear_modifier_slices(
        &mut self,
        id: NonZeroU32,
    ) -> (Option<Rc<ModifierNodeSlices>>, Option<RareChainState>) {
        let mut removed = None;
        let empty = self.entry_mut(id).is_some_and(|rare| {
            removed = rare.modifier_slices.take();
            rare.is_empty()
        });
        let freed = empty.then(|| self.free(id)).flatten();
        (removed, freed)
    }
}

#[cold]
#[inline(never)]
pub(super) fn clear_cached_slices(slot: &mut Option<NonZeroU32>, id: NonZeroU32) {
    let (removed, freed) = crate::thread_state::with(|state| {
        state
            .rare_chain_states
            .borrow_mut()
            .clear_modifier_slices(id)
    });
    if freed.is_some() {
        *slot = None;
    }
    drop((removed, freed));
}
