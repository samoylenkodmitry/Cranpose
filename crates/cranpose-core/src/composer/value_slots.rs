use std::{any::Any, marker::PhantomData, rc::Rc};

use super::Composer;
use crate::{
    Key, Owned,
    slot::{PayloadInit, PayloadKind, ValueSlotId, payload_make, payload_make_owned},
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
    #[inline]
    pub(crate) fn peek_node_for_emit(
        &self,
        source: Key,
        skip: usize,
    ) -> Option<crate::slot::FoundNodeRecord> {
        if !self.core.slot_hosts.has_stacked() {
            return self.core.slots.peek_node_for_emit(source, skip);
        }
        self.peek_node_for_emit_stacked(source, skip)
    }

    #[cold]
    #[inline(never)]
    fn peek_node_for_emit_stacked(
        &self,
        source: Key,
        skip: usize,
    ) -> Option<crate::slot::FoundNodeRecord> {
        self.core.slot_hosts.with_active(&self.core.slots, |host| {
            host.peek_node_for_emit(source, skip)
        })
    }

    #[inline]
    pub(crate) fn record_new_node_with_parent_in_slots(
        &self,
        id: crate::NodeId,
        generation: u32,
        parent_id: Option<crate::NodeId>,
        source: Key,
    ) -> Option<Box<crate::slot::NodeSlotUpdate>> {
        if !self.core.slot_hosts.has_stacked() {
            return self
                .core
                .slots
                .record_new_node_with_parent(id, generation, parent_id, source);
        }
        self.record_new_node_with_parent_stacked(id, generation, parent_id, source)
    }

    #[cold]
    #[inline(never)]
    fn record_new_node_with_parent_stacked(
        &self,
        id: crate::NodeId,
        generation: u32,
        parent_id: Option<crate::NodeId>,
        source: Key,
    ) -> Option<Box<crate::slot::NodeSlotUpdate>> {
        self.core.slot_hosts.with_active(&self.core.slots, |host| {
            host.record_new_node_with_parent(id, generation, parent_id, source)
        })
    }

    // Inlined into each caller: a copy of its own per closure would repeat
    // the borrows around the closure's body.
    #[inline(always)]
    pub(crate) fn with_slot_session_mut<R>(
        &self,
        f: impl FnOnce(&mut crate::slot::SlotWriteSession<'_>) -> R,
    ) -> R {
        self.core
            .slot_hosts
            .with_active(&self.core.slots, |host| host.with_write_session(f))
    }

    #[inline]
    pub(crate) fn with_group_slot_session_mut<R>(
        &self,
        f: impl FnOnce(&mut crate::slot::SlotWriteSession<'_>) -> R,
    ) -> R {
        self.core
            .slot_hosts
            .with_active(&self.core.slots, |host| host.with_group_write_session(f))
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

    // The value slot that `init` names, with its value handed to `update`. One
    // copy serves every value type, like the three functions below.
    #[inline(never)]
    fn update_located_slot(
        &self,
        kind: PayloadKind,
        init: &mut PayloadInit<'_>,
        update: &mut dyn UpdateValue,
    ) -> (ValueSlotId, Option<usize>) {
        self.with_slot_session_mut(|slots| {
            let (slot, record, value) = slots.value_slot_and_value(kind, init);
            update.update(value);
            (slot, record)
        })
    }

    // The `Owned` in the value slot that `init` names.
    #[inline(never)]
    fn remembered(&self, kind: PayloadKind, init: &mut PayloadInit<'_>) -> Rc<dyn Any> {
        self.with_slot_session_mut(|slots| slots.remembered(kind, init))
    }

    #[inline(never)]
    fn read_slot_value(&self, slot: ValueSlotId, record: Option<usize>, read: &mut dyn ReadValue) {
        self.core.slot_hosts.with_active(&self.core.slots, |host| {
            read.read(host.borrow().value_at(slot, record));
        });
    }

    #[inline(never)]
    fn update_slot_value(
        &self,
        slot: ValueSlotId,
        record: Option<usize>,
        update: &mut dyn UpdateValue,
    ) {
        self.core.slot_hosts.with_active(&self.core.slots, |host| {
            update.update(host.borrow_mut().value_at_mut(slot, record));
        });
    }

    /// Returns the value `init` made on the first composition at this call site. Later compositions
    /// return the same value until the call site leaves the composition.
    #[track_caller]
    pub fn remember<T: 'static>(&self, init: impl FnOnce() -> T) -> Owned<T> {
        self.remember_at(crate::caller_location_key(), init)
    }

    #[doc(hidden)]
    pub fn remember_at<T: 'static>(&self, source: Key, init: impl FnOnce() -> T) -> Owned<T> {
        let mut make = payload_make_owned(init);
        let mut init = PayloadInit::new::<Owned<T>>(source, &mut make);
        typed_owned(self.remembered(PayloadKind::Remember, &mut init))
    }

    #[track_caller]
    pub(crate) fn remember_internal<T: 'static>(
        &self,
        source_salt: Key,
        init: impl FnOnce() -> T,
    ) -> Owned<T> {
        let source = crate::caller_location_key().scoped(source_salt);
        let mut make = payload_make_owned(init);
        let mut init = PayloadInit::new::<Owned<T>>(source, &mut make);
        typed_owned(self.remembered(PayloadKind::Internal, &mut init))
    }

    #[track_caller]
    /// The state of the effect written at `site`, in a slot of the current
    /// group: it leaves with the slot, and its drop ends the effect.
    pub(crate) fn remember_effect<T: Default + 'static>(&self, site: Key) -> Owned<T> {
        let mut make = payload_make_owned(T::default);
        let mut init = PayloadInit::new_effect::<T>(site, &mut make);
        typed_owned(self.remembered(PayloadKind::Effect, &mut init))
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
        let mut update = OnValue::new(update);
        let (slot, record) = self.update_located_slot(kind, &mut init, &mut update);
        (ValueSlotHandle::new(slot, record), update.result())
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
        let mut read = OnValue::new(f);
        self.read_slot_value(handle.slot, handle.record, &mut read);
        read.result()
    }

    /// Runs `f` with a mutable reference to the value in the slot that `handle` names.
    pub fn with_slot_value_mut<'pass, T: 'static, R>(
        &'pass self,
        handle: ValueSlotHandle<'pass, T>,
        f: impl FnOnce(&mut T) -> R,
    ) -> R {
        let mut update = OnValue::new(f);
        self.update_slot_value(handle.slot, handle.record, &mut update);
        update.result()
    }
}

