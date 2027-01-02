//! The state a `derivedStateOf` in a composition's body keeps: the value it
//! derives and how it derives it again.

use std::{
    any::Any,
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use super::{OwnedMutableState, State};
use crate::{RecomposeScope, RecomposeScopeInner, RuntimeHandle, StateId, runtime};

// How a derived state gets its value: a closure that another of its type can
// replace in place.
pub(crate) trait Derivation<T>: Any {
    fn value(&self) -> T;
}

impl<T, F: Fn() -> T + 'static> Derivation<T> for F {
    fn value(&self) -> T {
        self()
    }
}

// The closure that a call brings. The code around it exists once for each type
// of value, and these two calls once for each closure.
pub(crate) trait Compute<T> {
    // Gives the closure a block of its own.
    fn share(&mut self) -> Rc<dyn Derivation<T>>;
    // Puts the closure in the place of `held`, in the same block where that is
    // the closure of an earlier composition and nothing runs it. The caller
    // drops what it replaced once nothing borrows the state.
    fn replace(&mut self, held: &mut Rc<dyn Derivation<T>>) -> Option<Rc<dyn Derivation<T>>>;
}

impl<T, F: Fn() -> T + 'static> Compute<T> for Option<F> {
    fn share(&mut self) -> Rc<dyn Derivation<T>> {
        Rc::new(self.take().expect("a call brings one closure"))
    }

    fn replace(&mut self, held: &mut Rc<dyn Derivation<T>>) -> Option<Rc<dyn Derivation<T>>> {
        let place = Rc::get_mut(held).and_then(|held| (held as &mut dyn Any).downcast_mut::<F>());
        if let (Some(place), Some(compute)) = (place, self.as_mut()) {
            std::mem::swap(place, compute);
            return None;
        }
        Some(std::mem::replace(held, self.share()))
    }
}

pub(crate) struct DerivedState<T: Clone + PartialEq + 'static> {
    core: Rc<DerivedCore<T>>,
}

struct DerivedCore<T: Clone + PartialEq + 'static> {
    compute: RefCell<Rc<dyn Derivation<T>>>,
    state: OwnedMutableState<T>,
    derivation: Weak<RecomposeScopeInner>,
    // A read inside the derivation takes the last value.
    refreshing: Cell<bool>,
}

impl<T: Clone + PartialEq + 'static> DerivedState<T> {
    pub(crate) fn new(
        runtime: RuntimeHandle,
        compute: Rc<dyn Derivation<T>>,
        derivation: Option<&RecomposeScope>,
    ) -> Self {
        let initial = compute.value();
        let core = Rc::new(DerivedCore {
            compute: RefCell::new(compute),
            state: OwnedMutableState::with_runtime_structural_eq(initial, runtime),
            derivation: derivation.map_or_else(Weak::new, RecomposeScope::downgrade),
            refreshing: Cell::new(false),
        });
        let cell = core.state.handle();
        let refresh: Weak<dyn runtime::DerivedRefresh> = Rc::downgrade(&core) as Weak<_>;
        runtime::with_state_arena_by_id(cell.runtime_id, |arena| {
            arena.register_derived(cell.id, runtime::DerivedOwner::Slot(refresh));
        });
        Self { core }
    }

    // Derives the next values with `compute`.
    pub(crate) fn set_compute(&self, compute: &mut dyn Compute<T>) {
        let replaced = compute.replace(&mut self.core.compute.borrow_mut());
        drop(replaced);
    }

    pub(crate) fn recompute(&self) {
        self.core.derive();
    }

    pub(crate) fn rerun(&self) -> impl FnMut(&crate::Composer) + use<T> {
        let core = Rc::downgrade(&self.core);
        move |_| {
            if let Some(core) = core.upgrade() {
                core.derive();
            }
        }
    }

    pub(crate) fn state(&self) -> State<T> {
        self.core.state.as_state().of_derived()
    }

    // The id a reader's scope notes when a new value invalidates it.
    pub(crate) fn state_id(&self) -> StateId {
        self.core.state.handle().runtime_state_id()
    }
}

impl<T: Clone + PartialEq + 'static> DerivedCore<T> {
    fn value(&self) -> T {
        let compute = Rc::clone(&self.compute.borrow());
        compute.value()
    }

    fn derive(&self) {
        let value = self.value();
        self.state.set_value(value);
    }
}

impl<T: Clone + PartialEq + 'static> runtime::DerivedRefresh for DerivedCore<T> {
    fn refresh(&self) {
        let stale =
            RecomposeScope::upgrade(&self.derivation).is_some_and(|scope| scope.is_invalid());
        if stale {
            self.derive_apart();
        }
    }

    fn derive_apart(&self) {
        if self.refreshing.replace(true) {
            return;
        }
        // No scope subscribes to what this derivation reads: the
        // derivation's own recomposition keeps that subscription.
        let value = crate::composer_context::without_composer(|| self.value());
        self.refreshing.set(false);
        self.state.set_value(value);
    }
}
