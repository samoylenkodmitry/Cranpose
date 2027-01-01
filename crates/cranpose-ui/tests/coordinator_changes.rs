// A node whose layout modifiers come and go across recompositions: its
// chain of coordinators goes from one to a list of more, to one of another
// kind, to none and back, and it lays out as a fresh composition of each
// chain does.

use std::{cell::Cell, rc::Rc};

use cranpose_core::MutableState;
use cranpose_ui::{Box, BoxSpec, Column, ColumnSpec, LayoutTree, Modifier, Size, Text, TextStyle};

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

fn empty_start_modifier(step: usize) -> Modifier {
    match step {
        0 => Modifier::empty(),
        1 => Modifier::empty().padding(4.0),
        2 => Modifier::empty().padding(8.0),
        3 => Modifier::empty().size_points(60.0, 32.0).padding(4.0),
        4 => Modifier::empty().offset(3.0, 5.0).size_points(48.0, 24.0),
        _ => Modifier::empty(),
    }
}

fn empty_start_screen(step: usize) {
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        Box(
            empty_start_modifier(step).content_description("empty_start"),
            BoxSpec::default(),
            || {
                Box(
                    Modifier::empty()
                        .size_points(12.0, 10.0)
                        .content_description("leaf_box"),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
        let text_mod = if step.is_multiple_of(2) {
            Modifier::empty()
        } else {
            Modifier::empty().padding(5.0)
        };
        let label = if step < 3 { "00123" } else { "999" };
        Text(
            label,
            text_mod.content_description("leaf_text"),
            TextStyle::default(),
        );
    });
}

#[test]
fn fresh_empty_packed_and_text_nodes_match_fresh_layout_across_updates() {
    let slot: Rc<Cell<Option<MutableState<usize>>>> = Rc::new(Cell::new(None));
    let states = Rc::clone(&slot);
    let mut composition = cranpose_ui::run_test_composition(move || {
        let step = cranpose_core::rememberMutableStateOf(|| 0_usize);
        states.set(Some(step));
        empty_start_screen(step.get());
    });
    let initial = layout_composition(&mut composition, VIEWPORT);
    let mut initial_fresh = cranpose_ui::run_test_composition(|| empty_start_screen(0));
    let initial_fresh = layout_composition(&mut initial_fresh, VIEWPORT);
    for tag in ["empty_start", "leaf_box", "leaf_text"] {
        assert_eq!(
            rect(&initial, tag),
            rect(&initial_fresh, tag),
            "{tag} at initial step 0"
        );
    }

    let step = slot.take().expect("step state");
    for next in [1, 2, 3, 4, 5, 1, 0] {
        step.set(next);
        while composition.process_invalid_scopes().expect("recompose") {}
        let layout = layout_composition(&mut composition, VIEWPORT);
        let mut fresh = cranpose_ui::run_test_composition(move || empty_start_screen(next));
        let fresh = layout_composition(&mut fresh, VIEWPORT);
        for tag in ["empty_start", "leaf_box", "leaf_text"] {
            assert_eq!(
                rect(&layout, tag),
                rect(&fresh, tag),
                "{tag} at step {next}"
            );
        }
    }
}
