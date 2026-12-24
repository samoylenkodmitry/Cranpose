use std::{cell::Cell, rc::Rc};

use cranpose_core::MutableState;
use cranpose_ui::{
    Alignment, Box, BoxSpec, Column, ColumnSpec, HorizontalAlignment, Modifier, Row, RowSpec, Size,
    VerticalAlignment,
};

use crate::{directional_layout::tagged, text_measured_layout_integration::layout_composition};

fn lay_out(content: impl Fn() + 'static) -> cranpose_ui::LayoutTree {
    let mut composition = cranpose_ui::run_test_composition(content);
    layout_composition(&mut composition, Size::new(200.0, 200.0))
}

#[test]
fn the_outermost_weight_of_a_row_child_wins() {
    let layout = lay_out(|| {
        Row(Modifier::empty().width(200.0), RowSpec::default(), || {
            Box(
                Modifier::empty()
                    .weight(1.0)
                    .weight(3.0)
                    .height(10.0)
                    .content_description("first"),
                BoxSpec::default(),
                || {},
            );
            Box(
                Modifier::empty().weight(1.0).height(10.0),
                BoxSpec::default(),
                || {},
            );
        });
    });
    assert_eq!(tagged(layout.root(), "first").rect.width, 100.0);
}

#[test]
fn a_row_child_that_drops_its_weight_takes_its_own_width() {
    let state: Rc<Cell<Option<MutableState<bool>>>> = Rc::default();
    let state_handle = Rc::clone(&state);
    let mut composition = cranpose_ui::run_test_composition(move || {
        let weighted =
            cranpose_core::remember(|| cranpose_core::mutableStateOf(true)).with(|state| *state);
        state_handle.set(Some(weighted));
        Row(
            Modifier::empty().width(200.0),
            RowSpec::default(),
            move || {
                let modifier = if weighted.value() {
                    Modifier::empty().weight(1.0)
                } else {
                    Modifier::empty().width(30.0)
                };
                Box(
                    modifier.height(10.0).content_description("child"),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    });
    let width = |composition: &mut cranpose_ui::TestComposition| {
        let layout = layout_composition(composition, Size::new(200.0, 200.0));
        tagged(layout.root(), "child").rect.width
    };
    assert_eq!(width(&mut composition), 200.0, "the weight fills the row");
    state.get().expect("the weighted state").set(false);
    while composition.process_invalid_scopes().expect("recompose") {}
    assert_eq!(
        width(&mut composition),
        30.0,
        "the parent data has no weight"
    );
}

#[test]
fn the_outermost_alignment_of_a_child_wins() {
    let layout = lay_out(|| {
        Column(Modifier::empty(), ColumnSpec::default(), || {
            Box(
                Modifier::empty().size_points(100.0, 100.0),
                BoxSpec::default(),
                || {
                    Box(
                        Modifier::empty()
                            .align(Alignment::BOTTOM_END)
                            .align(Alignment::TOP_START)
                            .size_points(10.0, 10.0)
                            .content_description("in box"),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
            Row(Modifier::empty().height(50.0), RowSpec::default(), || {
                Box(
                    Modifier::empty()
                        .alignInRow(VerticalAlignment::Bottom)
                        .alignInRow(VerticalAlignment::Top)
                        .size_points(10.0, 10.0)
                        .content_description("in row"),
                    BoxSpec::default(),
                    || {},
                );
            });
        });
    });
    let in_box = tagged(layout.root(), "in box").rect;
    assert_eq!((in_box.x, in_box.y), (90.0, 90.0));
    assert_eq!(
        tagged(layout.root(), "in row").rect.y,
        140.0,
        "the row starts at 100 and is 50 high"
    );
}

// Where `parent` puts a child of 10 by 10 whose modifier goes from the first
// one to the second one.
fn places(parent: impl Fn(Rc<dyn Fn()>) + 'static, modifiers: [Modifier; 2]) -> [(f32, f32); 2] {
    let state: Rc<Cell<Option<MutableState<usize>>>> = Rc::default();
    let state_handle = Rc::clone(&state);
    let mut composition = cranpose_ui::run_test_composition(move || {
        let shown =
            cranpose_core::remember(|| cranpose_core::mutableStateOf(0)).with(|state| *state);
        state_handle.set(Some(shown));
        let modifiers = modifiers.clone();
        parent(Rc::new(move || {
            Box(
                modifiers[shown.value()]
                    .clone()
                    .size_points(10.0, 10.0)
                    .content_description("child"),
                BoxSpec::default(),
                || {},
            );
        }));
    });
    [0, 1].map(|at| {
        state.get().expect("the state of the modifier").set(at);
        while composition.process_invalid_scopes().expect("recompose") {}
        let layout = layout_composition(&mut composition, Size::new(200.0, 200.0));
        let rect = tagged(layout.root(), "child").rect;
        (rect.x, rect.y)
    })
}

#[test]
fn a_child_that_changes_its_alignment_moves() {
    let in_row = |alignment| Modifier::empty().alignInRow(alignment);
    let row = |child: Rc<dyn Fn()>| {
        Row(
            Modifier::empty().height(50.0),
            RowSpec::default(),
            move || child(),
        );
    };
    assert_eq!(
        places(
            row,
            [VerticalAlignment::Top, VerticalAlignment::Bottom].map(in_row)
        ),
        [(0.0, 0.0), (0.0, 40.0)],
        "in a row"
    );
    let in_column = |alignment| Modifier::empty().alignInColumn(alignment);
    let column = |child: Rc<dyn Fn()>| {
        Column(
            Modifier::empty().width(50.0),
            ColumnSpec::default(),
            move || child(),
        );
    };
    assert_eq!(
        places(
            column,
            [HorizontalAlignment::Start, HorizontalAlignment::End].map(in_column)
        ),
        [(0.0, 0.0), (40.0, 0.0)],
        "in a column"
    );
}
