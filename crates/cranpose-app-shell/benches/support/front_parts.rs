// Parts that come and go before a long run of groups that never change.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, remember, rememberMutableStateOf, with_key};
use cranpose_macros::composable;
use cranpose_ui::{Box, BoxSpec, Modifier, Spacer};

// The cells after the parts, a group and a remembered value each.
const LATER_CELLS: usize = 15_000;

#[composable]
fn LaterCell(index: usize) {
    let _value = remember(|| index);
}

// A group with a remembered value and a node.
#[composable]
fn Part(index: usize) {
    LaterCell(index);
    let _node = Spacer(Modifier::empty());
}

// Composes `parts` parts at every other step, alone.
#[composable]
fn Front(step: MutableState<usize>, parts: usize) {
    if step.get() % 2 == 1 {
        for index in 0..parts {
            with_key(&index, || Part(index));
        }
    }
}

#[composable]
fn LaterCells() {
    for index in 0..LATER_CELLS {
        LaterCell(index);
    }
}

#[composable]
pub(crate) fn FrontPartsRoot(
    handle: Rc<Cell<Option<MutableState<usize>>>>,
    parents: usize,
    parts: usize,
) {
    let step = rememberMutableStateOf(|| 0usize);
    handle.set(Some(step));
    for _ in 0..parents {
        Box(Modifier::empty(), BoxSpec::default(), move || {
            Front(step, parts);
        });
    }
    LaterCells();
}
