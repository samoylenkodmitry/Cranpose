// Two runs of one scene draw its changed siblings in the same order, so the
// rows, the atlas and the buffers they fill lie alike on every run.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{MutableState, mutableStateOf, remember};
use cranpose_macros::composable;
use cranpose_ui::{Box, BoxSpec, Color, Column, ColumnSpec, Modifier};
use cranpose_ui_graphics::Brush;

mod support;
use support::checking_shell;

const SIBLINGS: usize = 24;

thread_local! {
    static DRAWN: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

// A box that draws `level` and holds one that draws it too: a change of the
// level names both, a record that may hold others and a leaf.
#[composable]
fn Sibling(index: usize, level: MutableState<f32>) {
    let drawn = move |place: usize| {
        Modifier::empty()
            .size_points(4.0, 4.0)
            .draw_behind(move |scope| {
                DRAWN.with_borrow_mut(|drawn| drawn.push(place));
                scope.draw_rect(Brush::solid(Color(level.get(), 0.0, 0.0, 1.0)));
            })
    };
    Box(drawn(index), BoxSpec::default(), move || {
        Box(drawn(index + SIBLINGS), BoxSpec::default(), || {});
    });
}

// The siblings in the order in which they drew their changed level.
fn drawn_after_a_change() -> Vec<usize> {
    let given = Rc::new(Cell::new(None));
    let level = Rc::clone(&given);
    let (mut shell, _) = checking_shell(false, move || {
        let state = remember(|| mutableStateOf(0.25)).with(|state| *state);
        level.set(Some(state));
        Column(Modifier::empty(), ColumnSpec::default(), move || {
            for index in 0..SIBLINGS {
                Sibling(index, state);
            }
        });
    });
    shell.update();
    DRAWN.take();
    let level = given.get().expect("the content composed");
    shell.app_context().enter(|| level.set(0.75));
    shell.update();
    DRAWN.take()
}

#[test]
fn siblings_draw_again_in_one_order_on_every_run() {
    let first = drawn_after_a_change();
    let mut all = first.clone();
    all.sort_unstable();
    assert_eq!(all, (0..SIBLINGS * 2).collect::<Vec<_>>());
    assert_eq!(drawn_after_a_change(), first);
}
