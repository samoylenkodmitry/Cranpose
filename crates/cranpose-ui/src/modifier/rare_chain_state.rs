//! Sparse thread-local storage for rare per-chain state on `ModifierChainHandle`.

use std::{num::NonZeroU32, rc::Rc};

use cranpose_foundation::ModifierInvalidations;

use super::{ModifierLocalsHandle, ModifierNodeSlices, SharedParentData};

pub(super) const RARE_HAS_SLICES_BIT: u32 = 1 << 31;
pub(super) const RARE_HAS_OTHER_BIT: u32 = 1 << 30;
pub(super) const RARE_SLOT_MASK: u32 = 0x3FFF_FFFF;

#[inline]
pub(super) fn rare_with_bit(raw: NonZeroU32, bit: u32) -> NonZeroU32 {
    NonZeroU32::new(raw.get() | bit).expect("tagged rare slot id is non-zero")
}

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
    spare_slice: Option<Rc<ModifierNodeSlices>>,
}

impl RareChainStates {
    pub(crate) const fn new() -> Self {
        Self {
            entries: Vec::new(),
            free: Vec::new(),
            spare_slice: None,
        }
    }

    pub(super) fn alloc(&mut self) -> NonZeroU32 {
        if let Some(slot) = self.free.pop() {
            self.entries[slot as usize] = Some(RareChainState::default());
            return NonZeroU32::new(slot + 1).expect("rare chain slot + 1 is non-zero");
        }
        let slot = u32::try_from(self.entries.len()).expect("rare chain states fit in u32");
        assert!(slot < RARE_SLOT_MASK, "rare chain slot fits in 30 bits");
        self.entries.push(Some(RareChainState::default()));
        NonZeroU32::new(slot + 1).expect("rare chain slot + 1 is non-zero")
    }

    pub(super) fn entry(&self, raw: NonZeroU32) -> Option<&RareChainState> {
        let slot = (raw.get() & RARE_SLOT_MASK) - 1;
        self.entries.get(slot as usize).and_then(Option::as_ref)
    }

    pub(super) fn entry_mut(&mut self, raw: NonZeroU32) -> Option<&mut RareChainState> {
        let slot = (raw.get() & RARE_SLOT_MASK) - 1;
        self.entries.get_mut(slot as usize).and_then(Option::as_mut)
    }

    pub(super) fn free(&mut self, raw: NonZeroU32) -> Option<RareChainState> {
        let slot = (raw.get() & RARE_SLOT_MASK) - 1;
        let removed = self.entries.get_mut(slot as usize)?.take()?;
        self.free.push(slot);
        Some(removed)
    }

    pub(super) fn clear_modifier_slices(
        &mut self,
        raw: NonZeroU32,
    ) -> (Option<Rc<ModifierNodeSlices>>, Option<RareChainState>) {
        let mut removed = None;
        let empty = self.entry_mut(raw).is_some_and(|rare| {
            removed = rare.modifier_slices.take();
            rare.is_empty()
        });
        let freed = empty.then(|| self.free(raw)).flatten();
        (removed, freed)
    }
}

#[cold]
#[inline(never)]
pub(super) fn drop_rare_slot(id: NonZeroU32) {
    let mut removed = None;
    let _: Option<()> = crate::thread_state::try_with(|state| {
        if let Ok(mut rare_states) = state.rare_chain_states.try_borrow_mut() {
            removed = rare_states.free(id);
        }
    });
    if let Some(mut rare) = removed {
        recycle_cached_slices(rare.modifier_slices.take());
        drop(rare);
    }
}

#[cold]
#[inline(never)]
fn recycle_cached_slices(slices: Option<Rc<ModifierNodeSlices>>) {
    let Some(mut rc) = slices else {
        return;
    };
    let Some(target) = Rc::get_mut(&mut rc) else {
        return;
    };
    *target = ModifierNodeSlices::default();
    let mut leftover = Some(rc);
    let _: Option<()> = crate::thread_state::try_with(|state| {
        if let Ok(mut states) = state.rare_chain_states.try_borrow_mut()
            && states.spare_slice.is_none()
        {
            states.spare_slice = leftover.take();
        }
    });
    drop(leftover);
}

#[cold]
#[inline(never)]
fn clear_cached_slices_slow(slot: &mut Option<NonZeroU32>, raw: NonZeroU32) {
    let (removed, freed) = crate::thread_state::with(|state| {
        state
            .rare_chain_states
            .borrow_mut()
            .clear_modifier_slices(raw)
    });
    if freed.is_some() {
        *slot = None;
    } else {
        *slot = NonZeroU32::new(raw.get() & !RARE_HAS_SLICES_BIT);
    }
    recycle_cached_slices(removed);
    drop(freed);
}

#[inline]
pub(super) fn clear_cached_slices(slot: &mut Option<NonZeroU32>) {
    if let Some(raw) = slot.filter(|id| (id.get() & RARE_HAS_SLICES_BIT) != 0) {
        clear_cached_slices_slow(slot, raw);
    }
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
fn cached_slices_slow(raw: NonZeroU32) -> Option<Rc<ModifierNodeSlices>> {
    crate::thread_state::with(|state| {
        state
            .rare_chain_states
            .borrow()
            .entry(raw)
            .and_then(|rare| rare.modifier_slices.clone())
    })
}

#[inline]
pub(super) fn cached_slices(slot: Option<NonZeroU32>) -> Option<Rc<ModifierNodeSlices>> {
    cached_slices_slow(slot.filter(|id| (id.get() & RARE_HAS_SLICES_BIT) != 0)?)
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(super) fn take_cached_slices(slot: Option<NonZeroU32>) -> Option<Rc<ModifierNodeSlices>> {
    let raw = slot.filter(|id| (id.get() & RARE_HAS_SLICES_BIT) != 0);
    crate::thread_state::with(|state| {
        let mut states = state.rare_chain_states.borrow_mut();
        raw.and_then(|raw| states.entry_mut(raw)?.modifier_slices.take())
            .or_else(|| states.spare_slice.take())
    })
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(super) fn set_cached_slices(slot: &mut Option<NonZeroU32>, slices: Rc<ModifierNodeSlices>) {
    let replaced = crate::thread_state::with(|state| {
        let mut states = state.rare_chain_states.borrow_mut();
        let raw = match *slot {
            Some(existing) => rare_with_bit(existing, RARE_HAS_SLICES_BIT),
            None => rare_with_bit(states.alloc(), RARE_HAS_SLICES_BIT),
        };
        *slot = Some(raw);
        states
            .entry_mut(raw)
            .expect("allocated rare chain slot exists")
            .modifier_slices
            .replace(slices)
    });
    drop(replaced);
}