// What a slot's value is handed to. Neither is a `dyn FnMut`: the table of such
// a closure names a second function, and a copy of it that nothing calls stays
// in the app for every value type.
trait ReadValue {
    fn read(&mut self, value: &dyn Any);
}

trait UpdateValue {
    fn update(&mut self, value: &mut dyn Any);
}

// Runs once on a slot's value of the type `T` and keeps what came out.
struct OnValue<T, F, R> {
    run: Option<F>,
    result: Option<R>,
    value: PhantomData<fn(T)>,
}

impl<T, F, R> OnValue<T, F, R> {
    fn new(run: F) -> Self {
        Self {
            run: Some(run),
            result: None,
            value: PhantomData,
        }
    }

    fn result(self) -> R {
        self.result.unwrap_or_else(|| fail_value_type::<T>())
    }
}

impl<T: 'static, R, F: FnOnce(&T) -> R> ReadValue for OnValue<T, F, R> {
    fn read(&mut self, value: &dyn Any) {
        if let (Some(run), Some(value)) = (self.run.take(), value.downcast_ref()) {
            self.result = Some(run(value));
        }
    }
}

impl<T: 'static, R, F: FnOnce(&mut T) -> R> UpdateValue for OnValue<T, F, R> {
    fn update(&mut self, value: &mut dyn Any) {
        if let (Some(run), Some(value)) = (self.run.take(), value.downcast_mut()) {
            self.result = Some(run(value));
        }
    }
}

