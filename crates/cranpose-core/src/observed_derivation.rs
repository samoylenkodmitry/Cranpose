//! The derivation of a `derivedStateOf` that no composition scope runs: one
//! made in a `remember` or outside a composition.

use std::{
    cell::{Cell, OnceCell},
    rc::{Rc, Weak},
};

use crate::{
    RuntimeHandle, State,
    calculation_reads::{Calculation, forget_reads, note_reads},
    composer_context,
    runtime::{DerivedOwner, DerivedRefresh},
    snapshot_v2,
    state::{Derivation, StructuralEqual},
};

struct ObservedDerivation {
    this: Weak<Self>,
    runtime: RuntimeHandle,
    derive: OnceCell<Box<dyn Fn(Reads)>>,
    stale: Cell<bool>,
    refresh_queued: Cell<bool>,
}

// Whether a change of what a run reads makes the derivation stale.
#[derive(Clone, Copy)]
enum Reads {
    Noted,
    Unnoted,
}

pub(crate) fn observed_derived_state<T: Clone + PartialEq + 'static>(
    runtime: &RuntimeHandle,
    compute: Rc<dyn Derivation<T>>,
) -> State<T> {
    let derivation = Rc::new_cyclic(|this| ObservedDerivation {
        this: Weak::clone(this),
        runtime: runtime.clone(),
        derive: OnceCell::new(),
        stale: Cell::new(false),
        refresh_queued: Cell::new(false),
    });
    let reads = Weak::clone(&derivation.this);
    let value = move |noted| match noted {
        Reads::Noted => {
            let mut value = None;
            note(&reads, &mut || value = Some(compute.value()));
            value.expect("an observed block runs once")
        }
        Reads::Unnoted => composer_context::without_composer(|| compute.value()),
    };
    let state =
        runtime.alloc_persistent_state_with_policy(value(Reads::Noted), Rc::new(StructuralEqual));
    // The state owns the derivation, which holds only the state's handle.
    derivation
        .derive
        .get_or_init(|| Box::new(move |reads| state.set_value(value(reads))));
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

impl ObservedDerivation {
    fn derive(&self, reads: Reads) {
        if let Some(derive) = self.derive.get() {
            derive(reads);
        }
    }
}

impl DerivedRefresh for ObservedDerivation {
    fn refresh(&self) {
        if !self.stale.replace(false) {
            return;
        }
        self.derive(Reads::Noted);
        // The value can go with a snapshot that does not apply.
        if snapshot_v2::writes_can_be_dropped() && snapshot_v2::unapplied_write().is_some() {
            self.stale.set(true);
        }
    }

    // The states that the last applied value read stay noted.
    fn derive_apart(&self) {
        self.derive(Reads::Unnoted);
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
