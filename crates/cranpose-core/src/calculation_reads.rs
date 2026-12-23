//! What a calculation outside any composition scope reads: the thread's
//! observer notes the states and tells the calculation when one changes.

use std::{
    hash::{Hash, Hasher},
    rc::Weak,
};

use crate::{composer_context, snapshot_state_observer::SnapshotStateObserver};

pub(crate) trait Calculation {
    /// A state the calculation read changed.
    fn read_changed(&self);
}

/// Runs `block` for `calculation`, whose earlier reads the ones of `block`
/// replace. It runs outside the composer: a composing scope subscribes to
/// the value, not to what makes it.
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

/// Forgets what the dropped `calculation` read.
pub(crate) fn forget_reads<C>(calculation: &C) {
    if let Some(observer) = started_observer() {
        observer.clear(&CalculationKey {
            id: std::ptr::from_ref(calculation).addr(),
            target: Weak::<Released>::new(),
        });
    }
}

/// What the observer files a calculation's reads under.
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

/// The target of a key made to clear a released calculation's reads.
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
