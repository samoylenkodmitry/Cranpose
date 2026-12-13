// A node whose layout modifiers come and go across recompositions: its
// chain of coordinators goes from one to a list of more, to one of another
// kind, to none and back, and it lays out as a fresh composition of each
// chain does.

use std::{cell::Cell, rc::Rc};

use cranpose_core::MutableState;
use cranpose_ui::{Box, BoxSpec, LayoutTree, Modifier, Size};

use crate::{directional_layout::tagged, text_measured_layout_integration::layout_composition};

const VIEWPORT: Size = Size {
    width: 200.0,
    height: 100.0,
};

// The chains the box takes, one a step.
fn chained_modifier(step: usize) -> Modifier {
    match step {
        0 => Modifier::empty().padding(4.0),
        1 => Modifier::empty().padding(4.0).size_points(60.0, 30.0),
        2 => Modifier::empty()
            .size_points(70.0, 40.0)
            .padding(3.0)
            .offset(2.0, 5.0),
        3 => Modifier::empty().size_points(50.0, 20.0),
        4 => Modifier::empty(),
        _ => Modifier::empty().padding(6.0),
    }
}

fn screen(step: usize) {
    Box(
        chained_modifier(step).content_description("chained"),
        BoxSpec::default(),
        || {
            Box(
                Modifier::empty()
                    .size_points(10.0, 8.0)
                    .content_description("inner"),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

fn rect(layout: &LayoutTree, tag: &str) -> (f32, f32, f32, f32) {
    let rect = tagged(layout.root(), tag).rect;
    (rect.x, rect.y, rect.width, rect.height)
}

#[test]
fn a_node_whose_layout_modifiers_come_and_go_lays_out_as_a_fresh_composition_does() {
    let slot: Rc<Cell<Option<MutableState<usize>>>> = Rc::new(Cell::new(None));
    let states = Rc::clone(&slot);
    let mut composition = cranpose_ui::run_test_composition(move || {
        let step = cranpose_core::rememberMutableStateOf(|| 0_usize);
        states.set(Some(step));
        screen(step.get());
    });
    layout_composition(&mut composition, VIEWPORT);
    let step = slot.take().expect("step state");
    for next in [1, 2, 1, 3, 4, 5, 2, 0] {
        step.set(next);
        while composition.process_invalid_scopes().expect("recompose") {}
        let layout = layout_composition(&mut composition, VIEWPORT);
        let mut fresh = cranpose_ui::run_test_composition(move || screen(next));
        let fresh = layout_composition(&mut fresh, VIEWPORT);
        for tag in ["chained", "inner"] {
            assert_eq!(
                rect(&layout, tag),
                rect(&fresh, tag),
                "{tag} at step {next}"
            );
        }
    }
}
