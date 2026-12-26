use std::{
    any::Any,
    cell::{Cell, RefCell},
    rc::Rc,
};

use smallvec::SmallVec;

use crate::{
    collections::map::HashMap,
    state::{ObjectId, StateObject},
};

pub(super) const MAX_OBSERVED_STATES: usize = 8;

pub(super) struct ActiveObservationGuard<'a> {
    targets: &'a ReadObservationTargets,
    pub(super) prev_depth: usize,
    clear_on_drop: bool,
}

impl ActiveObservationGuard<'_> {
    pub(super) fn disarm(&mut self) {
        self.clear_on_drop = false;
    }
}

impl Drop for ActiveObservationGuard<'_> {
    fn drop(&mut self) {
        self.targets.depth.set(self.prev_depth);
        if self.clear_on_drop {
            self.targets.clear_slot(self.prev_depth);
        }
    }
}

pub(super) struct ReadObservationTargets {
    pub(super) pause_count: Cell<usize>,
    pub(super) depth: Cell<usize>,
    pub(super) root: RefCell<ObservedIds>,
    nested: RefCell<Vec<Rc<RefCell<ObservedIds>>>>,
}

impl Default for ReadObservationTargets {
    fn default() -> Self {
        Self {
            pause_count: Cell::new(0),
            depth: Cell::new(0),
            root: RefCell::new(ObservedIds::new()),
            nested: RefCell::new(Vec::new()),
        }
    }
}

impl ReadObservationTargets {
    pub(super) fn enter(&self) -> ActiveObservationGuard<'_> {
        let prev_depth = self.depth.get();
        if prev_depth > 0 {
            self.ensure_nested(prev_depth - 1);
        }
        self.depth.set(prev_depth + 1);
        ActiveObservationGuard {
            targets: self,
            prev_depth,
            clear_on_drop: true,
        }
    }

    #[cold]
    #[inline(never)]
    fn ensure_nested(&self, nested_index: usize) {
        let mut nested = self.nested.borrow_mut();
        while nested.len() <= nested_index {
            nested.push(Rc::new(RefCell::new(ObservedIds::new())));
        }
    }

    #[inline]
    pub(super) fn record_read(&self, state: &dyn StateObject) {
        if self.pause_count.get() > 0 {
            return;
        }
        match self.depth.get() {
            0 => {}
            1 => self.root.borrow_mut().insert(state),
            depth => self.record_nested_read(depth - 2, state),
        }
    }

    #[cold]
    #[inline(never)]
    fn record_nested_read(&self, nested_index: usize, state: &dyn StateObject) {
        let target = self.nested.borrow().get(nested_index).cloned();
        if let Some(target) = target {
            target.borrow_mut().insert(state);
        }
    }

    pub(super) fn nested_slot(&self, prev_depth: usize) -> Rc<RefCell<ObservedIds>> {
        Rc::clone(&self.nested.borrow()[prev_depth - 1])
    }

    pub(super) fn is_slot_empty(&self, prev_depth: usize) -> bool {
        if prev_depth == 0 {
            self.root.borrow().is_empty()
        } else {
            self.nested_slot(prev_depth).borrow().is_empty()
        }
    }

    pub(super) fn take_slot(&self, prev_depth: usize) -> ObservedIds {
        if prev_depth == 0 {
            self.root.borrow_mut().take_sized()
        } else {
            self.nested_slot(prev_depth).borrow_mut().take_sized()
        }
    }

    pub(super) fn clear_slot(&self, prev_depth: usize) {
        if prev_depth == 0 {
            self.root.borrow_mut().clear();
        } else {
            self.nested_slot(prev_depth).borrow_mut().clear();
        }
    }
}

#[cfg_attr(
    feature = "std-hash",
    expect(
        clippy::box_collection,
        reason = "a boxed map keeps the enum the size of its small variant"
    )
)]
pub(super) enum ObservedIds {
    Small(SmallVec<[ObservedState; 1]>),
    Large(Box<HashMap<ObjectId, Option<Rc<dyn Any>>>>),
}

