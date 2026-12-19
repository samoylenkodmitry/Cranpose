// A layout keeps its measurement while its constraints stay inside its hold,
// for each hold that names a range of max sizes: on the width, on the
// height, on both, or on the width with a min below the size. The parent
// gives the layout mins above zero, so a hold that reads its min wrong keeps
// nothing.

use std::{cell::Cell, rc::Rc};

use cranpose_ui::{Constraints, Modifier, Size};
use cranpose_ui_layout::{
    AxisHold, BoundRange, ConstraintsHold, MeasurableRef, Measurables, MeasurePolicy, MeasureScope,
    Placement,
};

use crate::text_measured_layout_integration::layout_composition;

const VIEWPORT: Size = Size {
    width: 300.0,
    height: 200.0,
};
const LEAF: Size = Size {
    width: 40.0,
    height: 20.0,
};
const LEAF_MIN: Size = Size {
    width: 30.0,
    height: 10.0,
};
const WIDTH_RANGE: BoundRange = BoundRange {
    low: 50.0,
    high: 150.0,
};
const HEIGHT_RANGE: BoundRange = BoundRange {
    low: 30.0,
    high: 90.0,
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Form {
    WidthRange,
    HeightRange,
    BothRanges,
    WidthRangeMinBelowSize,
}

impl Form {
    fn hold(self) -> ConstraintsHold {
        let ranged = |min: f32, max: BoundRange| AxisHold {
            min: BoundRange::up_to(min),
            max,
        };
        let (width, height) = match self {
            Self::WidthRange => (
                ranged(LEAF.width, WIDTH_RANGE),
                AxisHold::sized(LEAF.height),
            ),
            Self::HeightRange => (
                AxisHold::sized(LEAF.width),
                ranged(LEAF.height, HEIGHT_RANGE),
            ),
            Self::BothRanges => (
                ranged(LEAF.width, WIDTH_RANGE),
                ranged(LEAF.height, HEIGHT_RANGE),
            ),
            Self::WidthRangeMinBelowSize => {
                (ranged(35.0, WIDTH_RANGE), AxisHold::sized(LEAF.height))
            }
        };
        ConstraintsHold { width, height }
    }
}

// A leaf of `LEAF` size whose measure holds as its form says, for the
// constraints that hold allows.
#[derive(Clone)]
struct Leaf {
    form: Form,
    runs: Rc<Cell<usize>>,
}

impl PartialEq for Leaf {
    fn eq(&self, other: &Self) -> bool {
        self.form == other.form && Rc::ptr_eq(&self.runs, &other.runs)
    }
}

impl MeasurePolicy for Leaf {
    fn measure(
        &self,
        _: &dyn MeasureScope,
        _: Measurables<'_>,
        constraints: Constraints,
    ) -> cranpose_ui::MeasureResult {
        self.runs.set(self.runs.get() + 1);
        let (width, height) = constraints.constrain(LEAF.width, LEAF.height);
        cranpose_ui::MeasureResult::new(Size::new(width, height), Vec::new())
    }

    fn measure_hold(
        &self,
        _: Measurables<'_>,
        constraints: Constraints,
        size: Size,
    ) -> Option<ConstraintsHold> {
        let hold = self.form.hold();
        (size == LEAF && hold.contains(constraints)).then_some(hold)
    }

    fn min_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        LEAF.width
    }

    fn max_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        LEAF.width
    }

    fn min_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        LEAF.height
    }

    fn max_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        LEAF.height
    }
}

// Measures its child with `LEAF_MIN` for the mins and its own maxes.
#[derive(Clone, PartialEq)]
struct Parent;

impl MeasurePolicy for Parent {
    fn measure(
        &self,
        _: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
    ) -> cranpose_ui::MeasureResult {
        let child = Constraints {
            min_width: LEAF_MIN.width,
            max_width: constraints.max_width,
            min_height: LEAF_MIN.height,
            max_height: constraints.max_height,
        };
        let placements = measurables
            .iter()
            .map(|measurable| Placement::new(measurable.measure(child).node_id(), 0.0, 0.0, 0.0))
            .collect();
        cranpose_ui::MeasureResult::new(
            Size::new(constraints.max_width, constraints.max_height),
            placements,
        )
    }

    fn min_intrinsic_width(&self, measurables: Measurables<'_>, height: f32) -> f32 {
        widest(measurables, |child| child.min_intrinsic_width(height))
    }

    fn max_intrinsic_width(&self, measurables: Measurables<'_>, height: f32) -> f32 {
        widest(measurables, |child| child.max_intrinsic_width(height))
    }

    fn min_intrinsic_height(&self, measurables: Measurables<'_>, width: f32) -> f32 {
        widest(measurables, |child| child.min_intrinsic_height(width))
    }

    fn max_intrinsic_height(&self, measurables: Measurables<'_>, width: f32) -> f32 {
        widest(measurables, |child| child.max_intrinsic_height(width))
    }
}

// The largest intrinsic size of the children, which the parent places at
// one corner.
fn widest(measurables: Measurables<'_>, size: impl Fn(MeasurableRef<'_>) -> f32) -> f32 {
    measurables.iter().map(size).fold(0.0, f32::max)
}

// Lays the leaf out in a parent of each size of `steps` in turn and checks
// the leaf's measures so far against the count each step gives: the first
// difference, if any.
fn measures_as_its_hold_says(form: Form, steps: &[(Size, usize)]) -> Option<String> {
    let runs = Rc::new(Cell::new(0));
    let leaf = Leaf {
        form,
        runs: Rc::clone(&runs),
    };
    let state = Rc::new(Cell::new(None));
    let slot = Rc::clone(&state);
    let first = steps[0].0;
    let mut composition = cranpose_ui::run_test_composition(move || {
        let size = cranpose_core::rememberMutableStateOf(|| first);
        slot.set(Some(size));
        let parent_size = size.get();
        let leaf = leaf.clone();
        cranpose_ui::Layout(
            Modifier::empty().size_points(parent_size.width, parent_size.height),
            Parent,
            move || {
                cranpose_ui::Layout(Modifier::empty(), leaf.clone(), || {});
            },
        );
    });
    let size = state.get().expect("size state");
    for &(value, measures) in steps {
        size.set(value);
        while composition.process_invalid_scopes().expect("recompose") {}
        layout_composition(&mut composition, VIEWPORT);
        if runs.get() != measures {
            return Some(format!(
                "{form:?} at {value:?}: {} measures, not {measures}",
                runs.get()
            ));
        }
    }
    None
}

#[test]
fn a_hold_with_a_range_of_maxes_keeps_its_measurement_inside_the_range() {
    let steps = [
        (Size::new(100.0, 60.0), 1),
        (Size::new(120.0, 70.0), 1),
        (Size::new(160.0, 95.0), 2),
        (Size::new(120.0, 70.0), 3),
        (Size::new(130.0, 80.0), 3),
    ];
    let differences: Vec<String> = [
        Form::WidthRange,
        Form::HeightRange,
        Form::BothRanges,
        Form::WidthRangeMinBelowSize,
    ]
    .into_iter()
    .filter_map(|form| measures_as_its_hold_says(form, &steps))
    .collect();
    assert_eq!(differences, Vec::<String>::new());
}
