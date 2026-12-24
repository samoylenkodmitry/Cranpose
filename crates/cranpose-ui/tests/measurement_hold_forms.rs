// A layout keeps its measurement while its constraints stay inside its hold
// and measures again outside it, for each hold: of its size, on a range of
// max widths, max heights or both, with a min below the size, or one that
// rounding left beside the constraints of its measure. The first constraints
// have mins of zero or their maxes, for which a node keeps a measurement in
// place, and later ones have other mins. The baselines stay with the
// measurement, whatever room the hold takes. A parent keeps the hold it has
// from its child while the child changes.

use std::{cell::Cell, rc::Rc};

use cranpose_ui::{AlignmentLines, Constraints, Modifier, Size};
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

// The max width beside the hundred of the measure, for which `Rounded` holds.
const ROUNDED_WIDTH: f32 = 100.01;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Form {
    Sized,
    WidthRange,
    HeightRange,
    BothRanges,
    WidthRangeMinBelowSize,
    Rounded,
}

impl Form {
    fn hold(self) -> ConstraintsHold {
        let ranged = |min: f32, max: BoundRange| AxisHold {
            min: BoundRange::up_to(min),
            max,
        };
        let (width, height) = match self {
            Self::Sized => return ConstraintsHold::sized(LEAF.width, LEAF.height),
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
            Self::Rounded => (
                ranged(LEAF.width, BoundRange::exactly(ROUNDED_WIDTH)),
                AxisHold::sized(LEAF.height),
            ),
        };
        ConstraintsHold { width, height }
    }
}

// A leaf of `LEAF` size whose measure holds as its form says. One of
// another `version` is a changed leaf.
#[derive(Clone)]
struct Leaf {
    form: Form,
    lines: AlignmentLines,
    version: u32,
    runs: Rc<Cell<usize>>,
}

impl Leaf {
    fn new(form: Form, lines: AlignmentLines) -> Self {
        Self {
            form,
            lines,
            version: 0,
            runs: Rc::default(),
        }
    }
}

impl PartialEq for Leaf {
    fn eq(&self, other: &Self) -> bool {
        self.form == other.form
            && self.lines == other.lines
            && self.version == other.version
            && Rc::ptr_eq(&self.runs, &other.runs)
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
            .with_alignment_lines(self.lines)
    }

