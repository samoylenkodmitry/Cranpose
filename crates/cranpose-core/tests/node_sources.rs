// Leaves from 16 or 256 node sources: the composable macro keys each `let`
// statement by a branch guard of its own, so each leaf comes from a source of
// its own. Every recomposition finds each leaf's node by its source and makes
// no leaf again, however many sources share a slot of the table that finds
// them.

use std::{cell::Cell, hint::black_box};

use cranpose_core::{
    Composition, MemoryApplier, MutableState, Node, NodeId, location_key, with_current_composer,
};

thread_local! {
    static MADE: Cell<usize> = const { Cell::new(0) };
    static RUNS: Cell<usize> = const { Cell::new(0) };
}

struct Leaf;

impl Node for Leaf {}

fn leaf() -> NodeId {
    with_current_composer(|composer| {
        composer.emit_node(|| {
            MADE.with(|made| made.set(made.get() + 1));
            Leaf
        })
    })
}

#[cranpose_macros::composable(no_skip)]
fn SixteenLeaves() -> [NodeId; 16] {
    let l0 = leaf();
    let l1 = leaf();
    let l2 = leaf();
    let l3 = leaf();
    let l4 = leaf();
    let l5 = leaf();
    let l6 = leaf();
    let l7 = leaf();
    let l8 = leaf();
    let l9 = leaf();
    let l10 = leaf();
    let l11 = leaf();
    let l12 = leaf();
    let l13 = leaf();
    let l14 = leaf();
    let l15 = leaf();
    [
        l0, l1, l2, l3, l4, l5, l6, l7, l8, l9, l10, l11, l12, l13, l14, l15,
    ]
}

// Each `let` here keys the guard that the sixteen leaves of its call sit
// under: 256 sources.
#[cranpose_macros::composable(no_skip)]
fn SixteenTimesSixteenLeaves() -> [[NodeId; 16]; 16] {
    let b0 = SixteenLeaves();
    let b1 = SixteenLeaves();
    let b2 = SixteenLeaves();
    let b3 = SixteenLeaves();
    let b4 = SixteenLeaves();
    let b5 = SixteenLeaves();
    let b6 = SixteenLeaves();
    let b7 = SixteenLeaves();
    let b8 = SixteenLeaves();
    let b9 = SixteenLeaves();
    let b10 = SixteenLeaves();
    let b11 = SixteenLeaves();
    let b12 = SixteenLeaves();
    let b13 = SixteenLeaves();
    let b14 = SixteenLeaves();
    let b15 = SixteenLeaves();
    [
        b0, b1, b2, b3, b4, b5, b6, b7, b8, b9, b10, b11, b12, b13, b14, b15,
    ]
}

#[cranpose_macros::composable]
fn Leaves(step: MutableState<u32>, wide: bool) {
    black_box(step.get());
    RUNS.with(|runs| runs.set(runs.get() + 1));
    if wide {
        black_box(SixteenTimesSixteenLeaves());
    } else {
        black_box(SixteenLeaves());
    }
}

// The leaves made by the first composition and by it and three
// recompositions of every leaf, and the times the body ran.
fn leaves_made(wide: bool) -> (usize, usize, usize) {
    MADE.with(|made| made.set(0));
    RUNS.with(|runs| runs.set(0));
    let mut composition = Composition::new(MemoryApplier::new());
    let step = MutableState::with_runtime(0, composition.runtime_handle());
    composition
        .render(location_key(file!(), line!(), column!()), move || {
            Leaves(step, wide);
        })
        .expect("the first composition");
    let first = MADE.with(Cell::get);
    for next in 1..=3 {
        step.set(next);
        while composition.process_invalid_scopes().expect("recomposition") {}
    }
    (first, MADE.with(Cell::get), RUNS.with(Cell::get))
}

#[test]
fn sixteen_sources_make_each_leaf_once() {
    assert_eq!(leaves_made(false), (16, 16, 4));
}

#[test]
fn two_hundred_fifty_six_sources_make_each_leaf_once() {
    assert_eq!(leaves_made(true), (256, 256, 4));
}
