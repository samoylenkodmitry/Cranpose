use std::{cell::RefCell, rc::Rc};

use cranpose_core::MutableState;
use cranpose_ui::{
    BoxSpec, Constraints, Layout, MeasureResult, Modifier, TestComposition, run_test_composition,
};
use cranpose_ui_graphics::{Color, Size};
use cranpose_ui_layout::{Measurables, MeasurePolicy, MeasureScope, Placement};

use crate::scene_probe::{initial_graph, solid_rect_colors, update_scene};

// The side of the stack the squares make.
const STACK: f32 = 40.0;

const VIEWPORT: Size = Size {
    width: 100.0,
    height: 100.0,
};

// Measures the children at the indices below `measured` that `skip` leaves
// out, and places each at the origin, where they cover one another.
#[derive(Clone, PartialEq)]
struct Stacked {
    measured: usize,
    skip: usize,
}

impl MeasurePolicy for Stacked {
    fn measure(
        &self,
        _: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
    ) -> MeasureResult {
        let placements = measurables
            .iter()
            .enumerate()
            .filter(|&(index, _)| index < self.measured && index != self.skip)
            .map(|(_, child)| Placement::new(child.measure(constraints).node_id(), 0.0, 0.0, 0.0))
            .collect();
        MeasureResult::new(Size::new(STACK, STACK), placements)
    }

    fn min_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        STACK
    }

    fn max_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        STACK
    }

    fn min_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        STACK
    }

    fn max_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        STACK
    }
}

// Squares over one another, each with its z index and color: the parent
// measures the ones `policy` picks, `first` at the start. `tint` colors the
// second square.
fn stacked_squares(
    first: Stacked,
    policy: Rc<RefCell<Option<MutableState<Stacked>>>>,
    tint: Rc<RefCell<Option<MutableState<Color>>>>,
) -> TestComposition {
    run_test_composition(move || {
        let stacked = cranpose_core::rememberMutableStateOf(|| first.clone());
        let color = cranpose_core::rememberMutableStateOf(|| Color::GREEN);
        *policy.borrow_mut() = Some(stacked);
        *tint.borrow_mut() = Some(color);
        Layout(Modifier::empty(), stacked.get(), move || {
            for (z, color) in [(2.0, Color::RED), (3.0, color.get()), (1.0, Color::BLUE)] {
                cranpose_ui::Box(
                    Modifier::empty()
                        .size(Size::new(20.0, 20.0))
                        .z_index(z)
                        .background(color),
                    BoxSpec::default(),
                    || {},
                );
            }
        });
    })
}

#[test]
fn children_a_parent_leaves_unmeasured_keep_the_z_order_of_the_drawn_ones() {
    let policy = Rc::default();
    let tint = Rc::default();
    let first = Stacked {
        measured: 3,
        skip: 1,
    };
    let mut composition = stacked_squares(first, Rc::clone(&policy), Rc::clone(&tint));
    let root = composition.root().expect("a root");
    let mut scene = initial_graph(&mut composition, root, VIEWPORT);
    assert_eq!(
        solid_rect_colors(&scene),
        [Color::BLUE, Color::RED],
        "the drawn squares paint by z index; the unmeasured one paints nothing"
    );

    let tint = tint.borrow().expect("the tint");
    tint.set(Color::WHITE);
    update_scene(&mut composition, root, VIEWPORT, &mut scene);
    assert_eq!(solid_rect_colors(&scene), [Color::BLUE, Color::RED]);

    let policy = policy.borrow().expect("the policy");
    policy.set(Stacked {
        measured: 3,
        skip: 3,
    });
    update_scene(&mut composition, root, VIEWPORT, &mut scene);
    assert_eq!(
        solid_rect_colors(&scene),
        [Color::BLUE, Color::RED, Color::WHITE],
        "a child measured at last paints the color it took while unmeasured, at its z index"
    );
}
