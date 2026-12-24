// A layout modifier may measure its content more than once. The children
// stand where the last measure puts them, and a child that ends where it was
// is not drawn again.

use std::{cell::Cell, rc::Rc};

use cranpose_core::MutableState;
use cranpose_ui::{
    Box, BoxSpec, Layout, LayoutModifierMeasureResult, LayoutTree, Modifier, Row, RowSpec, Size,
    TestComposition,
};
use cranpose_ui_layout::{
    AlignmentLines, Constraints, Measurables, MeasurePolicy, MeasureResult, MeasureScope,
    Placement, VerticalAlignment,
};

use crate::{directional_layout::tagged, text_measured_layout_integration::layout_composition};

const VIEWPORT: Size = Size {
    width: 200.0,
    height: 100.0,
};

type LastMeasure = Rc<Cell<Option<MutableState<(f32, u32)>>>>;

fn tile(tag: &'static str) {
    Box(
        Modifier::empty()
            .size_points(10.0, 10.0)
            .content_description(tag),
        BoxSpec::default(),
        || {},
    );
}

// Places the first child at the start and the second at the end.
#[derive(Clone, Copy, PartialEq)]
struct Ends;

impl MeasurePolicy for Ends {
    fn measure(
        &self,
        _: &dyn MeasureScope,
        children: Measurables<'_>,
        constraints: Constraints,
    ) -> MeasureResult {
        let width = constraints.max_width;
        let mut placements = Vec::new();
        for (index, child) in children.iter().enumerate() {
            let child = child.measure(constraints.loosen());
            let x = if index == 0 {
                0.0
            } else {
                width - child.width()
            };
            placements.push(Placement::new(child.node_id(), x, 0.0, 0.0));
        }
        MeasureResult::new(Size::new(width, 10.0), placements)
    }

    fn min_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        20.0
    }

    fn max_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        20.0
    }

    fn min_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        10.0
    }

    fn max_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        10.0
    }
}

fn lay_out(composition: &mut TestComposition) -> LayoutTree {
    while composition.process_invalid_scopes().expect("recompose") {}
    layout_composition(composition, VIEWPORT)
}

fn left(layout: &LayoutTree, tag: &str) -> f32 {
    tagged(layout.root(), tag).rect.x
}

#[test]
fn children_of_content_measured_twice_move_only_where_the_last_measure_moves_them() {
    for first in [100.0, 60.0] {
        let slot = LastMeasure::default();
        let states = Rc::clone(&slot);
        let mut composition = cranpose_ui::run_test_composition(move || {
            let last = cranpose_core::rememberMutableStateOf(|| (60.0, 0));
            states.set(Some(last));
            Layout(
                Modifier::empty().layout(move |_, content, _| {
                    let (last, _) = last.get();
                    content.measure(Constraints::loose(first, 20.0));
                    content.measure(Constraints::loose(last, 20.0));
                    LayoutModifierMeasureResult::with_size(Size::new(100.0, 20.0))
                }),
                Ends,
                || {
                    tile("start");
                    tile("end");
                },
            );
        });
        let layout = lay_out(&mut composition);
        assert_eq!((left(&layout, "start"), left(&layout, "end")), (0.0, 50.0));
        let last = slot.take().expect("the state");
        cranpose_ui::take_geometry_scene_nodes();

        last.set((60.0, 1));
        let layout = lay_out(&mut composition);
        assert_eq!((left(&layout, "start"), left(&layout, "end")), (0.0, 50.0));
        let drawn = cranpose_ui::take_geometry_scene_nodes();
        assert!(
            drawn.is_empty(),
            "measured at {first} and at the same width: {drawn:?}"
        );

        last.set((40.0, 1));
        let layout = lay_out(&mut composition);
        assert_eq!((left(&layout, "start"), left(&layout, "end")), (0.0, 30.0));
        let drawn = cranpose_ui::take_geometry_scene_nodes();
        let [start, end] = ["start", "end"].map(|tag| tagged(layout.root(), tag).node_id);
        let moved: Vec<_> = drawn.moved.iter().map(|moved| moved.node).collect();
        assert_eq!(moved, [end], "only the end moves");
        assert!(!drawn.reshaped.contains(&start) && !drawn.reshaped.contains(&end));
        assert!(drawn.unplaced.is_empty());
    }
}

// Measures its children and places only the first.
#[derive(Clone, Copy, PartialEq)]
struct FirstOnly;

impl MeasurePolicy for FirstOnly {
    fn measure(
        &self,
        _: &dyn MeasureScope,
        children: Measurables<'_>,
        constraints: Constraints,
    ) -> MeasureResult {
        let mut placements = Vec::new();
        for (index, child) in children.iter().enumerate() {
            let child = child.measure(constraints.loosen());
            if index == 0 {
                placements.push(Placement::new(child.node_id(), 0.0, 0.0, 0.0));
            }
        }
        MeasureResult::new(Size::new(10.0, 10.0), placements)
    }

    fn min_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        10.0
    }

    fn max_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        10.0
    }

    fn min_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        10.0
    }

    fn max_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        10.0
    }
}

// A leaf of 10 by 30 with a baseline at 25.
#[derive(Clone, Copy, PartialEq)]
struct Lined;

impl MeasurePolicy for Lined {
    fn measure(&self, _: &dyn MeasureScope, _: Measurables<'_>, _: Constraints) -> MeasureResult {
        MeasureResult::new(Size::new(10.0, 30.0), Vec::new())
            .with_alignment_lines(AlignmentLines::new(Some(25.0), Some(25.0)))
    }

    fn min_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        10.0
    }

    fn max_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        10.0
    }

    fn min_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        30.0
    }

    fn max_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        30.0
    }
}

// As in Compose, a parent has the baselines of the children that it placed.
#[test]
fn a_child_without_a_place_gives_its_parent_no_baseline() {
    let mut composition = cranpose_ui::run_test_composition(|| {
        Row(
            Modifier::empty(),
            RowSpec::default().vertical_alignment(VerticalAlignment::Top),
            || {
                Layout(Modifier::empty().align_by_baseline(), Lined, || {});
                Layout(
                    Modifier::empty()
                        .align_by_baseline()
                        .content_description("parent"),
                    FirstOnly,
                    || {
                        tile("placed");
                        Layout(Modifier::empty(), Lined, || {});
                    },
                );
            },
        );
    });
    let layout = lay_out(&mut composition);
    assert_eq!(tagged(layout.root(), "parent").rect.y, 0.0);
}
