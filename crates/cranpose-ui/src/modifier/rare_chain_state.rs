//! Sparse thread-local storage for rare per-chain state on `ModifierChainHandle`.

use std::{num::NonZeroU32, sync::OnceLock};

use cranpose_foundation::{ModifierInvalidations, ModifierNodeChain};

use super::{
    ModifierLocalAncestorResolver, ModifierLocalsHandle, SharedParentData, chain::ChainLog,
};

pub(super) type SyncModifierLocalsFn = fn(
    &mut Option<NonZeroU32>,
    &ModifierNodeChain,
    &mut ModifierLocalAncestorResolver<'_>,
) -> ModifierInvalidations;

// Populated once a modifier local provider, consumer or manager is constructed,
// keeping `ModifierLocalManager::sync` out of binaries that construct none.
static SYNC_MODIFIER_LOCALS: OnceLock<SyncModifierLocalsFn> = OnceLock::new();

pub(super) fn register_sync_modifier_locals(sync: SyncModifierLocalsFn) {
    if SYNC_MODIFIER_LOCALS.get().is_none() {
        SYNC_MODIFIER_LOCALS.get_or_init(|| sync);
    }
}

#[inline]
pub(super) fn sync_modifier_locals_fn() -> Option<SyncModifierLocalsFn> {
    SYNC_MODIFIER_LOCALS.get().copied()
}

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

#[derive(Clone, Copy)]
pub(super) enum RareRead {
    DebugLog,
    ParentData,
    ModifierLocals,
    HasDebugLog,
    HasPendingInvalidations,
    HasModifierLocals,
}

pub(super) enum RareValue {
    Bool(bool),
    DebugLog(Option<ChainLog>),
    ParentData(SharedParentData),
    ModifierLocals(Option<ModifierLocalsHandle>),
}

pub(super) enum RareWrite {
    PendingInvalidations(ModifierInvalidations),
    ParentData(cranpose_ui_layout::ParentData),
    ClearParentData,
    DebugLog(Option<ChainLog>),
}

#[cfg_attr(not(target_arch = "wasm32"), cold, inline(never))]
pub(super) fn drop_rare_slot(id: NonZeroU32) {
    let _: Option<()> = crate::thread_state::try_with(|state| {
        if let Ok(mut rare_states) = state.rare_chain_states.try_borrow_mut() {
            rare_states.free(id);
        }
    });
}

#[cold]
#[inline(never)]
pub(super) fn read_rare(id: NonZeroU32, query: RareRead) -> RareValue {
    crate::thread_state::with(|state| {
        let states = state.rare_chain_states.borrow();
        let entry = states.entry(id);
        match query {
            RareRead::HasDebugLog => RareValue::Bool(entry.is_some_and(|r| r.debug_log.is_some())),
            RareRead::HasPendingInvalidations => {
                RareValue::Bool(entry.is_some_and(|r| !r.pending_invalidations.is_empty()))
            }
            RareRead::HasModifierLocals => {
                RareValue::Bool(entry.is_some_and(|r| r.modifier_locals.is_some()))
            }
            RareRead::DebugLog => RareValue::DebugLog(entry.and_then(|r| r.debug_log)),
            RareRead::ParentData => RareValue::ParentData(
                entry.map_or_else(SharedParentData::default, |r| r.parent_data.clone()),
            ),
            RareRead::ModifierLocals => {
                RareValue::ModifierLocals(entry.and_then(|r| r.modifier_locals.clone()))
            }
        }
    })
}

#[cold]
#[inline(never)]
pub(super) fn write_rare(slot: &mut Option<NonZeroU32>, write: RareWrite) {
    crate::thread_state::with(|state| {
        let mut states = state.rare_chain_states.borrow_mut();
        let clear = matches!(
            write,
            RareWrite::ClearParentData | RareWrite::DebugLog(None)
        );
        let Some(id) = (if clear {
            *slot
        } else {
            Some(*slot.get_or_insert_with(|| states.alloc()))
        }) else {
            return;
        };
        let Some((Some(rare), earlier)) = states
            .entries
            .get_mut(..id.get() as usize)
            .and_then(<[_]>::split_last_mut)
        else {
            return;
        };
        match write {
            RareWrite::PendingInvalidations(inv) => rare.pending_invalidations = inv,
            RareWrite::ParentData(data) => {
                let previous = earlier
                    .last()
                    .and_then(Option::as_ref)
                    .map(|entry| &entry.parent_data);
                rare.parent_data.set(data, previous);
            }
            RareWrite::ClearParentData => rare.parent_data = SharedParentData::default(),
            RareWrite::DebugLog(log) => rare.debug_log = log,
        }
    });
}

#[cold]
#[inline(never)]
pub(super) fn take_pending_invalidations(id: NonZeroU32) -> ModifierInvalidations {
    crate::thread_state::with(|state| {
        let mut states = state.rare_chain_states.borrow_mut();
        states
            .entry_mut(id)
            .map_or_else(ModifierInvalidations::default, |rare| {
                std::mem::take(&mut rare.pending_invalidations)
            })
    })
}

#[cold]
#[inline(never)]
pub(super) fn get_or_init_modifier_locals(slot: &mut Option<NonZeroU32>) -> ModifierLocalsHandle {
    crate::thread_state::with(|state| {
        let mut states = state.rare_chain_states.borrow_mut();
        let id = *slot.get_or_insert_with(|| states.alloc());
        let rare = states
            .entry_mut(id)
            .expect("allocated rare chain slot exists");
        std::rc::Rc::clone(
            rare.modifier_locals
                .get_or_insert_with(ModifierLocalsHandle::default),
        )
    })
}
