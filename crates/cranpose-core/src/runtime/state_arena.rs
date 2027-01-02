use std::{
    any::Any,
    cell::RefCell,
    num::NonZeroU32,
    rc::{Rc, Weak},
};

use super::{RuntimeHandle, StateHandleLease};
#[cfg(test)]
use crate::state::{MutationPolicy, NeverEqual};
use crate::{
    MutableStateInner, RecomposeScope, ScopeId,
    collections::map::HashMap,
    snapshot_v2::{self, WriteStamp},
};

pub(super) struct TypedStateCell<T: Clone + 'static> {
    inner: MutableStateInner<T>,
}

impl<T: Clone + 'static> TypedStateCell<T> {
    pub(super) fn new(inner: MutableStateInner<T>) -> Self {
        Self { inner }
    }
}

pub(super) trait ScopeWatchCell {
    fn unregister_scope(&self, scope_id: ScopeId);
    fn forget_scope(&self, scope_id: ScopeId);
    fn invalidate_watchers(&self);
}

impl<T: Clone + 'static> ScopeWatchCell for TypedStateCell<T> {
    fn unregister_scope(&self, scope_id: ScopeId) {
        self.inner.unregister_scope(scope_id);
    }

    fn forget_scope(&self, scope_id: ScopeId) {
        self.inner.forget_scope(scope_id);
    }

    fn invalidate_watchers(&self) {
        self.inner.invalidate_watchers();
    }
}

struct StateArenaSlot {
    generation: NonZeroU32,
    cell: Option<Rc<dyn Any>>,
    watcher_cell: Option<Rc<dyn ScopeWatchCell>>,
    lease: Option<Weak<StateHandleLease>>,
}

#[derive(Default)]
struct StateArenaInner {
    cells: Vec<StateArenaSlot>,
    free: Vec<u32>,
    /// The derived states among the cells, by slot.
    derived: HashMap<u32, Derived>,
}

struct Derived {
    owner: DerivedOwner,
    // The last unapplied write that the value takes into account.
    seen: Option<WriteStamp>,
}

/// Who keeps the derivation of a derived state.
pub(crate) enum DerivedOwner {
    /// The slot of the composition that derives it.
    Slot(Weak<dyn DerivedRefresh>),
    /// The state itself, which releases it.
    State(Rc<dyn DerivedRefresh>),
}

/// A derived state that brings its value up to date before a read.
pub(crate) trait DerivedRefresh {
    /// Derives the value again when a state it read changed since the
    /// recomposition that last derived it.
    fn refresh(&self);

    /// Derives the value from what the current snapshot alone shows.
    fn derive_apart(&self);
}

/// Sizes of a runtime's state arena, for leak and memory checks. A `_len` field counts entries and
/// a `_cap` field the capacity reserved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StateArenaDebugStats {
    /// State cells, both in use and free.
    pub cells_len: usize,
    /// Capacity reserved for the state cells.
    pub cells_cap: usize,
    /// State cells free for reuse.
    pub free_len: usize,
    /// Capacity reserved for the free list.
    pub free_cap: usize,
}

#[derive(Default)]
pub(crate) struct StateArena {
    inner: RefCell<StateArenaInner>,
    // The list a state with many readers copies them into while it
    // invalidates them, kept from one state to the next.
    spare_readers: RefCell<Vec<RecomposeScope>>,
}

impl StateArena {
    // The spare list of readers, empty, for a state to copy its readers to.
    pub(crate) fn take_reader_list(&self) -> Vec<RecomposeScope> {
        std::mem::take(&mut *self.spare_readers.borrow_mut())
    }

    // Keeps the storage of `readers` for the next state, the larger of two.
    pub(crate) fn recycle_reader_list(&self, mut readers: Vec<RecomposeScope>) {
        // Cleared before the borrow: dropping a scope may run any code.
        readers.clear();
        let mut spare = self.spare_readers.borrow_mut();
        if spare.capacity() < readers.capacity() {
            *spare = readers;
        }
    }

