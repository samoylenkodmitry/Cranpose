use std::{cell::Cell, rc::Rc};

use cranpose_core::MutableState;
use cranpose_ui::{Box, BoxSpec, LayoutTree, Modifier, Size};

use crate::{directional_layout::tagged, text_measured_layout_integration::layout_composition};

const VIEWPORT: Size = Size {
    width: 240.0,
    height: 160.0,
};

fn direct_modifier(kind: usize) -> Modifier {
    match kind {
        0 => Modifier::empty().size_points(80.0, 50.0),
        1 => Modifier::empty().width(90.0),
        2 => Modifier::empty().height(60.0),
        3 => Modifier::empty().padding(6.0),
        4 => Modifier::empty().padding_symmetric(10.0, 4.0),
        5 => Modifier::empty().fill_max_size(),
        6 => Modifier::empty().fill_max_width_fraction(0.5),
        _ => Modifier::empty().fill_max_height_fraction(0.75),
    }
}

fn rect_of(layout: &LayoutTree, tag: &str) -> (f32, f32, f32, f32) {
    let rect = tagged(layout.root(), tag).rect;
    (rect.x, rect.y, rect.width, rect.height)
}

fn emit_outer_with_inner(outer_modifier: Modifier, inner_w: f32, inner_h: f32) {
    Box(
        outer_modifier.content_description("outer"),
        BoxSpec::default(),
        move || {
            Box(
                Modifier::empty()
                    .size_points(inner_w, inner_h)
                    .content_description("inner"),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

fn layout_for(modifier: Modifier, inner_w: f32, inner_h: f32) -> LayoutTree {
    let mut comp = cranpose_ui::run_test_composition(move || {
        emit_outer_with_inner(modifier.clone(), inner_w, inner_h);
    });
    layout_composition(&mut comp, VIEWPORT)
}

#[test]
fn direct_pair_modifier_combinations_match_general_chain_layout() {
    for first in 0..8 {
        for second in 0..8 {
            let pair_mod = direct_modifier(first).then(direct_modifier(second));
            // Appending a zero offset keeps geometry identical while forcing the general chain.
            let control_mod = direct_modifier(first)
                .then(direct_modifier(second))
                .offset(0.0, 0.0);

            let pair_tree = layout_for(pair_mod, 18.0, 12.0);
            let control_tree = layout_for(control_mod, 18.0, 12.0);

            for tag in ["outer", "inner"] {
                assert_eq!(
                    rect_of(&pair_tree, tag),
                    rect_of(&control_tree, tag),
                    "{tag} geometry mismatch for pair ({first}, {second})"
                );
            }
        }
    }
}

#[test]
fn direct_pair_updates_in_place_and_transitions_cleanly() {
    let step_slot: Rc<Cell<Option<MutableState<usize>>>> = Rc::new(Cell::new(None));
    let slot_for_ui = Rc::clone(&step_slot);

    let chain_for = |step: usize| match step {
        0 => Modifier::empty().size_points(80.0, 40.0).padding(4.0),
        1 => Modifier::empty().size_points(100.0, 60.0).padding(8.0),
        2 => Modifier::empty().padding_symmetric(12.0, 6.0).width(96.0),
        3 => Modifier::empty()
            .size_points(90.0, 50.0)
            .padding(5.0)
            .offset(3.0, 2.0),
        4 => Modifier::empty().fill_max_width_fraction(0.5).padding(6.0),
        5 => Modifier::empty().size_points(70.0, 30.0),
        _ => Modifier::empty(),
    };

    let mut comp = cranpose_ui::run_test_composition(move || {
        let step = cranpose_core::rememberMutableStateOf(|| 0usize);
        slot_for_ui.set(Some(step));
        emit_outer_with_inner(chain_for(step.get()), 14.0, 10.0);
    });
    layout_composition(&mut comp, VIEWPORT);

    let step = step_slot.take().expect("step state");
    for next in [1, 2, 3, 4, 5, 6, 0, 1] {
        step.set(next);
        while comp
            .process_invalid_scopes()
            .expect("recompose for direct pair transition")
        {}
        let updated = layout_composition(&mut comp, VIEWPORT);
        let fresh = layout_for(chain_for(next), 14.0, 10.0);
        for tag in ["outer", "inner"] {
            assert_eq!(
                rect_of(&updated, tag),
                rect_of(&fresh, tag),
                "{tag} mismatch after transitioning to step {next}"
            );
        }
    }
}
