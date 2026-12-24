use std::rc::Rc;

use super::StateHandleLease;
use crate::thread_state;

struct StateOwnerFrame;

impl Drop for StateOwnerFrame {
    #[inline(never)]
    fn drop(&mut self) {
        thread_state::runtimes(|state| state.state_owners.borrow_mut().pop());
    }
}

// Kotlin frees a state with the object that holds it. Nothing collects here:
// a state without an owner would live as long as the runtime, so whoever
// builds a value owns the states made for it.
pub(crate) fn collecting_states<T>(build: impl FnOnce() -> T) -> (T, Vec<Rc<StateHandleLease>>) {
    let frame = enter_state_owner();
    let value = build();
    let states = leave_state_owner(frame);
    (value, states)
}

// Outside `collecting_states`, so each type it builds makes no thread state
// access of its own.
#[inline(never)]
fn enter_state_owner() -> StateOwnerFrame {
    thread_state::runtimes(|state| state.state_owners.borrow_mut().push(Vec::new()));
    StateOwnerFrame
}

#[inline(never)]
fn leave_state_owner(frame: StateOwnerFrame) -> Vec<Rc<StateHandleLease>> {
    std::mem::forget(frame);
    thread_state::runtimes(|state| state.state_owners.borrow_mut().pop().unwrap_or_default())
}

#[inline(never)]
pub(crate) fn building_owned_value() -> bool {
    thread_state::runtimes(|state| !state.state_owners.borrow().is_empty())
}

pub(super) fn hand_to_current_owner(lease: &Rc<StateHandleLease>) -> bool {
    thread_state::runtimes(|state| match state.state_owners.borrow_mut().last_mut() {
        Some(owner) => {
            owner.push(Rc::clone(lease));
            true
        }
        None => false,
    })
}
