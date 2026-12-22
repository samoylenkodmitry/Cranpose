use std::{
    any::Any,
    cell::{Cell, RefCell},
};

use crate::collections::map::HashMap;

// Whether it ran on the value: false for a value of another type.
type UiContinuation = Box<dyn Fn(Box<dyn Any>) -> bool + 'static>;

// The closures that wait on the UI thread for a value of another thread,
// each under the id by which that thread names it.
#[derive(Default)]
pub(super) struct UiContinuations {
    next_id: Cell<u64>,
    waiting: RefCell<HashMap<u64, UiContinuation>>,
}

impl UiContinuations {
    pub(super) fn register<T: 'static>(&self, f: impl FnOnce(T) + 'static) -> u64 {
        let id = self.next_id.get() + 1;
        self.next_id.set(id);
        let callback = RefCell::new(Some(f));
        self.waiting.borrow_mut().insert(
            id,
            Box::new(move |value: Box<dyn Any>| {
                let Ok(value) = value.downcast::<T>() else {
                    return false;
                };
                let Some(slot) = callback.borrow_mut().take() else {
                    return true;
                };
                slot(*value);
                true
            }),
        );
        id
    }

    pub(super) fn invoke(&self, id: u64, value: Box<dyn Any + Send>) {
        let callback = { self.waiting.borrow_mut().remove(&id) };
        if let Some(callback) = callback {
            let value: Box<dyn Any> = value;
            if !callback(value) {
                self.waiting.borrow_mut().insert(id, callback);
            }
        }
    }

    pub(super) fn cancel(&self, id: u64) {
        let continuation = self.waiting.borrow_mut().remove(&id);
        drop(continuation);
    }

    pub(super) fn len(&self) -> usize {
        self.waiting.borrow().len()
    }

    pub(super) fn capacity(&self) -> usize {
        self.waiting.borrow().capacity()
    }
}
