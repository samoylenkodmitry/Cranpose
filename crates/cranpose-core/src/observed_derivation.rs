//! The derivation of a `derivedStateOf` that no composition scope runs: one
//! made in a `remember` or outside a composition.

use std::{
    cell::{Cell, OnceCell},
    rc::{Rc, Weak},
};

use crate::{
    RuntimeHandle, State,
    calculation_reads::{Calculation, forget_reads, note_reads},
    runtime::{DerivedOwner, DerivedRefresh},
    state::StructuralEqual,
};

/// Derives a value again once a state it read changed: before the next read
/// and before the next recomposition, whichever comes first.
struct ObservedDerivation {
    this: Weak<Self>,
    runtime: RuntimeHandle,
    derive: OnceCell<Box<dyn Fn()>>,
    stale: Cell<bool>,
    refresh_queued: Cell<bool>,
}

/// A derived state that whoever builds a value now owns, as a
/// `mutableStateOf` made in its place.
pub(crate) fn observed_derived_state<T: Clone + PartialEq + 'static>(
    runtime: &RuntimeHandle,
    compute: Rc<dyn Fn() -> T>,
) -> State<T> {
    let derivation = Rc::new_cyclic(|this| ObservedDerivation {
        this: Weak::clone(this),
        runtime: runtime.clone(),
        derive: OnceCell::new(),
        stale: Cell::new(false),
        refresh_queued: Cell::new(false),
    });
    let reads = Weak::clone(&derivation.this);
    let observed = move || {
        let mut value = None;
        note(&reads, &mut || value = Some(compute()));
        value.expect("an observed block runs once")
    };
    let state = runtime.alloc_persistent_state_with_policy(observed(), Rc::new(StructuralEqual));
    // The state owns the derivation, which holds only the state's handle.
    derivation
        .derive
        .get_or_init(|| Box::new(move || state.set_value(observed())));
    runtime.with_state_arena(|arena| {
        arena.register_derived(state.runtime_state_id(), DerivedOwner::State(derivation));
    });
    state.as_state().of_derived()
}

// One observed block for every type of value.
#[inline(never)]
fn note(derivation: &Weak<ObservedDerivation>, block: &mut dyn FnMut()) {
    note_reads(derivation, block);
}

impl DerivedRefresh for ObservedDerivation {
    fn refresh(&self) {
        if self.stale.replace(false)
            && let Some(derive) = self.derive.get()
        {
            derive();
        }
    }
}

impl Calculation for ObservedDerivation {
    fn read_changed(&self) {
        self.stale.set(true);
        if self.refresh_queued.replace(true) {
            return;
        }
        let this = Weak::clone(&self.this);
        self.runtime.enqueue_ui_task(Box::new(move || {
            if let Some(derivation) = this.upgrade() {
                derivation.refresh_queued.set(false);
                derivation.refresh();
            }
        }));
    }
}

impl Drop for ObservedDerivation {
    fn drop(&mut self) {
        forget_reads(self);
    }
}
