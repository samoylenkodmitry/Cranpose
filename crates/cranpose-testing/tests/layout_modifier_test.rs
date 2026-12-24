// `Modifier::layout` measures and places the content it wraps, as Compose's
// `Modifier.layout { measurable, constraints -> }`: its size is what its
// parent lays out, a state it reads measures it again, and intrinsic sizes
// run it on the content's intrinsic sizes.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, rememberMutableStateOf};
use cranpose_testing::{
    create_headless_robot_test,
    robot::{RobotTestRule, TestRenderer},
};
use cranpose_ui::{
    Box, BoxSpec, BoxWithConstraints, Column, ColumnSpec, IntrinsicSize, Layout,
    LayoutModifierMeasureResult, MeasureResult, Modifier, Placement, Row, RowSpec, Size,
};
use cranpose_ui_layout::{Constraints, Measurables, MeasurePolicy, MeasureScope};

// A modifier that adds `extra` around its content's height, half above.
fn taller(modifier: Modifier, extra: impl Fn() -> f32 + 'static) -> Modifier {
    modifier.layout(move |_scope, measurable, constraints| {
        let extra = extra();
        let placeable = measurable.measure(constraints);
        LayoutModifierMeasureResult::new(
            Size::new(placeable.width(), placeable.height() + extra),
            0.0,
            extra / 2.0,
        )
    })
}

fn tagged_box(tag: &'static str, modifier: Modifier) {
    Box(modifier.test_tag(tag), BoxSpec::default(), || {});
}

fn top(robot: &mut RobotTestRule<TestRenderer>, tag: &str) -> Option<f32> {
    robot.find_by_tag(tag).bounds().map(|bounds| bounds.y)
}

#[test]
fn the_parent_lays_out_the_size_the_closure_gives_and_a_read_state_measures_it_again() {
    let extra: Rc<Cell<Option<MutableState<f32>>>> = Rc::default();
    let installed = Rc::clone(&extra);
    let mut robot = create_headless_robot_test(200, 300, move || {
        let state = rememberMutableStateOf(|| 20.0_f32);
        installed.set(Some(state));
        Column(Modifier::empty(), ColumnSpec::default(), move || {
            tagged_box(
                "content",
                taller(Modifier::empty(), move || state.get()).size(Size::new(40.0, 30.0)),
            );
            tagged_box("below", Modifier::empty().size(Size::new(40.0, 10.0)));
        });
    });
    assert_eq!(top(&mut robot, "below"), Some(50.0), "30 high and 20 more");

    extra.get().expect("composed").set(60.0);
    robot.wait_for_idle();
    assert_eq!(top(&mut robot, "below"), Some(90.0), "the new extra counts");
}

#[test]
fn an_intrinsic_height_runs_the_closure_on_the_content_intrinsic_height() {
    let mut robot = create_headless_robot_test(200, 300, || {
        Row(
            Modifier::empty().height_intrinsic(IntrinsicSize::Max),
            RowSpec::default(),
            || {
                tagged_box(
                    "content",
                    taller(Modifier::empty(), || 10.0).size(Size::new(20.0, 30.0)),
                );
                tagged_box("fill", Modifier::empty().width(10.0).fill_max_height());
            },
        );
    });
    assert_eq!(
        robot
            .find_by_tag("fill")
            .bounds()
            .map(|bounds| bounds.height),
        Some(40.0),
        "the row is as high as the content and the 10 the closure adds"
    );
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum HiddenChild {
    // A modifier measured the content twice, and only the first measure saw
    // the child.
    SeenByTheFirstMeasure,
    Measured,
}

// A layout of two children, the second at 20 while the constraints are wide.
#[derive(Clone, Copy, PartialEq)]
struct Shelf(HiddenChild);

impl MeasurePolicy for Shelf {
    fn measure(
        &self,
        _: &dyn MeasureScope,
        children: Measurables<'_>,
        constraints: Constraints,
    ) -> MeasureResult {
        let wide = constraints.max_width >= 80.0;
        let loose = Constraints::loose(constraints.max_width, constraints.max_height);
        let mut placements = Vec::new();
        for (index, child) in children.iter().enumerate() {
            if index == 0 || wide {
                let placeable = child.measure(loose);
                placements.push(Placement::new(
                    placeable.node_id(),
                    20.0 * index as f32,
                    0.0,
                    0.0,
                ));
            } else if matches!(self.0, HiddenChild::Measured) {
                child.measure(loose);
            }
        }
        let (width, height) = constraints.constrain(40.0, 20.0);
        MeasureResult::new(Size::new(width, height), placements)
    }

    fn min_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        40.0
    }

    fn max_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        40.0
    }

    fn min_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        20.0
    }

    fn max_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        20.0
    }
}

// Measures the content under wide constraints while `wide` holds, and under
// narrow ones, after wide ones if `hidden` says so, while it does not.
fn wide_or_narrow(hidden: HiddenChild, wide: MutableState<bool>) -> Modifier {
    Modifier::empty().layout(move |_, content, _| {
        if wide.get() || matches!(hidden, HiddenChild::SeenByTheFirstMeasure) {
            content.measure(Constraints::loose(100.0, 20.0));
        }
        if !wide.get() {
            content.measure(Constraints::loose(40.0, 20.0));
        }
        LayoutModifierMeasureResult::with_size(Size::new(100.0, 20.0))
    })
}

#[test]
fn a_child_that_the_last_measure_does_not_place_leaves_the_screen() {
    for hidden in [HiddenChild::SeenByTheFirstMeasure, HiddenChild::Measured] {
        for subcomposed in [false, true] {
            let slot: Rc<Cell<Option<MutableState<bool>>>> = Rc::default();
            let installed = Rc::clone(&slot);
            let mut robot = create_headless_robot_test(200, 100, move || {
                let wide = rememberMutableStateOf(|| true);
                installed.set(Some(wide));
                Layout(wide_or_narrow(hidden, wide), Shelf(hidden), move || {
                    let size = Modifier::empty().size(Size::new(10.0, 10.0));
                    tagged_box("first", size.clone());
                    if subcomposed {
                        BoxWithConstraints(size.test_tag("second"), |_| {
                            tagged_box("inside", Modifier::empty().size(Size::new(5.0, 5.0)));
                        });
                    } else {
                        Box(size.test_tag("second"), BoxSpec::default(), || {
                            tagged_box("inside", Modifier::empty().size(Size::new(5.0, 5.0)));
                        });
                    }
                });
            });
            let wide = slot.take().expect("composed");
            let case = format!("{hidden:?}, subcomposed: {subcomposed}");
            for shown in [true, false, true, false] {
                wide.set(shown);
                robot.wait_for_idle();
                let expected = shown.then_some(20.0);
                for tag in ["second", "inside"] {
                    let left = robot.find_by_tag(tag).bounds().map(|bounds| bounds.x);
                    assert_eq!(left, expected, "{tag} while shown is {shown}, {case}");
                }
                assert_eq!(top(&mut robot, "first"), Some(0.0), "{case}");
            }
        }
    }
}