    fn measure_hold(
        &self,
        _: Measurables<'_>,
        constraints: Constraints,
        size: Size,
    ) -> Option<ConstraintsHold> {
        let hold = self.form.hold();
        let holds = self.form == Form::Rounded || hold.contains(constraints);
        (size == LEAF && holds).then_some(hold)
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

// Measures its child under `child` and notes what the child gives it. With
// none it passes its own constraints on and holds as the child does.
#[derive(Clone)]
struct Parent {
    child: Option<Constraints>,
    seen: Rc<Cell<(Size, AlignmentLines)>>,
    runs: Rc<Cell<usize>>,
}

impl Parent {
    fn new(child: Option<Constraints>) -> Self {
        Self {
            child,
            seen: Rc::default(),
            runs: Rc::default(),
        }
    }
}

impl PartialEq for Parent {
    fn eq(&self, other: &Self) -> bool {
        self.child == other.child
            && Rc::ptr_eq(&self.seen, &other.seen)
            && Rc::ptr_eq(&self.runs, &other.runs)
    }
}

impl MeasurePolicy for Parent {
    fn measure(
        &self,
        _: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
    ) -> cranpose_ui::MeasureResult {
        self.runs.set(self.runs.get() + 1);
        let child = self.child.unwrap_or(constraints);
        let mut size = Size::default();
        let placements = measurables
            .iter()
            .map(|measurable| {
                let leaf = measurable.measure(child);
                size = Size::new(leaf.width(), leaf.height());
                self.seen.set((size, leaf.alignment_lines()));
                Placement::new(leaf.node_id(), 0.0, 0.0, 0.0)
            })
            .collect();
        cranpose_ui::MeasureResult::new(size, placements)
    }

    fn measure_hold(
        &self,
        measurables: Measurables<'_>,
        _: Constraints,
        _: Size,
    ) -> Option<ConstraintsHold> {
        let (_, hold) = measurables.iter().next()?.measured_hold()?;
        self.child.is_none().then_some(hold)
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

// The constraints of a child from a min to a max.
fn between(min: Size, max: Size) -> Constraints {
    Constraints {
        min_width: min.width,
        max_width: max.width,
        min_height: min.height,
        max_height: max.height,
    }
}

// Lays the leaf out under each constraints of `steps` in turn and checks what
// its parent sees, and the leaf's measures so far against the count each step
// gives: the first difference, if any.
fn measures_as_its_hold_says(
    form: Form,
    lines: AlignmentLines,
    steps: &[(Constraints, usize)],
) -> Option<String> {
    let leaf = Leaf::new(form, lines);
    let parent = Parent::new(Some(steps[0].0));
    let (runs, seen) = (Rc::clone(&leaf.runs), Rc::clone(&parent.seen));
    let state = Rc::new(Cell::new(None));
    let slot = Rc::clone(&state);
    let mut composition = cranpose_ui::run_test_composition(move || {
        let first = parent.clone();
        let policy = cranpose_core::rememberMutableStateOf(move || first.child);
        slot.set(Some(policy));
        let parent = Parent {
            child: policy.get(),
            ..parent.clone()
        };
        let leaf = leaf.clone();
        cranpose_ui::Layout(Modifier::empty(), parent, move || {
            cranpose_ui::Layout(Modifier::empty(), leaf.clone(), || {});
        });
    });
    let child = state.get().expect("the constraints of the child");
    for &(constraints, measures) in steps {
        child.set(Some(constraints));
        while composition.process_invalid_scopes().expect("recompose") {}
        layout_composition(&mut composition, VIEWPORT);
        let (width, height) = constraints.constrain(LEAF.width, LEAF.height);
        let fresh = (Size::new(width, height), lines);
        if (seen.get(), runs.get()) != (fresh, measures) {
            return Some(format!(
                "{form:?} with {lines:?} under {constraints:?}: {:?} after {} measures, not {fresh:?} after {measures}",
                seen.get(),
                runs.get()
            ));
        }
    }
    None
}

fn differences(forms: &[Form], steps: &[(Constraints, usize)]) -> Vec<String> {
    let two = AlignmentLines::new(Some(12.0), Some(16.0));
    [AlignmentLines::default(), two]
        .into_iter()
        .flat_map(|lines| forms.iter().map(move |&form| (form, lines)))
        .filter_map(|(form, lines)| measures_as_its_hold_says(form, lines, steps))
        .collect()
}

#[test]
fn a_hold_with_a_range_of_maxes_keeps_its_measurement_inside_the_range() {
    let open = |width, height| between(Size::default(), Size::new(width, height));
    let with_mins = |width, height| between(LEAF_MIN, Size::new(width, height));
    let steps = [
        (open(100.0, 60.0), 1),
        (open(120.0, 70.0), 1),
        (with_mins(125.0, 75.0), 1),
        (with_mins(130.0, 80.0), 1),
        (with_mins(160.0, 95.0), 2),
        (open(120.0, 70.0), 3),
        (with_mins(130.0, 80.0), 3),
    ];
    let forms = [
        Form::WidthRange,
        Form::HeightRange,
        Form::BothRanges,
        Form::WidthRangeMinBelowSize,
    ];
    assert_eq!(differences(&forms, &steps), Vec::<String>::new());
}

#[test]
fn a_hold_ends_at_its_min_and_at_its_only_max() {
    let widths = |min: f32, max: f32| between(Size::new(min, 0.0), Size::new(max, 60.0));
    let first = widths(0.0, 100.0);
    for (form, inside, outside) in [
        (Form::Sized, widths(34.0, 100.0), widths(50.0, 100.0)),
        (
            Form::WidthRangeMinBelowSize,
            widths(34.0, 100.0),
            widths(38.0, 100.0),
        ),
        (
            Form::Rounded,
            widths(0.0, ROUNDED_WIDTH),
            widths(0.0, 120.0),
        ),
    ] {
        for steps in [
            &[(first, 1), (outside, 2)][..],
            &[(first, 1), (inside, 1), (outside, 2)],
        ] {
            assert_eq!(differences(&[form], steps), Vec::<String>::new());
        }
    }
}

// The first move of the constraints goes to a parent with a measurement that
// holds for them. The parent then needs its hold for the next one, also after
// its child changed in between.
#[test]
fn a_parent_that_moved_inside_its_hold_keeps_it_while_its_child_changes() {
    let wide = |width: f32| Some(between(LEAF_MIN, Size::new(width, 60.0)));
    let (outer, inner) = (Parent::new(wide(100.0)), Parent::new(None));
    let leaf = Leaf::new(Form::Sized, AlignmentLines::default());
    let (inner_runs, leaf_runs) = (Rc::clone(&inner.runs), Rc::clone(&leaf.runs));
    let states = Rc::new(Cell::new(None));
    let slot = Rc::clone(&states);
    let mut composition = cranpose_ui::run_test_composition(move || {
        let child = cranpose_core::rememberMutableStateOf(move || wide(100.0));
        let version = cranpose_core::rememberMutableStateOf(|| 0);
        slot.set(Some((child, version)));
        let outer = Parent {
            child: child.get(),
            ..outer.clone()
        };
        let (inner, leaf) = (inner.clone(), leaf.clone());
        cranpose_ui::Layout(Modifier::empty(), outer, move || {
            let leaf = leaf.clone();
            cranpose_ui::Layout(Modifier::empty(), inner.clone(), move || {
                let leaf = Leaf {
                    version: version.get(),
                    ..leaf.clone()
                };
                cranpose_ui::Layout(Modifier::empty(), leaf, || {});
            });
        });
    });
    let (child, version) = states.get().expect("the states");
    let mut runs_at = |width: f32, leaf_version: u32| {
        child.set(wide(width));
        version.set(leaf_version);
        while composition.process_invalid_scopes().expect("recompose") {}
        layout_composition(&mut composition, VIEWPORT);
        (inner_runs.get(), leaf_runs.get())
    };
    assert_eq!(runs_at(100.0, 0), (1, 1));
    assert_eq!(runs_at(120.0, 0), (1, 1), "the hold allows 120");
    assert_eq!(runs_at(120.0, 1), (1, 2), "the leaf changed at one size");
    assert_eq!(runs_at(130.0, 1), (1, 2), "the hold allows 130 as before");
}