    #[cfg(test)]
    pub(crate) fn alloc<T: Clone + 'static>(&self, value: T, runtime: RuntimeHandle) -> StateId {
        self.alloc_with_policy(value, runtime, Rc::new(NeverEqual))
    }

    // A free cell's id, for a new value to take.
    #[inline(never)]
    pub(super) fn claim_slot(&self) -> StateId {
        let mut inner = self.inner.borrow_mut();
        loop {
            let Some(slot) = inner.free.pop() else {
                let slot = inner.cells.len() as u32;
                inner.cells.push(StateArenaSlot {
                    generation: NonZeroU32::MIN,
                    cell: None,
                    watcher_cell: None,
                    lease: None,
                });
                return StateId::new(slot, NonZeroU32::MIN);
            };

            let Some(entry) = inner.cells.get_mut(slot as usize) else {
                continue;
            };
            if entry.cell.is_some() {
                continue;
            }

            entry.watcher_cell = None;
            entry.lease = None;
            entry.generation = entry.generation.checked_add(1).unwrap_or(NonZeroU32::MIN);
            return StateId::new(slot, entry.generation);
        }
    }

    #[inline(never)]
    pub(super) fn store_cell_and_lease(
        &self,
        id: StateId,
        cell: Rc<dyn Any>,
        watcher_cell: Option<Rc<dyn ScopeWatchCell>>,
        lease: Option<&Rc<StateHandleLease>>,
    ) {
        let mut arena = self.inner.borrow_mut();
        let slot_entry = &mut arena.cells[id.slot_index()];
        slot_entry.cell = Some(cell);
        slot_entry.watcher_cell = watcher_cell;
        if let Some(lease) = lease {
            slot_entry.lease = Some(Rc::downgrade(lease));
        }
    }

    #[cfg(test)]
    pub(crate) fn alloc_with_policy<T: Clone + 'static>(
        &self,
        value: T,
        runtime: RuntimeHandle,
        policy: Rc<dyn MutationPolicy<T>>,
    ) -> StateId {
        let id = self.claim_slot();
        let inner = MutableStateInner::new_with_policy(value, runtime, policy);
        inner.install_snapshot_observer(id);
        let typed_cell = Rc::new(TypedStateCell { inner });
        let cell: Rc<dyn Any> = Rc::<TypedStateCell<T>>::clone(&typed_cell);
        let watcher_cell: Rc<dyn ScopeWatchCell> = typed_cell;
        self.store_cell_and_lease(id, cell, Some(watcher_cell), None);
        id
    }

    // The plain value stored for `id`, while it lives.
    pub(crate) fn plain<T: 'static>(&self, id: StateId) -> Option<Rc<T>> {
        Rc::downcast::<T>(self.get_cell_opt(id)?).ok()
    }

    fn get_cell_opt(&self, id: StateId) -> Option<Rc<dyn Any>> {
        self.inner
            .borrow()
            .cells
            .get(id.slot_index())
            .filter(|cell| cell.generation == id.generation)
            .and_then(|cell| cell.cell.as_ref())
            .cloned()
    }

    fn get_typed<T: Clone + 'static>(&self, id: StateId) -> Rc<TypedStateCell<T>> {
        let Some(cell) = self.get_cell_opt(id) else {
            state_cell_missing(id, std::any::type_name::<T>());
        };
        Rc::downcast::<TypedStateCell<T>>(cell)
            .unwrap_or_else(|_| state_cell_type_mismatch(id, std::any::type_name::<T>()))
    }

    fn get_typed_opt<T: Clone + 'static>(&self, id: StateId) -> Option<Rc<TypedStateCell<T>>> {
        Rc::downcast::<TypedStateCell<T>>(self.get_cell_opt(id)?).ok()
    }

    pub(crate) fn with_typed<T: Clone + 'static, R>(
        &self,
        id: StateId,
        f: impl FnOnce(&MutableStateInner<T>) -> R,
    ) -> R {
        let cell = self.get_typed::<T>(id);
        f(&cell.inner)
    }

    pub(crate) fn with_typed_opt<T: Clone + 'static, R>(
        &self,
        id: StateId,
        f: impl FnOnce(&MutableStateInner<T>) -> R,
    ) -> Option<R> {
        let cell = self.get_typed_opt::<T>(id)?;
        Some(f(&cell.inner))
    }

    pub(crate) fn release(&self, id: StateId) {
        // Both drop after the borrow: what they hold can release other states.
        let released = {
            let mut inner = self.inner.borrow_mut();
            let Some(slot) = inner.cells.get_mut(id.slot_index()) else {
                return;
            };
            if slot.generation != id.generation {
                return;
            }
            slot.lease = None;
            slot.watcher_cell = None;
            let cell = slot.cell.take();
            let mut derivation = None;
            if cell.is_some() {
                inner.free.push(id.slot());
                if !inner.derived.is_empty() {
                    derivation = inner.derived.remove(&id.slot());
                }
            }
            (derivation, cell)
        };
        drop(released);
    }

    /// Makes the derivation of `owner` what brings the derived state `id` up
    /// to date before each read, until the state is released.
    pub(crate) fn register_derived(&self, id: StateId, owner: DerivedOwner) {
        let derived = Derived { owner, seen: None };
        self.inner.borrow_mut().derived.insert(id.slot(), derived);
    }

    /// Brings the derived state `id` up to date before a read; see
    /// [`DerivedRefresh`].
    #[cold]
    pub(crate) fn refresh_derived(&self, id: StateId) {
        let unapplied = snapshot_v2::unapplied_write();
        let refresh = self.with_derived(id, |derived| {
            if unapplied.is_some() && std::mem::replace(&mut derived.seen, unapplied) == unapplied {
                return None;
            }
            match &derived.owner {
                DerivedOwner::Slot(refresh) => refresh.upgrade(),
                DerivedOwner::State(refresh) => Some(Rc::clone(refresh)),
            }
        });
        let Some(refresh) = refresh.flatten() else {
            return;
        };
        if unapplied.is_none() {
            refresh.refresh();
            return;
        }
        refresh.derive_apart();
        // A new value is a write too.
        let unapplied = snapshot_v2::unapplied_write();
        self.with_derived(id, |derived| derived.seen = unapplied);
    }

    fn with_derived<R>(&self, id: StateId, f: impl FnOnce(&mut Derived) -> R) -> Option<R> {
        let StateArenaInner { cells, derived, .. } = &mut *self.inner.borrow_mut();
        cells
            .get(id.slot_index())
            .filter(|cell| cell.generation == id.generation)
            .and_then(|_| derived.get_mut(&id.slot()))
            .map(f)
    }

    pub(crate) fn stats(&self) -> (usize, usize) {
        let inner = self.inner.borrow();
        (inner.cells.len(), inner.free.len())
    }

    pub(crate) fn debug_stats(&self) -> StateArenaDebugStats {
        let inner = self.inner.borrow();
        StateArenaDebugStats {
            cells_len: inner.cells.len(),
            cells_cap: inner.cells.capacity(),
            free_len: inner.free.len(),
            free_cap: inner.free.capacity(),
        }
    }

    pub(crate) fn unregister_scope(&self, id: StateId, scope_id: ScopeId) {
        if let Some(watcher_cell) = self.watcher_cell(id) {
            watcher_cell.unregister_scope(scope_id);
        }
    }

    /// Stops the state `id` from recomposing the live scope `scope_id`.
    pub(crate) fn forget_scope(&self, id: StateId, scope_id: ScopeId) {
        if let Some(watcher_cell) = self.watcher_cell(id) {
            watcher_cell.forget_scope(scope_id);
        }
    }

    // Invalidates the scopes that read the state `id`, while it lives.
    pub(crate) fn invalidate_watchers(&self, id: StateId) {
        if let Some(watcher_cell) = self.watcher_cell(id) {
            watcher_cell.invalidate_watchers();
        }
    }

    fn watcher_cell(&self, id: StateId) -> Option<Rc<dyn ScopeWatchCell>> {
        let inner = self.inner.borrow();
        inner
            .cells
            .get(id.slot_index())
            .filter(|slot| slot.generation == id.generation)
            .and_then(|slot| slot.watcher_cell.as_ref())
            .cloned()
    }

    #[cfg(test)]
    pub(crate) fn register_lease(&self, id: StateId, lease: &Rc<StateHandleLease>) {
        let mut inner = self.inner.borrow_mut();
        let Some(slot) = inner.cells.get_mut(id.slot_index()) else {
            return;
        };
        if slot.generation != id.generation {
            return;
        }
        slot.lease = Some(Rc::downgrade(lease));
    }

    pub(crate) fn retain_lease(&self, id: StateId) -> Option<Rc<StateHandleLease>> {
        let inner = self.inner.borrow();
        let slot = inner.cells.get(id.slot_index())?;
        if slot.generation != id.generation {
            return None;
        }
        slot.lease.as_ref()?.upgrade()
    }
}

