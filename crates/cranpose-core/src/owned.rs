use std::{
    any::Any,
    cell::{Ref, RefCell, RefMut},
    rc::{Rc, Weak},
};

use crate::runtime::StateHandleLease;

/// Single-threaded owner for values remembered by the Composer.
///
/// This type stores `T` inside an `Rc<RefCell<...>>`, allowing cheap cloning of the
/// handle while keeping ownership of `T` within the composition.
pub struct Owned<T> {
    inner: Rc<OwnedInner<T>>,
}

struct OwnedInner<T> {
    value: RefCell<T>,
    #[expect(
        clippy::box_collection,
        reason = "keeps OwnedInner 16 B smaller when no states are captured during init"
    )]
    _states: Option<Box<Vec<Rc<StateHandleLease>>>>,
}

impl<T> Clone for Owned<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
        }
    }
}

impl<T> Owned<T> {
    /// Creates an owner holding `value`.
    pub fn new(value: T) -> Self {
        Self::with_states(value, Vec::new())
    }

    // The value that `init` makes, holding the states that it read.
    pub(crate) fn collecting(init: impl FnOnce() -> T) -> Self {
        let (value, states) = crate::runtime::collecting_states(init);
        Self::with_states(value, states)
    }

    pub(crate) fn with_states(value: T, states: Vec<Rc<StateHandleLease>>) -> Self {
        Self {
            inner: Rc::new(OwnedInner {
                value: RefCell::new(value),
                _states: (!states.is_empty()).then(|| Box::new(states)),
            }),
        }
    }

    /// Run `f` with an immutable reference to the stored value.
    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        let borrow = self.inner.value.borrow();
        f(&*borrow)
    }

    /// Run `f` with a mutable reference to the stored value.
    pub fn update<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        let mut borrow = self.inner.value.borrow_mut();
        f(&mut *borrow)
    }

    /// Borrow the stored value immutably.
    pub fn borrow(&self) -> Ref<'_, T> {
        self.inner.value.borrow()
    }

    /// Borrow the stored value mutably.
    pub fn borrow_mut(&self) -> RefMut<'_, T> {
        self.inner.value.borrow_mut()
    }

    /// Replace the stored value entirely.
    pub fn replace(&self, new_value: T) {
        *self.inner.value.borrow_mut() = new_value;
    }

    pub(crate) fn downgrade(&self) -> WeakOwned<T> {
        WeakOwned {
            inner: Rc::downgrade(&self.inner),
        }
    }

    pub(crate) fn strong_count(&self) -> usize {
        Rc::strong_count(&self.inner)
    }

    pub(crate) fn weak_count(&self) -> usize {
        Rc::weak_count(&self.inner)
    }
}

pub(crate) struct WeakOwned<T> {
    inner: Weak<OwnedInner<T>>,
}

impl<T> Clone for WeakOwned<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Weak::clone(&self.inner),
        }
    }
}

impl<T> WeakOwned<T> {
    pub(crate) fn with<R>(&self, f: impl FnOnce(&T) -> R) -> Option<R> {
        let inner = self.inner.upgrade()?;
        let borrow = inner.value.borrow();
        Some(f(&*borrow))
    }
}

impl<T: 'static> Owned<T> {
    pub(crate) fn into_any_rc(self) -> Rc<dyn Any> {
        self.inner
    }

    pub(crate) fn from_any_rc(rc: &Rc<dyn Any>) -> Option<Self> {
        Rc::clone(rc)
            .downcast::<OwnedInner<T>>()
            .ok()
            .map(|inner| Self { inner })
    }

    pub(crate) fn with_any_rc<R>(
        rc: &Rc<dyn Any>,
        f: impl FnOnce(&T, usize, usize) -> R,
    ) -> Option<R> {
        let inner = rc.downcast_ref::<OwnedInner<T>>()?;
        Some(f(
            &inner.value.borrow(),
            Rc::strong_count(rc),
            Rc::weak_count(rc),
        ))
    }
}
