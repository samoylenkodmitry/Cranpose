use std::marker::PhantomData;

use super::Composer;
use crate::{
    Key, Owned,
    slot::{PayloadInit, PayloadKind, ValueSlotId, payload_make},
};

/// A typed reference to a value stored in a slot, made by `Composer::use_value_slot`. It is valid
/// for the composition pass that made it, and `Composer::with_slot_value` reads through it.
pub struct ValueSlotHandle<'pass, T: 'static> {
    slot: ValueSlotId,
    record: Option<usize>,
    _pass: PhantomData<&'pass Composer>,
    _value: PhantomData<fn() -> T>,
}

impl<T: 'static> Copy for ValueSlotHandle<'_, T> {}

impl<T: 'static> Clone for ValueSlotHandle<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: 'static> ValueSlotHandle<'_, T> {
    pub(crate) fn new(slot: ValueSlotId, record: Option<usize>) -> Self {
        Self {
            slot,
            record,
            _pass: PhantomData,
            _value: PhantomData,
        }
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl Composer {
    // Inlined into each caller: a copy of its own per closure would repeat
    // the borrows around the closure's body.
    #[inline(always)]
    pub(crate) fn with_slot_session_mut<R>(
        &self,
        f: impl FnOnce(&mut crate::slot::SlotWriteSession<'_>) -> R,
    ) -> R {
        let hosts = self.core.slot_hosts.borrow();
        let mut inner = hosts.last().unwrap_or(&self.core.slots).borrow_inner_mut();
        let mut session = inner.write_session();
        f(&mut session)
    }

    // The value slot that `init` names, found under one borrow for every
    // value type.
    fn locate_value_slot(
        &self,
        kind: PayloadKind,
        init: &mut PayloadInit<'_>,
    ) -> (ValueSlotId, Option<usize>) {
        self.with_slot_session_mut(|slots| slots.value_slot_with_kind_dyn(kind, init))
    }

    /// Returns the value `init` made on the first composition at this call site. Later compositions
    /// return the same value until the call site leaves the composition.
    #[track_caller]
    pub fn remember<T: 'static>(&self, init: impl FnOnce() -> T) -> Owned<T> {
        self.remember_at(crate::caller_location_key(), init)
    }

    #[doc(hidden)]
    pub fn remember_at<T: 'static>(&self, source: Key, init: impl FnOnce() -> T) -> Owned<T> {
        let mut make = payload_make(|| Owned::collecting(init));
        let mut init = PayloadInit::new::<Owned<T>>(source, &mut make);
        self.with_slot_session_mut(|slots| slots.remember_value(PayloadKind::Remember, &mut init))
    }

    #[track_caller]
    pub(crate) fn remember_internal<T: 'static>(
        &self,
        source_salt: Key,
        init: impl FnOnce() -> T,
    ) -> Owned<T> {
        let source = crate::caller_location_key().scoped(source_salt);
        let mut make = payload_make(|| Owned::collecting(init));
        let mut init = PayloadInit::new::<Owned<T>>(source, &mut make);
        self.with_slot_session_mut(|slots| slots.remember_value(PayloadKind::Internal, &mut init))
    }

    #[track_caller]
    /// The state of the effect written at `site`, in a slot of the current
    /// group: it leaves with the slot, and its drop ends the effect.
    pub(crate) fn remember_effect<T: Default + 'static>(&self, site: Key) -> Owned<T> {
        self.with_slot_session_mut(|slots| slots.remember_effect::<T>(site))
    }

    /// Reserves the next slot at the call site for a `T` that `init` makes on the first
    /// composition. Returns a handle for reading the value through `with_slot_value`.
    #[track_caller]
    pub fn use_value_slot<T: 'static>(&self, init: impl FnOnce() -> T) -> ValueSlotHandle<'_, T> {
        let mut make = payload_make(init);
        let mut init = PayloadInit::new::<T>(crate::caller_location_key(), &mut make);
        let (slot, record) = self.locate_value_slot(PayloadKind::Internal, &mut init);
        ValueSlotHandle::new(slot, record)
    }

    #[doc(hidden)]
    pub fn __use_param_slot<T: 'static>(
        &self,
        source: Key,
        init: impl FnOnce() -> T,
    ) -> ValueSlotHandle<'_, T> {
        let mut make = payload_make(init);
        let mut init = PayloadInit::new::<T>(source, &mut make);
        let (slot, record) = self.locate_value_slot(PayloadKind::Param, &mut init);
        ValueSlotHandle::new(slot, record)
    }

    /// Finds the call's next parameter slot and runs `update` on its value,
    /// with one slot lookup for both.
    #[doc(hidden)]
    pub fn __update_param_slot<T: 'static, R>(
        &self,
        source: Key,
        init: impl FnOnce() -> T,
        update: impl FnOnce(&mut T) -> R,
    ) -> (ValueSlotHandle<'_, T>, R) {
        self.update_value_slot(PayloadKind::Param, source, init, update)
    }

    /// Finds the call's return slot and runs `read` on its value, with one
    /// slot lookup for both.
    #[doc(hidden)]
    pub fn __update_return_slot<T: 'static, R>(
        &self,
        source: Key,
        init: impl FnOnce() -> T,
        read: impl FnOnce(&mut T) -> R,
    ) -> (ValueSlotHandle<'_, T>, R) {
        self.update_value_slot(PayloadKind::Return, source, init, read)
    }

    fn update_value_slot<T: 'static, R>(
        &self,
        kind: PayloadKind,
        source: Key,
        init: impl FnOnce() -> T,
        update: impl FnOnce(&mut T) -> R,
    ) -> (ValueSlotHandle<'_, T>, R) {
        let mut make = payload_make(init);
        let mut init = PayloadInit::new::<T>(source, &mut make);
        self.with_slot_session_mut(|slots| {
            let (slot, record, value) = slots.value_slot_and_value(kind, &mut init);
            (ValueSlotHandle::new(slot, record), update(value))
        })
    }

    #[doc(hidden)]
    #[track_caller]
    pub fn __use_return_slot<T: 'static>(
        &self,
        init: impl FnOnce() -> T,
    ) -> ValueSlotHandle<'_, T> {
        let mut make = payload_make(init);
        let mut init = PayloadInit::new::<T>(crate::caller_location_key(), &mut make);
        let (slot, record) = self.locate_value_slot(PayloadKind::Return, &mut init);
        ValueSlotHandle::new(slot, record)
    }

    /// Runs `f` with a shared reference to the value in the slot that `handle` names.
    pub fn with_slot_value<'pass, T: 'static, R>(
        &'pass self,
        handle: ValueSlotHandle<'pass, T>,
        f: impl FnOnce(&T) -> R,
    ) -> R {
        let hosts = self.core.slot_hosts.borrow();
        let table = hosts.last().unwrap_or(&self.core.slots).borrow();
        let value = table.value_at(handle.slot, handle.record);
        f(value)
    }

    /// Runs `f` with a mutable reference to the value in the slot that `handle` names.
    pub fn with_slot_value_mut<'pass, T: 'static, R>(
        &'pass self,
        handle: ValueSlotHandle<'pass, T>,
        f: impl FnOnce(&mut T) -> R,
    ) -> R {
        let hosts = self.core.slot_hosts.borrow();
        let mut table = hosts.last().unwrap_or(&self.core.slots).borrow_mut();
        let value = table.value_at_mut(handle.slot, handle.record);
        f(value)
    }
}
