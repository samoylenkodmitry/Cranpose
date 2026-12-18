//! A layout whose measure holds for other constraints keeps its measurement
//! while its parent's constraints stay inside the hold and measures again
//! outside it. A layout whose measure holds for no other constraints
//! measures again for every new constraint. Each frame lays out as a fresh
//! composition of the same state does, for each form a kept measurement
//! takes: with no baseline, one baseline or two, inside no padding, a
//! uniform, uneven or fractional one, or an offset.

use std::{cell::Cell, rc::Rc};

use cranpose_ui::{AlignmentLines, Constraints, LayoutTree, Modifier, Row, RowSpec, Size};
use cranpose_ui_layout::{ConstraintsHold, Measurables, MeasurePolicy, MeasureScope};

use crate::{directional_layout::tagged, text_measured_layout_integration::layout_composition};

const VIEWPORT: Size = Size {
    width: 300.0,
    height: 100.0,
};

const GLYPH: Size = Size {
    width: 40.0,
    height: 20.0,
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Baselines {
    None,
    One,
    Two,
}

impl Baselines {
    fn lines(self) -> AlignmentLines {
        match self {
            Self::None => AlignmentLines::default(),
            Self::One => AlignmentLines::new(Some(12.0), Some(12.0)),
            Self::Two => AlignmentLines::new(Some(12.0), Some(16.0)),
        }
    }
}

/// The modifiers around the glyph.
#[derive(Clone, Copy, Debug)]
enum Outer {
    None,
    Padding,
    UnevenPadding,
    FractionalPadding,
    Offset,
}

impl Outer {
    fn modifier(self) -> Modifier {
        match self {
            Self::None => Modifier::empty(),
            Self::Padding => Modifier::empty().padding(4.0),
            Self::UnevenPadding => Modifier::empty().padding_each(3.0, 5.0, 3.0, 5.0),
            Self::FractionalPadding => Modifier::empty().padding_each(0.3, 0.7, 0.3, 0.7),
            Self::Offset => Modifier::empty().offset(3.0, 2.0),
        }
    }
}

/// A leaf 40 by 20 within its constraints, with the baselines it is given.
/// When `holds`, its measure at that size holds for every constraints that
/// allow the size.
#[derive(Clone)]
struct Glyph {
    baselines: Baselines,
    holds: bool,
    runs: Rc<Cell<usize>>,
}

impl PartialEq for Glyph {
    fn eq(&self, other: &Self) -> bool {
        self.baselines == other.baselines
            && self.holds == other.holds
            && Rc::ptr_eq(&self.runs, &other.runs)
    }
}

impl MeasurePolicy for Glyph {
    fn measure(
        &self,
        _: &dyn MeasureScope,
        _: Measurables<'_>,
        constraints: Constraints,
    ) -> cranpose_ui::MeasureResult {
        self.runs.set(self.runs.get() + 1);
        let (width, height) = constraints.constrain(GLYPH.width, GLYPH.height);
        cranpose_ui::MeasureResult::new(Size::new(width, height), Vec::new())
            .with_alignment_lines(self.baselines.lines())
    }

    fn measure_hold(
        &self,
        _: Measurables<'_>,
        _: Constraints,
        size: Size,
    ) -> Option<ConstraintsHold> {
        (self.holds && size == GLYPH).then(|| ConstraintsHold::sized(size.width, size.height))
    }

    fn min_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        GLYPH.width
    }

    fn max_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        GLYPH.width
    }

    fn min_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        GLYPH.height
    }

    fn max_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        GLYPH.height
    }
}

/// A leaf 10 by 40 with its first baseline at 30, which the row aligns the
/// glyph's first baseline with.
#[derive(Clone, PartialEq)]
struct Marker;

impl MeasurePolicy for Marker {
    fn measure(
        &self,
        _: &dyn MeasureScope,
        _: Measurables<'_>,
        constraints: Constraints,
    ) -> cranpose_ui::MeasureResult {
        let (width, height) = constraints.constrain(10.0, 40.0);
        cranpose_ui::MeasureResult::new(Size::new(width, height), Vec::new())
            .with_alignment_lines(AlignmentLines::new(Some(30.0), Some(30.0)))
    }

