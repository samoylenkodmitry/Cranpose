//! What a calculation outside any composition scope reads: the thread's
//! observer notes the states and tells the calculation when one changes.

use std::{
    hash::{Hash, Hasher},
    rc::Weak,
};

use crate::{composer_context, snapshot_state_observer::SnapshotStateObserver};

pub(crate) trait Calculation {
    fn read_changed(&self);
}

// The block runs outside the composer: a composing scope subscribes to the
// value and not to what makes it.
pub(crate) fn note_reads<C: Calculation + 'static, R>(
    calculation: &Weak<C>,
    block: impl FnOnce() -> R,
) -> R {
    let key = CalculationKey {
        id: calculation.as_ptr().addr(),
        target: Weak::<C>::clone(calculation),
    };
    observer().observe_reads(key, CalculationKey::changed, || {
        composer_context::without_composer(block)
    })
}

pub(crate) fn forget_reads<C>(calculation: &C) {
    if let Some(observer) = started_observer() {
        observer.clear(&CalculationKey {
            id: std::ptr::from_ref(calculation).addr(),
            target: Weak::<Released>::new(),
        });
    }
}

#[derive(Clone)]
struct CalculationKey {
    id: usize,
    target: Weak<dyn Calculation>,
}

impl CalculationKey {
    fn changed(&self) {
        if let Some(target) = self.target.upgrade() {
            target.read_changed();
        }
    }
}

impl PartialEq for CalculationKey {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for CalculationKey {}

impl Hash for CalculationKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

struct Released;

impl Calculation for Released {
    fn read_changed(&self) {}
}

fn observer() -> SnapshotStateObserver {
    crate::thread_state::runtimes(|state| {
        state
            .calculation_observer
            .borrow_mut()
            .get_or_insert_with(|| {
                let observer = SnapshotStateObserver::new(|change| change());
                observer.start();
                observer
            })
            .clone()
    })
}

fn started_observer() -> Option<SnapshotStateObserver> {
    crate::thread_state::try_runtimes(|state| {
        state
            .calculation_observer
            .try_borrow()
            .ok()
            .and_then(|observer| observer.clone())
    })
    .flatten()
}
