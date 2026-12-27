// A layout whose measure holds for other constraints keeps its measurement
// while its parent's constraints stay inside the hold and measures again
// outside it. A layout whose measure holds for no other constraints
// measures again for every new constraint. Each frame lays out as a fresh
// composition of the same state does, for each form a kept measurement
// takes: with no baseline, one baseline or two, inside no padding, a
// uniform, uneven or fractional one, or an offset. A parent that keeps its
// measurement as a child changes at the same size measures again in other
// room, for which the child before the change held and the new one does not.

use std::{cell::Cell, rc::Rc};

use cranpose_core::rememberMutableStateOf;
use cranpose_ui::{
    AlignmentLines, Box, BoxSpec, Constraints, Density, LayoutTree, LinearArrangement, Modifier,
    Row, RowSpec, Size, Text, density::ProvideDensity,
};
use cranpose_ui_layout::{ConstraintsHold, Measurables, MeasurePolicy, MeasureScope};

use crate::{
    directional_layout::tagged,
    text_contract::{CHAR_WIDTH, contract_style},
    text_measured_layout_integration::layout_composition,
};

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

// The modifiers around the glyph.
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

// A leaf 40 by 20 within its constraints, with the baselines it is given.
// When `holds`, its measure at that size holds for every constraints that
// allow the size.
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

// A leaf 10 by 40 with its first baseline at 30, which the row aligns the
// glyph's first baseline with.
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

// Lays the glyph out in a row of each width of `steps` in turn and checks
// each frame against a fresh composition, and the glyph's measures so far
// against the count each step gives: the first difference, if any.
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
        let width = rememberMutableStateOf(|| first);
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

// Every difference of `measures_as_its_hold_says` over each baseline
// count and outer modifier.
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

// What gives the outermost of the kept parents its room.
#[derive(Clone, Copy, Debug)]
enum Room {
    Viewport,
    Box,
}

// The frames in which the child comes to fill its room and the room grows.
#[derive(Clone, Copy, Debug)]
enum Frames {
    ChildThenRoom,
    Together,
}

// What the innermost of the kept parents wraps, and how it changes at the same
// size.
#[derive(Clone, Copy, Debug)]
enum Child {
    // As wide as its room instead of 100 wide.
    ComesToFill,
    // Another text of two lines, which needs less room for one.
    Ticks,
}

// The glyphs in the room of the text, before it grows and after.
const TEXT_ROOMS: [f32; 2] = [5.5, 8.5];

impl Child {
    fn rooms(self) -> [f32; 2] {
        match self {
            Self::ComesToFill => [100.0, 200.0],
            Self::Ticks => TEXT_ROOMS.map(|glyphs| glyphs * CHAR_WIDTH),
        }
    }

    fn width_in_the_new_room(self) -> f32 {
        match self {
            Self::ComesToFill => 200.0,
            Self::Ticks => 7.0 * CHAR_WIDTH,
        }
    }
}

// `parents` boxes, each as large as the one inside it, around the child.
fn wrapped_child(parents: usize, child: Child, changed: bool) {
    if parents > 0 {
        Box(Modifier::empty(), BoxSpec::default(), move || {
            wrapped_child(parents - 1, child, changed);
        });
        return;
    }
    let tagged = |modifier: Modifier| modifier.content_description("child");
    match child {
        Child::ComesToFill => {
            let sized = if changed {
                Modifier::empty().fill_max_width()
            } else {
                Modifier::empty().width(100.0)
            };
            Box(tagged(sized.height(20.0)), BoxSpec::default(), || {});
        }
        Child::Ticks => {
            Text(
                if changed { "aaaa bb" } else { "aaaa bbbb" },
                tagged(Modifier::empty()),
                contract_style(),
            );
        }
    }
}

