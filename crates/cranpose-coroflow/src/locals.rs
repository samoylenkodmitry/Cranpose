// Composition locals share one thread slot on runtimes with limited TLS.

use std::{cell::OnceCell, sync::Arc};

use coroflow::ConfinedDispatcher;
use cranpose_core::{
    CompositionLocal, StaticCompositionLocal, compositionLocalOf,
    staticCompositionLocalOfWithPolicy, with_or_fresh,
};

use crate::view_model::ViewModelStore;

struct Locals {
    store: CompositionLocal<Option<ViewModelStore>>,
    scheduler: StaticCompositionLocal<Option<ConfinedDispatcher>>,
}

impl Locals {
    fn new() -> Self {
        Self {
            store: compositionLocalOf(|| None),
            scheduler: staticCompositionLocalOfWithPolicy(
                || None,
                |left, right| same_scheduler(left.as_ref(), right.as_ref()),
            ),
        }
    }
}

fn same_scheduler(left: Option<&ConfinedDispatcher>, right: Option<&ConfinedDispatcher>) -> bool {
    // Each TestScheduler owns one clock shared by all of its dispatchers.
    match (left, right) {
        (Some(a), Some(b)) => Arc::ptr_eq(a.dispatcher().clock(), b.dispatcher().clock()),
        (None, None) => true,
        _ => false,
    }
}

fn with_locals<T>(read: impl FnOnce(&Locals) -> T) -> T {
    thread_local! {
        static LOCALS: OnceCell<Locals> = const { OnceCell::new() };
    }
    with_or_fresh(&LOCALS, OnceCell::new, |slot| {
        read(slot.get_or_init(Locals::new))
    })
}

pub(crate) fn local_view_model_store() -> CompositionLocal<Option<ViewModelStore>> {
    with_locals(|locals| locals.store.clone())
}

pub(crate) fn local_test_dispatcher() -> StaticCompositionLocal<Option<ConfinedDispatcher>> {
    with_locals(|locals| locals.scheduler.clone())
}
