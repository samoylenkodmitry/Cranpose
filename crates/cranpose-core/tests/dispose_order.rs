// The order in which a composition lets go of what leaves it: the value that
// was remembered last goes first, and so what a part holds goes before what
// the part around it holds.

use std::{cell::RefCell, rc::Rc};

use cranpose_core::{
    Composition, DisposableEffect, MemoryApplier, MutableState, key, location_key, remember,
};
use cranpose_macros::composable;

type Name = &'static str;

#[derive(Clone, Default)]
struct Log(Rc<RefCell<Vec<Name>>>);

impl PartialEq for Log {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

struct Held {
    name: Name,
    log: Log,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.log.0.borrow_mut().push(self.name);
    }
}

fn effect(log: &Log, name: Name) {
    let log = log.clone();
    DisposableEffect((), move |scope| {
        scope.on_dispose(move || log.0.borrow_mut().push(name))
    });
}

fn held(log: &Log, name: Name) {
    let log = log.clone();
    remember(move || Held { name, log }).with(|_| ());
}

#[composable]
fn Inside(log: Log) {
    held(&log, "inside, value");
    effect(&log, "inside, effect");
}

#[composable]
fn Around(log: Log) {
    held(&log, "around, value");
    effect(&log, "around, first effect");
    Inside(log.clone());
    effect(&log, "around, last effect");
}

#[composable]
fn Screen(shown: MutableState<bool>, log: Log) {
    effect(&log, "screen, effect");
    if shown.get() {
        key(1, || Around(log.clone()));
        key(2, || effect(&log, "sibling, effect"));
    }
}

const PARTS: [Name; 6] = [
    "sibling, effect",
    "around, last effect",
    "inside, effect",
    "inside, value",
    "around, first effect",
    "around, value",
];

fn composed() -> (Composition<MemoryApplier>, MutableState<bool>, Log) {
    let mut composition = Composition::new(MemoryApplier::new());
    let shown = MutableState::with_runtime(true, composition.runtime_handle());
    let log = Log::default();
    let shared = log.clone();
    composition
        .render(location_key(file!(), line!(), column!()), move || {
            Screen(shown, shared.clone());
        })
        .expect("first composition");
    assert!(
        log.0.borrow().is_empty(),
        "nothing leaves in the first pass"
    );
    (composition, shown, log)
}

#[test]
fn parts_that_leave_let_go_of_the_last_value_first() {
    let (mut composition, shown, log) = composed();
    shown.set(false);
    composition.process_invalid_scopes().expect("second pass");
    assert_eq!(*log.0.borrow(), PARTS);
}

#[test]
fn a_composition_that_ends_lets_go_of_the_last_value_first() {
    let (composition, _, log) = composed();
    drop(composition);
    let mut all = PARTS.to_vec();
    all.push("screen, effect");
    assert_eq!(*log.0.borrow(), all);
}