pub(super) struct ObservedState {
    id: ObjectId,
    _lease: Option<Rc<dyn Any>>,
}

impl ObservedIds {
    pub(super) fn new() -> Self {
        Self::Small(SmallVec::new())
    }

    // Every read of a state comes here: a scope reads a few.
    #[inline]
    pub(super) fn insert(&mut self, state: &dyn StateObject) {
        let id = state.object_id();
        if let Self::Small(small) = self {
            if small.iter().any(|observed| observed.id == id) {
                return;
            }
            if small.len() < MAX_OBSERVED_STATES {
                small.push(ObservedState {
                    id,
                    _lease: state.observation_lease(),
                });
                return;
            }
        }
        self.insert_large(id, state);
    }

    #[cold]
    #[inline(never)]
    fn insert_large(&mut self, id: ObjectId, state: &dyn StateObject) {
        if let Self::Small(small) = self {
            let mut large = HashMap::with_capacity_and_hasher(small.len() + 1, Default::default());
            large.extend(
                small
                    .drain(..)
                    .map(|observed| (observed.id, observed._lease)),
            );
            *self = Self::Large(Box::new(large));
        }
        if let Self::Large(large) = self {
            large.entry(id).or_insert_with(|| state.observation_lease());
        }
    }

    pub(super) fn clear(&mut self) {
        match self {
            Self::Small(small) => small.clear(),
            Self::Large(_) => *self = Self::new(),
        }
    }

    // Keeps `fresh`'s observation leases for the states both name, leaving
    // the old ones in `fresh` to drop. An id is a state's address, which a
    // new state can take after the old one is dropped, and only its own
    // lease keeps the new one observed.
    pub(super) fn take_leases(&mut self, fresh: &mut Self) {
        match (self, fresh) {
            (Self::Small(kept), Self::Small(fresh)) => {
                for (kept, fresh) in kept.iter_mut().zip(fresh.iter_mut()) {
                    std::mem::swap(&mut kept._lease, &mut fresh._lease);
                }
            }
            (kept, fresh) => std::mem::swap(kept, fresh),
        }
    }

    pub(super) fn take_sized(&mut self) -> Self {
        match self {
            Self::Small(small) => Self::Small(small.drain(..).collect()),
            Self::Large(_) => std::mem::replace(self, Self::new()),
        }
    }

    pub(super) fn same_ids(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Small(kept), Self::Small(fresh)) => {
                kept.len() == fresh.len()
                    && kept.iter().zip(fresh.iter()).all(|(a, b)| a.id == b.id)
            }
            (Self::Large(kept), Self::Large(fresh)) => {
                kept.len() == fresh.len() && kept.keys().all(|id| fresh.contains_key(id))
            }
            _ => false,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        match self {
            Self::Small(small) => small.is_empty(),
            Self::Large(large) => large.is_empty(),
        }
    }

    pub(super) fn len(&self) -> usize {
        match self {
            Self::Small(small) => small.len(),
            Self::Large(large) => large.len(),
        }
    }

    pub(super) fn capacity(&self) -> usize {
        match self {
            Self::Small(small) => small.capacity(),
            Self::Large(large) => large.capacity(),
        }
    }

    pub(super) fn ids(&self) -> ObservedIdIter<'_> {
        match self {
            Self::Small(small) => ObservedIdIter::Small(small.iter()),
            Self::Large(large) => ObservedIdIter::Large(large.keys()),
        }
    }
}

pub(super) enum ObservedIdIter<'a> {
    Small(std::slice::Iter<'a, ObservedState>),
    Large(std::collections::hash_map::Keys<'a, ObjectId, Option<Rc<dyn Any>>>),
}

impl Iterator for ObservedIdIter<'_> {
    type Item = ObjectId;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Small(iter) => iter.next().map(|observed| observed.id),
            Self::Large(iter) => iter.next().copied(),
        }
    }
}