#[inline]
fn typed_owned<T: 'static>(value: Rc<dyn Any>) -> Owned<T> {
    Owned::from_any_rc(value).unwrap_or_else(|| fail_value_type::<Owned<T>>())
}

// Only a debug build names the type: the names of all value types would stay in
// a release.
#[inline]
fn fail_value_type<T>() -> ! {
    fail_value(if cfg!(debug_assertions) {
        std::any::type_name::<T>()
    } else {
        "the one asked for"
    })
}

#[cold]
#[inline(never)]
fn fail_value(expected: &'static str) -> ! {
    panic!("a value slot holds another type than {expected}")
}

pub(super) struct SlotHostStack {
    // True only when the top stacked host differs from `ComposerCore::slots`,
    // so root-host passes avoid borrowing `stack` on every node and group op.
    active_non_default: std::cell::Cell<bool>,
    stack: std::cell::RefCell<Vec<Rc<crate::SlotsHost>>>,
}

impl SlotHostStack {
    pub(super) fn new(stack: Vec<Rc<crate::SlotsHost>>, default: &Rc<crate::SlotsHost>) -> Self {
        let active_non_default = stack.last().is_some_and(|top| !Rc::ptr_eq(top, default));
        Self {
            active_non_default: std::cell::Cell::new(active_non_default),
            stack: std::cell::RefCell::new(stack),
        }
    }

    #[inline]
    pub(super) fn has_stacked(&self) -> bool {
        self.active_non_default.get()
    }

    #[inline]
    pub(super) fn with_active<R>(
        &self,
        default: &Rc<crate::SlotsHost>,
        f: impl FnOnce(&crate::SlotsHost) -> R,
    ) -> R {
        let hosts;
        let host: &crate::SlotsHost = if !self.active_non_default.get() {
            default
        } else {
            hosts = self.stack.borrow();
            hosts.last().unwrap_or(default)
        };
        f(host)
    }

    pub(super) fn active_cloned(&self, default: &Rc<crate::SlotsHost>) -> Rc<crate::SlotsHost> {
        if !self.active_non_default.get() {
            return Rc::clone(default);
        }
        self.stack
            .borrow()
            .last()
            .cloned()
            .unwrap_or_else(|| Rc::clone(default))
    }

    #[cold]
    #[inline(never)]
    pub(super) fn find_weak_by_key(&self, key: usize) -> Option<std::rc::Weak<crate::SlotsHost>> {
        self.stack
            .borrow()
            .iter()
            .rev()
            .find(|host| host.storage_key() == key)
            .map(Rc::downgrade)
    }

    pub(super) fn push(&self, host: Rc<crate::SlotsHost>, default: &Rc<crate::SlotsHost>) {
        let mut stack = self.stack.borrow_mut();
        if let Some(parent) = stack.last()
            && !Rc::ptr_eq(parent, &host)
        {
            parent.note_nested_host(&host);
        }
        self.active_non_default.set(!Rc::ptr_eq(&host, default));
        stack.push(host);
    }

    pub(super) fn pop(&self, default: &Rc<crate::SlotsHost>) -> Option<Rc<crate::SlotsHost>> {
        let mut stack = self.stack.borrow_mut();
        let popped = stack.pop();
        self.active_non_default
            .set(stack.last().is_some_and(|top| !Rc::ptr_eq(top, default)));
        popped
    }

    pub(super) fn clear_mut(&mut self) {
        self.stack.get_mut().clear();
        self.active_non_default.set(false);
    }

    pub(super) fn take_mut(&mut self) -> Vec<Rc<crate::SlotsHost>> {
        self.active_non_default.set(false);
        std::mem::take(self.stack.get_mut())
    }
}
