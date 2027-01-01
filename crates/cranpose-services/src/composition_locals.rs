use std::{any::Any, cell::OnceCell};

use cranpose_core::CompositionLocal;

pub(crate) struct ServiceLocals {
    pub(crate) accessibility_options: OnceCell<Box<dyn Any>>,
    pub(crate) accessibility_state: OnceCell<Box<dyn Any>>,
    pub(crate) audio: OnceCell<Box<dyn Any>>,
    pub(crate) file_picker: OnceCell<Box<dyn Any>>,
    pub(crate) first_day_of_week: OnceCell<Box<dyn Any>>,
    pub(crate) haptics: OnceCell<Box<dyn Any>>,
    pub(crate) http: OnceCell<Box<dyn Any>>,
    pub(crate) image_picker: OnceCell<Box<dyn Any>>,
    pub(crate) launch_args: OnceCell<Box<dyn Any>>,
    pub(crate) notifier: OnceCell<Box<dyn Any>>,
    pub(crate) share_sheet: OnceCell<Box<dyn Any>>,
    pub(crate) theme: OnceCell<Box<dyn Any>>,
    pub(crate) uri_handler: OnceCell<Box<dyn Any>>,
    pub(crate) lifecycle: OnceCell<Box<dyn Any>>,
    pub(crate) saveable_scope: OnceCell<Box<dyn Any>>,
}

impl ServiceLocals {
    pub(crate) const fn new() -> Self {
        Self {
            accessibility_options: OnceCell::new(),
            accessibility_state: OnceCell::new(),
            audio: OnceCell::new(),
            file_picker: OnceCell::new(),
            first_day_of_week: OnceCell::new(),
            haptics: OnceCell::new(),
            http: OnceCell::new(),
            image_picker: OnceCell::new(),
            launch_args: OnceCell::new(),
            notifier: OnceCell::new(),
            share_sheet: OnceCell::new(),
            theme: OnceCell::new(),
            uri_handler: OnceCell::new(),
            lifecycle: OnceCell::new(),
            saveable_scope: OnceCell::new(),
        }
    }
}

pub(crate) fn cached_local<T: Clone + 'static>(
    cell: impl FnOnce(&ServiceLocals) -> &OnceCell<Box<dyn Any>>,
    initialize: impl FnOnce() -> CompositionLocal<T>,
) -> CompositionLocal<T> {
    crate::thread_state::with(|state| {
        cell(&state.locals)
            .get_or_init(|| Box::new(initialize()))
            .downcast_ref::<CompositionLocal<T>>()
            .expect("service local cell holds matching type")
            .clone()
    })
}

#[cfg(test)]
#[path = "tests/composition_locals_tests.rs"]
mod tests;
