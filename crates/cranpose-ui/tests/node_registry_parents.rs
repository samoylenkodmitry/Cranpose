// Behavioral integration tests for parent-chain tracking in the layout node
// registry across nested providers, dynamic subtree insertion/removal, and
// sibling reordering.

use std::{cell::Cell, rc::Rc};

use cranpose_core::MutableState;
use cranpose_ui::{
    Box, BoxSpec, Column, ColumnSpec, Modifier, ModifierLocalKey, run_test_composition,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Capture {
    Record,
    Ignore,
}

fn render_consumer(key: ModifierLocalKey<u32>, seen: Rc<Cell<u32>>, capture: Capture) {
    Box(
        Modifier::empty().modifier_local_consumer(move |scope| {
            if capture == Capture::Record {
                seen.set(*scope.get(&key));
            }
        }),
        BoxSpec::default(),
        || {},
    );
}

fn render_keyed_providers(key: &ModifierLocalKey<u32>, seen: &Rc<Cell<u32>>) {
    for i in 0..32u32 {
        let key = key.clone();
        let seen = Rc::clone(seen);
        cranpose_core::key(i, move || {
            let key = key.clone();
            let seen = Rc::clone(&seen);
            let capture = if i == 31 {
                Capture::Record
            } else {
                Capture::Ignore
            };
            Box(
                Modifier::empty().modifier_local_provider(key.clone(), move || 100 + i),
                BoxSpec::default(),
                move || render_consumer(key.clone(), Rc::clone(&seen), capture),
            );
        });
    }
}

fn render_inner_mode(mode: u8, key: ModifierLocalKey<u32>, seen: Rc<Cell<u32>>) {
    match mode {
        0 => {
            Box(
                Modifier::empty().modifier_local_provider(key.clone(), || 20u32),
                BoxSpec::default(),
                move || render_consumer(key.clone(), Rc::clone(&seen), Capture::Record),
            );
        }
        1 => render_consumer(key, seen, Capture::Record),
        _ => render_keyed_providers(&key, &seen),
    }
}

#[test]
fn modifier_local_parent_chain_survives_dynamic_insert_remove_and_reparent() {
    let key = ModifierLocalKey::new(|| 0u32);
    let seen: Rc<Cell<u32>> = Rc::new(Cell::new(0));
    let mode_slot: Rc<Cell<Option<MutableState<u8>>>> = Rc::default();
    let mode_handle = Rc::clone(&mode_slot);
    let seen_handle = Rc::clone(&seen);

    let mut composition = run_test_composition(move || {
        let mode = cranpose_core::remember(|| cranpose_core::mutableStateOf(0u8)).with(|s| *s);
        mode_handle.set(Some(mode));
        let current = mode.value();
        let key = key.clone();
        let seen = Rc::clone(&seen_handle);
        Column(Modifier::empty(), ColumnSpec::default(), move || {
            let key = key.clone();
            let seen = Rc::clone(&seen);
            Box(
                Modifier::empty().modifier_local_provider(key.clone(), || 10u32),
                BoxSpec::default(),
                move || render_inner_mode(current, key.clone(), Rc::clone(&seen)),
            );
        });
    });

    assert_eq!(seen.get(), 20);
    let mode = mode_slot.get().expect("mode state");

    mode.set(1);
    while composition.process_invalid_scopes().expect("recompose") {}
    assert_eq!(seen.get(), 10);

    mode.set(2);
    while composition.process_invalid_scopes().expect("recompose") {}
    assert_eq!(seen.get(), 131);

    mode.set(0);
    while composition.process_invalid_scopes().expect("recompose") {}
    assert_eq!(seen.get(), 20);
}
