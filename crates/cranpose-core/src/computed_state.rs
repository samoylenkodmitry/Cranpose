//! `computedStateOf`: a state whose value its calculation works out on
//! every read.

use std::{
    cell::{Cell, OnceCell},
    rc::{Rc, Weak},
};

use crate::{
    OwnedMutableState, RuntimeHandle,
    calculation_reads::{Calculation, forget_reads, note_reads},
    composer_context,
};

/// A state whose value `calculation` works out on every read, as Kotlin's
/// `computedStateOf`; see [`computedStateOf`].
pub struct ComputedState<T: Clone + PartialEq + 'static> {
    inner: Rc<ComputedInner<T>>,
}

impl<T: Clone + PartialEq + 'static> Clone for ComputedState<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
        }
    }
}

/// A state whose value `calculation` works out on every read, as Kotlin's
/// `computedStateOf`. Unlike [`derivedStateOf`](crate::derivedStateOf), it
/// keeps no cached value to read.
///
/// A composable that reads it recomposes only when a state the calculation
/// read changed and the calculation then gives a value other than the one
/// read last. The calculation may run more often than the value is read,
/// once per frame after such a change. It must not write any state.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
pub fn computedStateOf<T: Clone + PartialEq + 'static>(
    calculation: impl Fn() -> T + 'static,
) -> ComputedState<T> {
    ComputedState {
        inner: Rc::new_cyclic(|this| ComputedInner {
            calculation: Box::new(calculation),
            this: Weak::clone(this),
            read: OnceCell::new(),
            refresh_queued: Cell::new(false),
        }),
    }
}

impl<T: Clone + PartialEq + 'static> ComputedState<T> {
    /// Works the value out. Read in a composition, it subscribes the
    /// reading scope, which recomposes when the value changes.
    pub fn value(&self) -> T {
        let Some(runtime) = composer_context::try_with_composer(crate::Composer::runtime_handle)
        else {
            return (self.inner.calculation)();
        };
        let value = self.inner.observed();
        let (read, _) = self.inner.read.get_or_init(|| {
            let read =
                OwnedMutableState::with_runtime_structural_eq(value.clone(), runtime.clone());
            (read, runtime)
        });
        // Readers that read another value recompose; this one now reads
        // the value it gets.
        read.set_value(value.clone());
        read.as_state().read(|_| ());
        value
    }

    /// Same as `value`.
    pub fn get(&self) -> T {
        self.value()
    }
}

struct ComputedInner<T: Clone + PartialEq + 'static> {
    calculation: Box<dyn Fn() -> T>,
    this: Weak<Self>,
    /// The value the readers in compositions read last, which they
    /// subscribe to, and the runtime it lives in: set again whenever a
    /// state the calculation read changed, it recomposes them when the value
    /// differs.
    read: OnceCell<(OwnedMutableState<T>, RuntimeHandle)>,
    /// A refresh waits in the runtime's queue.
    refresh_queued: Cell<bool>,
}

impl<T: Clone + PartialEq + 'static> ComputedInner<T> {
    fn observed(&self) -> T {
        note_reads(&self.this, || (self.calculation)())
    }
}

impl<T: Clone + PartialEq + 'static> Calculation for ComputedInner<T> {
    /// The value is worked out again before the runtime's next
    /// recomposition.
    fn read_changed(&self) {
        let Some((_, runtime)) = self.read.get() else {
            return;
        };
        if self.refresh_queued.replace(true) {
            return;
        }
        let this = Weak::clone(&self.this);
        runtime.enqueue_ui_task(Box::new(move || {
            if let Some(inner) = this.upgrade() {
                inner.refresh_queued.set(false);
                let value = inner.observed();
                if let Some((read, _)) = inner.read.get() {
                    read.set_value(value);
                }
            }
        }));
    }
}

impl<T: Clone + PartialEq + 'static> Drop for ComputedInner<T> {
    fn drop(&mut self) {
        forget_reads(self);
    }
}
