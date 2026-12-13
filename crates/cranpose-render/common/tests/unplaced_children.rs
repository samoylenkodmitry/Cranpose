use std::{cell::RefCell, rc::Rc};

use cranpose_core::{MutableState, SlotId};
use cranpose_ui::{
    BoxSpec, Constraints, Layout, MeasureResult, Modifier, SubcomposeLayoutScope,
    SubcomposeMeasureScope, TestComposition, run_test_composition,
};
use cranpose_ui_graphics::{Color, Size};
use cranpose_ui_layout::{Measurables, MeasurePolicy, MeasureScope, Placement};

use crate::scene_probe::{initial_graph, solid_rect_colors, update_scene};

// The side of each square.
const SQUARE: f32 = 20.0;

const VIEWPORT: Size = Size {
    width: 100.0,
    height: 100.0,
};

// How a parent treats its children past the first `placed`: it leaves them
// unmeasured, or measures them and places none of them.
#[derive(Clone, Copy, PartialEq)]
enum Rest {
    Unmeasured,
    Measured,
}

// Places its first `placed` children side by side.
#[derive(Clone, Copy, PartialEq)]
struct FirstOnes {
    placed: usize,
    rest: Rest,
}

impl MeasurePolicy for FirstOnes {
    fn measure(
        &self,
        _: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
    ) -> MeasureResult {
        let mut placements = Vec::new();
        for (index, child) in measurables.iter().enumerate() {
            if index < self.placed {
                let placeable = child.measure(constraints);
                placements.push(Placement::new(
                    placeable.node_id(),
                    index as f32 * SQUARE,
                    0.0,
                    0.0,
                ));
            } else if self.rest == Rest::Measured {
                let _measured = child.measure(constraints);
            }
        }
        MeasureResult::new(Size::new(self.width(), SQUARE), placements)
    }

    fn min_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        self.width()
    }

    fn max_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        self.width()
    }

    fn min_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        SQUARE
    }

    fn max_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        SQUARE
    }
}

impl FirstOnes {
    // The width of the squares it places side by side.
    fn width(&self) -> f32 {
        self.placed as f32 * SQUARE
    }
}

// Three colored squares under a parent whose policy `policy` holds.
fn squares(policy: Rc<RefCell<Option<MutableState<FirstOnes>>>>) -> TestComposition {
    run_test_composition(move || {
        let first_ones = cranpose_core::rememberMutableStateOf(|| FirstOnes {
            placed: 3,
            rest: Rest::Unmeasured,
        });
        *policy.borrow_mut() = Some(first_ones);
        Layout(Modifier::empty(), first_ones.get(), || {
            for color in [Color::RED, Color::GREEN, Color::BLUE] {
                cranpose_ui::Box(
                    Modifier::empty()
                        .size(Size::new(SQUARE, SQUARE))
                        .background(color),
                    BoxSpec::default(),
                    || {},
                );
            }
        });
    })
}

// The squares drawn after the parent switches to `then`, and after it
// switches back to placing every child.
fn drawn_after(then: FirstOnes) -> (Vec<Color>, Vec<Color>) {
    let policy = Rc::default();
    let mut composition = squares(Rc::clone(&policy));
    let root = composition.root().expect("a root");
    let mut scene = initial_graph(&mut composition, root, VIEWPORT);
    assert_eq!(
        solid_rect_colors(&scene),
        [Color::RED, Color::GREEN, Color::BLUE],
        "every child draws while placed"
    );
    let policy = policy.borrow().expect("the policy");

    policy.set(then);
    update_scene(&mut composition, root, VIEWPORT, &mut scene);
    let fewer = solid_rect_colors(&scene);

    policy.set(FirstOnes {
        placed: 3,
        rest: Rest::Unmeasured,
    });
    update_scene(&mut composition, root, VIEWPORT, &mut scene);
    (fewer, solid_rect_colors(&scene))
}

#[test]
fn a_child_its_parent_stops_measuring_and_placing_is_drawn_no_more() {
    let (fewer, all) = drawn_after(FirstOnes {
        placed: 1,
        rest: Rest::Unmeasured,
    });
    assert_eq!(fewer, [Color::RED], "only the placed child draws");
    assert_eq!(
        all,
        [Color::RED, Color::GREEN, Color::BLUE],
        "every child draws once placed again"
    );
}

#[test]
fn a_child_its_parent_measures_and_stops_placing_is_drawn_no_more() {
    let (fewer, all) = drawn_after(FirstOnes {
        placed: 1,
        rest: Rest::Measured,
    });
    assert_eq!(fewer, [Color::RED], "only the placed child draws");
    assert_eq!(
        all,
        [Color::RED, Color::GREEN, Color::BLUE],
        "every child draws once placed again"
    );
}

// Three colored squares, each in a slot a subcompose layout composes every
// pass, of which it measures and places the first `placed.get()`.
fn subcomposed_squares(placed: Rc<RefCell<Option<MutableState<usize>>>>) -> TestComposition {
    run_test_composition(move || {
        let count = cranpose_core::rememberMutableStateOf(|| 3_usize);
        *placed.borrow_mut() = Some(count);
        cranpose_ui::SubcomposeLayout(Modifier::empty(), move |scope, constraints| {
            let mut placements = Vec::new();
            for (index, color) in [Color::RED, Color::GREEN, Color::BLUE]
                .into_iter()
                .enumerate()
            {
                let children = scope.subcompose(SlotId::new(index as u64), (), move || {
                    cranpose_ui::Box(
                        Modifier::empty()
                            .size(Size::new(SQUARE, SQUARE))
                            .background(color),
                        BoxSpec::default(),
                        || {},
                    );
                });
                if index < count.get() {
                    let child = scope.measure(children[0], constraints);
                    placements.push(Placement::new(
                        child.node_id(),
                        index as f32 * SQUARE,
                        0.0,
                        0.0,
                    ));
                }
            }
            scope.layout(3.0 * SQUARE, SQUARE, placements)
        });
    })
}

#[test]
fn a_subcomposed_child_its_parent_stops_measuring_and_placing_is_drawn_no_more() {
    let placed = Rc::default();
    let mut composition = subcomposed_squares(Rc::clone(&placed));
    let root = composition.root().expect("a root");
    let mut scene = initial_graph(&mut composition, root, VIEWPORT);
    assert_eq!(
        solid_rect_colors(&scene),
        [Color::RED, Color::GREEN, Color::BLUE],
        "every child draws while placed"
    );
    let placed = placed.borrow().expect("the count");

    placed.set(1);
    update_scene(&mut composition, root, VIEWPORT, &mut scene);
    assert_eq!(
        solid_rect_colors(&scene),
        [Color::RED],
        "only the placed child draws"
    );

    placed.set(3);
    update_scene(&mut composition, root, VIEWPORT, &mut scene);
    assert_eq!(
        solid_rect_colors(&scene),
        [Color::RED, Color::GREEN, Color::BLUE],
        "every child draws while placed"
    );
}
