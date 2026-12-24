// The policy of a subcompose layout may measure a child and place it no
// longer, as a lazy list measures ahead. The scene drops the child, and the
// child comes back with its next placement.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, SlotId, rememberMutableStateOf};
use cranpose_ui::{
    Box, BoxSpec, LayoutTree, MeasureResult, Modifier, Placement, Size, SubcomposeLayout,
    SubcomposeMeasureScope, TestComposition,
};

use crate::text_measured_layout_integration::layout_composition;

// Whether the policy places the first child, and that child's width.
type States = (MutableState<bool>, MutableState<f32>);

fn lay_out(composition: &mut TestComposition) -> LayoutTree {
    while composition.process_invalid_scopes().expect("recompose") {}
    layout_composition(composition, Size::new(200.0, 100.0))
}

fn child_widths(layout: &LayoutTree) -> Vec<f32> {
    let children = &layout.root().children;
    children.iter().map(|child| child.rect.width).collect()
}

#[test]
fn a_measured_child_that_the_policy_leaves_out_leaves_the_scene() {
    for new_width in [10.0, 20.0] {
        let slot: Rc<Cell<Option<States>>> = Rc::default();
        let kept = Rc::clone(&slot);
        let mut composition = cranpose_ui::run_test_composition(move || {
            let placed = rememberMutableStateOf(|| true);
            let width = rememberMutableStateOf(|| 10.0);
            kept.set(Some((placed, width)));
            SubcomposeLayout(Modifier::empty(), move |scope, constraints| {
                let placed = placed.get();
                let children = scope.subcompose(SlotId::new(0), 0u32, move || {
                    for width in [width.get(), 30.0] {
                        Box(
                            Modifier::empty().size_points(width, 10.0),
                            BoxSpec::default(),
                            || {},
                        );
                    }
                });
                let mut placements = Vec::new();
                for (index, &child) in children.iter().enumerate() {
                    let child = scope.measure(child, constraints.loosen());
                    if placed || index == 1 {
                        placements.push(Placement::new(child.node_id(), 0.0, 0.0, 0.0));
                    }
                }
                MeasureResult::new(Size::new(100.0, 50.0), placements)
            });
        });
        let layout = lay_out(&mut composition);
        assert_eq!(child_widths(&layout), [10.0, 30.0]);
        let left_out = layout.root().children[0].node_id;
        let (placed, width) = slot.take().expect("the states");

        placed.set(false);
        width.set(new_width);
        cranpose_ui::take_geometry_scene_nodes();
        assert_eq!(child_widths(&lay_out(&mut composition)), [30.0]);
        let unplaced = cranpose_ui::take_geometry_scene_nodes().unplaced;
        assert_eq!(unplaced, [left_out], "a width of {new_width}");

        lay_out(&mut composition);
        let unplaced = cranpose_ui::take_geometry_scene_nodes().unplaced;
        assert!(unplaced.is_empty(), "the scene hears of it once");

        placed.set(true);
        assert_eq!(child_widths(&lay_out(&mut composition)), [new_width, 30.0]);
    }
}