    fn min_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        10.0
    }

    fn max_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        10.0
    }

    fn min_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        40.0
    }

    fn max_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        40.0
    }
}

fn screen(glyph: Glyph, outer: Outer, width: f32) {
    Row(
        Modifier::empty()
            .size_points(width, 60.0)
            .content_description("row"),
        RowSpec::default(),
        move || {
            cranpose_ui::Layout(
                outer
                    .modifier()
                    .align_by_baseline()
                    .content_description("glyph"),
                glyph.clone(),
                || {},
            );
            cranpose_ui::Layout(
                Modifier::empty()
                    .align_by_baseline()
                    .content_description("marker"),
                Marker,
                || {},
            );
        },
    );
}

fn rect(layout: &LayoutTree, tag: &str) -> (f32, f32, f32, f32) {
    let rect = tagged(layout.root(), tag).rect;
    (rect.x, rect.y, rect.width, rect.height)
}

/// Lays the glyph out in a row of each width of `steps` in turn and checks
/// each frame against a fresh composition, and the glyph's measures so far
/// against the count each step gives: the first difference, if any.
fn measures_as_its_hold_says(
    baselines: Baselines,
    outer: Outer,
    holds: bool,
    steps: &[(f32, usize)],
) -> Option<String> {
    let runs = Rc::new(Cell::new(0));
    let glyph = Glyph {
        baselines,
        holds,
        runs: Rc::clone(&runs),
    };
    let state = Rc::new(Cell::new(None));
    let slot = Rc::clone(&state);
    let first = steps[0].0;
    let mut composition = cranpose_ui::run_test_composition(move || {
        let width = cranpose_core::rememberMutableStateOf(|| first);
        slot.set(Some(width));
        screen(glyph.clone(), outer, width.get());
    });
    let width = state.get().expect("width state");
    for &(value, measures) in steps {
        width.set(value);
        while composition.process_invalid_scopes().expect("recompose") {}
        let layout = layout_composition(&mut composition, VIEWPORT);
        let at = format!("{baselines:?} baselines in {outer:?}, holds {holds}, at {value}");
        if runs.get() != measures {
            return Some(format!("{at}: {} measures, not {measures}", runs.get()));
        }
        let fresh_glyph = Glyph {
            baselines,
            holds,
            runs: Rc::new(Cell::new(0)),
        };
        let mut fresh = cranpose_ui::run_test_composition(move || {
            screen(fresh_glyph.clone(), outer, value);
        });
        let fresh = layout_composition(&mut fresh, VIEWPORT);
        for tag in ["glyph", "marker"] {
            let (kept, fresh) = (rect(&layout, tag), rect(&fresh, tag));
            if kept != fresh {
                return Some(format!("{at}: {tag} at {kept:?}, fresh at {fresh:?}"));
            }
        }
    }
    None
}

/// Every difference of [`measures_as_its_hold_says`] over each baseline
/// count and outer modifier.
fn differences(holds: bool, steps: &[(f32, usize)]) -> Vec<String> {
    BASELINES
        .into_iter()
        .flat_map(|baselines| OUTERS.map(|outer| (baselines, outer)))
        .filter_map(|(baselines, outer)| measures_as_its_hold_says(baselines, outer, holds, steps))
        .collect()
}

const OUTERS: [Outer; 5] = [
    Outer::None,
    Outer::Padding,
    Outer::UnevenPadding,
    Outer::FractionalPadding,
    Outer::Offset,
];
const BASELINES: [Baselines; 3] = [Baselines::None, Baselines::One, Baselines::Two];

#[test]
fn a_layout_keeps_its_measurement_while_the_constraints_stay_inside_its_hold() {
    let steps = [
        (200.0, 1),
        (150.0, 1),
        (120.0, 1),
        (30.0, 2),
        (100.0, 3),
        (160.0, 3),
        (160.0, 3),
    ];
    assert_eq!(differences(true, &steps), Vec::<String>::new());
}

#[test]
fn a_layout_without_a_hold_measures_again_for_every_new_constraint() {
    let steps = [
        (200.0, 1),
        (150.0, 2),
        (120.0, 3),
        (120.0, 3),
        (30.0, 4),
        (100.0, 5),
    ];
    assert_eq!(differences(false, &steps), Vec::<String>::new());
}