/// Names one state cell of a runtime. A generation count makes the id of a freed cell stale.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct StateId {
    slot: u32,
    generation: NonZeroU32,
}

const _: () = assert!(
    size_of::<Option<StateId>>() == size_of::<StateId>(),
    "Option<StateId> uses NonZeroU32 niche"
);

impl StateId {
    const fn new(slot: u32, generation: NonZeroU32) -> Self {
        Self { slot, generation }
    }

    pub(crate) const fn slot(self) -> u32 {
        self.slot
    }

    pub(crate) const fn slot_index(self) -> usize {
        self.slot as usize
    }

    pub(crate) const fn generation(self) -> u32 {
        self.generation.get()
    }
}

#[cold]
#[inline(never)]
pub(super) fn runtime_dropped() -> ! {
    panic!("runtime dropped")
}

#[cold]
#[inline(never)]
pub(crate) fn runtime_id_dropped(id: super::RuntimeId) -> ! {
    panic!("runtime {id:?} dropped")
}

#[inline(never)]
pub(super) fn claim_state_slot(runtime: &RuntimeHandle) -> StateId {
    runtime.with_state_arena(StateArena::claim_slot)
}

#[inline(never)]
pub(super) fn finish_state_cell(
    runtime: &RuntimeHandle,
    id: StateId,
    cell: Rc<dyn Any>,
    watcher_cell: Option<Rc<dyn ScopeWatchCell>>,
) -> Rc<StateHandleLease> {
    let lease = Rc::new(StateHandleLease {
        id,
        runtime: runtime.clone(),
    });
    runtime.with_state_arena(|arena| {
        arena.store_cell_and_lease(id, cell, watcher_cell, Some(&lease));
    });
    lease
}

#[inline(never)]
pub(super) fn alloc_owned_plain_cell(runtime: &RuntimeHandle, cell: Rc<dyn Any>) -> StateId {
    let id = claim_state_slot(runtime);
    let lease = finish_state_cell(runtime, id, cell, None);
    runtime.hand_to_owner(&lease);
    id
}

#[cold]
#[inline(never)]
fn state_cell_missing(id: StateId, expected: &'static str) -> ! {
    panic!(
        "state cell missing: slot={}, gen={}, expected={expected}",
        id.slot(),
        id.generation(),
    )
}

#[cold]
#[inline(never)]
fn state_cell_type_mismatch(id: StateId, expected: &'static str) -> ! {
    panic!(
        "state cell type mismatch: slot={}, gen={}, expected={expected}",
        id.slot(),
        id.generation(),
    )
}

#[cfg(test)]
#[path = "tests/state_arena_tests.rs"]
mod tests;