// The width of the child in a wider room, after it changed in the first one.
fn width_in_the_new_room(parents: usize, child: Child, room: Room, frames: Frames) -> f32 {
    let [first_room, second_room] = child.rooms();
    let states = Rc::new(Cell::new(None));
    let slot = Rc::clone(&states);
    let mut composition = cranpose_ui::run_test_composition(move || {
        let width = rememberMutableStateOf(move || first_room);
        let changed = rememberMutableStateOf(|| false);
        slot.set(Some((width, changed)));
        let content = move || wrapped_child(parents, child, changed.get());
        match room {
            Room::Viewport => content(),
            Room::Box => {
                Box(
                    Modifier::empty().width(width.get()),
                    BoxSpec::default(),
                    content,
                );
            }
        }
    });
    let (width, changed) = states.get().expect("composed");
    let mut lay_out = |room_width: f32| {
        while composition.process_invalid_scopes().expect("recompose") {}
        let viewport = match room {
            Room::Viewport => Size::new(room_width, VIEWPORT.height),
            Room::Box => VIEWPORT,
        };
        rect(&layout_composition(&mut composition, viewport), "child").2
    };
    let before = lay_out(first_room);
    changed.set(true);
    if let Frames::ChildThenRoom = frames {
        let after = lay_out(first_room);
        assert!(
            (after - before).abs() < 0.01,
            "{child:?} keeps its size as it changes: {before}, then {after}"
        );
    }
    width.set(second_room);
    lay_out(second_room)
}

#[test]
fn a_changed_child_of_the_same_size_takes_the_new_room_of_its_kept_parents() {
    let mut stale = Vec::new();
    for child in [Child::ComesToFill, Child::Ticks] {
        for parents in 1..=3 {
            for room in [Room::Viewport, Room::Box] {
                for frames in [Frames::ChildThenRoom, Frames::Together] {
                    let width = width_in_the_new_room(parents, child, room, frames);
                    if (width - child.width_in_the_new_room()).abs() > 0.01 {
                        stale.push((child, parents, room, frames, width));
                    }
                }
            }
        }
    }
    assert!(stale.is_empty(), "stale widths: {stale:?}");
}

#[test]
fn fractional_density_wrap_content_row_matches_fresh_layout_across_widths() {
    // At density 2.625, padded/spaced wrap-content rows hit f32 rounding on
    // `BoundRange::outset` (`(high + inset) - inset` can exceed `high` by 1 ULP).
    // A cached composition stepped through widths near a text wrap boundary must
    // match a fresh uncached composition bit-for-bit on every frame.
    let density = Density::new(2.625, 1.0);
    let widths = [
        420.0_f32, 260.0, 200.0, 165.0, 140.0, 130.0, 129.5, 129.0, 128.5, 128.0, 127.5, 127.0,
        126.5, 126.0, 120.0, 96.0, 126.0, 127.0, 128.0, 129.0, 165.0, 420.0,
    ];
    let screen = move |width: f32| {
        ProvideDensity(density, move || {
            Box(
                Modifier::empty().width(width).content_description("host"),
                BoxSpec::default(),
                move || {
                    Row(
                        Modifier::empty()
                            .padding_each(7.0, 3.0, 5.0, 3.0)
                            .content_description("row"),
                        RowSpec::new().horizontal_arrangement(LinearArrangement::spaced_by(5.0)),
                        move || {
                            Box(
                                Modifier::empty()
                                    .size_points(31.0, 14.0)
                                    .content_description("badge"),
                                BoxSpec::default(),
                                || {},
                            );
                            Text(
                                "alpha beta gamma",
                                Modifier::empty().content_description("label"),
                                contract_style(),
                            );
                        },
                    );
                },
            );
        });
    };

    let width_slot = Rc::new(Cell::new(None));
    let slot = Rc::clone(&width_slot);
    let mut cached = cranpose_ui::run_test_composition(move || {
        let width = rememberMutableStateOf(|| widths[0]);
        slot.set(Some(width));
        screen(width.get());
    });
    let width_state = width_slot.get().expect("width state initialized");

    for width in widths {
        width_state.set(width);
        while cached
            .process_invalid_scopes()
            .expect("cached recompose succeeds")
        {}
        let cached_layout = layout_composition(&mut cached, Size::new(500.0, 300.0));
        let mut fresh = cranpose_ui::run_test_composition(move || screen(width));
        let fresh_layout = layout_composition(&mut fresh, Size::new(500.0, 300.0));
        for tag in ["row", "badge", "label"] {
            assert_eq!(
                rect(&cached_layout, tag),
                rect(&fresh_layout, tag),
                "fractional-density wrap-content row diverged for {tag} at width {width}",
            );
        }
    }
}
