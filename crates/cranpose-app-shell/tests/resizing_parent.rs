//! A container that resizes every frame, as a screen whose width animates,
//! keeps the scene layers of the children that did not change: their draws
//! run once, and the scene matches one built from scratch. So does a child
//! that changes in the same frame as its container. A child that becomes the
//! root of its own window leaves the scene of its container, and comes back
//! into it when it docks again.

use std::{
    any::Any,
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_app_shell::RootId;
use cranpose_core::{MutableState, SlotId, rememberMutableStateOf};
use cranpose_macros::composable;
use cranpose_ui::{
    Alignment, Box, BoxSpec, Column, ColumnSpec, HorizontalAlignment, Layout, Modifier, Row,
    RowSpec, SubcomposeLayout, SubcomposeMeasureScope, Text, TextStyle, WindowRootDescriptor,
};
use cranpose_ui_graphics::{Brush, Color, GraphicsLayer, Rect, Size};
use cranpose_ui_layout::{
    Constraints, Measurables, MeasurePolicy, MeasureResult, MeasureScope, Placement,
};

mod support;
use support::{CheckingRenderer, SceneChecks, checking_shell, signature_of};

/// A count of draws, equal only to itself, so a composable that takes it
/// skips while nothing else changed.
#[derive(Clone)]
struct DrawCount(Rc<Cell<usize>>);

impl PartialEq for DrawCount {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

type Captured = Rc<RefCell<Option<MutableState<f32>>>>;

#[composable]
fn ResizingScreen(captured: Captured, draws: DrawCount) {
    let width = rememberMutableStateOf(|| 200.0f32);
    *captured.borrow_mut() = Some(width);
    Column(
        Modifier::empty().width(width.get()).padding(4.0),
        ColumnSpec::default(),
        move || {
            let draws = draws.clone();
            Row(
                Modifier::empty().fill_max_width(),
                RowSpec::default(),
                move || {
                    Swatch(draws.clone());
                    Text("Fixed label", Modifier::empty(), TextStyle::default());
                },
            );
            Box(
                Modifier::empty()
                    .fill_max_width()
                    .height(12.0)
                    .background(Color::BLACK),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

/// A fixed-size swatch that counts the times its draw runs.
#[composable]
fn Swatch(draws: DrawCount) {
    Box(
        Modifier::empty()
            .size_points(24.0, 24.0)
            .draw_behind(move |scope| {
                draws.0.set(draws.0.get() + 1);
                scope.draw_rect_at(
                    Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 24.0,
                        height: 24.0,
                    },
                    Brush::solid(Color::WHITE),
                );
            }),
        BoxSpec::default(),
        || {},
    );
}

/// Runs the screen through `frames` widths with `renderer`'s checks.
fn resize(check: bool, frames: usize) -> (usize, usize, usize) {
    let captured: Captured = Rc::new(RefCell::new(None));
    let draws = DrawCount(Rc::new(Cell::new(0)));
    let (mut shell, checks) = checking_shell(check, {
        let captured = Rc::clone(&captured);
        let draws = draws.clone();
        move || ResizingScreen(Rc::clone(&captured), draws.clone())
    });
    shell.update();
    let width = (*captured.borrow()).expect("the screen is composed");
    // The first update after the scene is built refreshes every node once.
    width.set(199.0);
    shell.update();
    let (rebuilds_before, draws_before) = (checks.rebuilds.get(), draws.0.get());
    for frame in 1..=frames {
        width.set(200.0 + frame as f32 * 1.5);
        shell.update();
    }
    (
        checks.rebuilds.get() - rebuilds_before,
        checks.mismatches.get(),
        draws.0.get() - draws_before,
    )
}

#[test]
fn a_resizing_container_keeps_the_children_that_did_not_change() {
    let (rebuilds, _, draws) = resize(false, 12);
    assert_eq!(rebuilds, 0, "a resize rebuilt the whole scene");
    assert_eq!(
        draws, 0,
        "the fixed swatch drew again while only its parent resized"
    );
}

#[test]
fn a_resizing_container_draws_what_a_scene_built_from_scratch_draws() {
    let (rebuilds, mismatches, _) = resize(true, 12);
    assert_eq!(rebuilds, 0, "a resize rebuilt the whole scene");
    assert_eq!(
        mismatches, 0,
        "a scoped update drew other than a scene built from scratch"
    );
}

// A cell whose width the screen animates, with a label that fills it and so
// takes the cell's width.
#[composable]
fn LabelCell(captured: Captured) {
    let width = rememberMutableStateOf(|| 80.0f32);
    *captured.borrow_mut() = Some(width);
    Column(
        Modifier::empty().fill_max_width(),
        ColumnSpec::default(),
        move || {
            Box(
                Modifier::empty()
                    .width(width.get())
                    .height(48.0)
                    .padding(1.0)
                    .background(Color::BLACK),
                BoxSpec::new().content_alignment(Alignment::CENTER),
                || {
                    Text(
                        "cell 123 wraps",
                        Modifier::empty().fill_max_width(),
                        TextStyle::default(),
                    );
                },
            );
        },
    );
}

#[test]
fn a_label_its_cell_resizes_draws_what_a_scene_built_from_scratch_draws() {
    let captured: Captured = Rc::new(RefCell::new(None));
    let (mut shell, checks) = checking_shell(true, {
        let captured = Rc::clone(&captured);
        move || LabelCell(Rc::clone(&captured))
    });
    shell.update();
    let width = (*captured.borrow()).expect("the cell is composed");
    let rebuilds_before = checks.rebuilds.get();
    // The last widths leave the label no room, then give it back.
    for cell_width in [78.5, 77.0, 75.5, 60.0, 2.0, 50.0] {
        width.set(cell_width);
        shell.update();
    }
    assert_eq!(
        checks.mismatches.get(),
        0,
        "a resized label drew other than a scene built from scratch"
    );
    assert_eq!(
        checks.rebuilds.get(),
        rebuilds_before,
        "resizing the cell rebuilt the whole scene"
    );
}

/// What changes in a container beside its width.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    /// The children lie at the end of the container and move with its width.
    Arrangement,
    /// The children lie in the middle of the container's width, moved by its
    /// modifier.
    ContentOffset,
    /// A label takes another text of the same size.
    Label,
    /// A child in the middle grows.
    ChildSize,
    /// The last child grows.
    LastSize,
    /// The one child, centered in a container of a fixed height, grows.
    LoneSize,
    /// The last child, a label, takes a longer text.
    LabelLength,
    /// The container takes other layer properties.
    OwnLayer,
    /// The container draws in another color.
    OwnDraws,
    /// A child takes other layer properties.
    Layer,
    /// A child enters or leaves.
    Children,
    /// The container measures and places a child or leaves it out.
    Placed,
    /// The container takes its children in another order, each where it lay.
    Order,
    /// The constraints pick the order in which the container composes its
    /// children, each where it lay.
    SubcomposedOrder,
}

/// Places the children at the origin, all but the first when it is narrower
/// than 201.
#[derive(Clone, PartialEq)]
struct NarrowLeavesOneOut;

impl MeasurePolicy for NarrowLeavesOneOut {
    fn measure(
        &self,
        _: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
    ) -> MeasureResult {
        let left_out = usize::from(constraints.max_width < 201.0);
        let placements = measurables
            .iter()
            .skip(left_out)
            .map(|child| Placement::new(child.measure(constraints).node_id(), 0.0, 0.0, 0.0))
            .collect();
        MeasureResult::new(Size::new(constraints.max_width, 40.0), placements)
    }

    fn min_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        0.0
    }

    fn max_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        0.0
    }

    fn min_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        40.0
    }

    fn max_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        40.0
    }
}

#[composable]
fn Square(side: f32, color: Color) {
    Box(
        Modifier::empty().size_points(side, side).background(color),
        BoxSpec::default(),
        || {},
    );
}

/// The states that a test sets: the container's width and how many times its
/// content changed.
type Steps = Rc<RefCell<Option<(MutableState<f32>, MutableState<usize>)>>>;

#[composable]
fn ChangingChildren(change: Change, step: MutableState<usize>) {
    let at = step.get();
    match change {
        Change::ChildSize => {
            Square(20.0, Color::RED);
            Square(20.0 + at as f32, Color::GREEN);
            Square(20.0, Color::BLUE);
        }
        Change::LastSize => {
            Square(20.0, Color::RED);
            Square(20.0 + at as f32, Color::GREEN);
        }
        Change::LoneSize => Square(20.0 + at as f32, Color::GREEN),
        Change::LabelLength => {
            Square(20.0, Color::RED);
            Text("l".repeat(1 + at), Modifier::empty(), TextStyle::default());
        }
        Change::Label => {
            Square(20.0, Color::RED);
            let text = if at.is_multiple_of(2) {
                "label a"
            } else {
                "label b"
            };
            Text(text, Modifier::empty(), TextStyle::default());
        }
        Change::Layer => {
            let alpha = 1.0 - at as f32 * 0.1;
            Box(
                Modifier::empty()
                    .size_points(20.0, 20.0)
                    .background(Color::RED)
                    .graphics_layer(move || GraphicsLayer {
                        alpha,
                        ..Default::default()
                    }),
                BoxSpec::default(),
                || {},
            );
        }
        Change::Children => {
            for index in 0..2 + at % 2 {
                cranpose_core::key(index, || Square(20.0, Color::RED));
            }
        }
        Change::Order => {
            let order = if at.is_multiple_of(2) {
                [0, 1, 2]
            } else {
                [2, 0, 1]
            };
            for index in order {
                let color = [Color::RED, Color::GREEN, Color::BLUE][index];
                cranpose_core::key(index, || Square(20.0, color));
            }
        }
        Change::ContentOffset => {
            Square(20.0, Color::RED);
            Box(
                Modifier::empty()
                    .size_points(30.0, 30.0)
                    .scale(2.0)
                    .background(Color::GREEN),
                BoxSpec::default(),
                || {},
            );
        }
        Change::Arrangement
        | Change::OwnLayer
        | Change::OwnDraws
        | Change::Placed
        | Change::SubcomposedOrder => {
            Square(20.0, Color::RED);
            Square(30.0, Color::GREEN);
        }
    }
}

/// Where the width that a test sets goes.
#[derive(Clone, Copy, PartialEq)]
enum Width {
    /// To the container, which takes it in the layout pass: nothing asks for
    /// the layout of the container.
    Container,
    /// To a bar below the container.
    Bar,
}

#[composable]
fn ChangingScreen(change: Change, steps: Steps, takes_width: Width) {
    let width = rememberMutableStateOf(|| 200.0_f32);
    let step = rememberMutableStateOf(|| 0_usize);
    *steps.borrow_mut() = Some((width, step));
    Column(
        Modifier::empty().width(300.0),
        ColumnSpec::default(),
        move || {
            let (container, bar) = match takes_width {
                Width::Container => (width.get(), 10.0),
                Width::Bar => (200.0, width.get()),
            };
            Box(
                Modifier::empty().width(container),
                BoxSpec::default(),
                move || ChangingContainer(change, step),
            );
            Box(
                Modifier::empty()
                    .size_points(bar, 4.0)
                    .background(Color::BLACK),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

#[composable]
fn ChangingContainer(change: Change, step: MutableState<usize>) {
    let resized = Modifier::empty().fill_max_width().background(Color::BLACK);
    let children = move || ChangingChildren(change, step);
    match change {
        Change::Placed => {
            Layout(resized, NarrowLeavesOneOut, children);
        }
        Change::Order => {
            Box(resized, BoxSpec::default(), children);
        }
        Change::SubcomposedOrder => {
            SubcomposeLayout(resized, |scope, constraints| {
                let narrow = constraints.max_width < 201.0;
                let slots = if narrow { [0, 1] } else { [1, 0] };
                let placements = slots
                    .into_iter()
                    .flat_map(|slot| {
                        let color = [Color::RED, Color::GREEN][slot];
                        let children = scope
                            .subcompose(SlotId::new(slot as u64), (), move || Square(20.0, color));
                        let measured = children
                            .iter()
                            .map(|&child| scope.measure(child, constraints.loosen()));
                        measured.collect::<Vec<_>>()
                    })
                    .map(|child| Placement::new(child.node_id(), 0.0, 0.0, 0.0))
                    .collect();
                MeasureResult::new(Size::new(constraints.max_width, 40.0), placements)
            });
        }
        Change::Arrangement => {
            let end = ColumnSpec::new().horizontal_alignment(HorizontalAlignment::End);
            Column(resized, end, children);
        }
        Change::ContentOffset => {
            let centered =
                resized.wrap_content_width(HorizontalAlignment::CenterHorizontally, false);
            Column(centered, ColumnSpec::default(), children);
        }
        Change::LoneSize => {
            let centered = BoxSpec::new().content_alignment(Alignment::CENTER);
            Box(resized.height(40.0), centered, children);
        }
        Change::OwnLayer => {
            let layer = resized.graphics_layer(move || GraphicsLayer {
                alpha: 1.0 - step.get() as f32 * 0.1,
                ..Default::default()
            });
            Column(layer, ColumnSpec::default(), children);
        }
        Change::OwnDraws => {
            let drawn = resized.draw_behind(move |scope| {
                let blue = step.get() as f32 * 0.1;
                scope.draw_rect(Brush::solid(Color(0.0, 0.0, blue, 1.0)));
            });
            Column(drawn, ColumnSpec::default(), children);
        }
        Change::Label
        | Change::LabelLength
        | Change::ChildSize
        | Change::LastSize
        | Change::Layer
        | Change::Children => {
            Column(resized, ColumnSpec::default(), children);
        }
    }
}

const CHANGES: [Change; 14] = [
    Change::Arrangement,
    Change::ContentOffset,
    Change::Label,
    Change::ChildSize,
    Change::LastSize,
    Change::LoneSize,
    Change::LabelLength,
    Change::OwnLayer,
    Change::OwnDraws,
    Change::Layer,
    Change::Children,
    Change::Placed,
    Change::Order,
    Change::SubcomposedOrder,
];

// The changes that left a scene unlike one built from scratch, with the count
// of such frames. Each frame sets another width.
fn wrong_scenes(takes_width: Width) -> Vec<(Change, usize)> {
    let mismatches = |change| {
        let steps: Steps = Rc::new(RefCell::new(None));
        let (mut shell, checks) = checking_shell(true, {
            let steps = Rc::clone(&steps);
            move || ChangingScreen(change, Rc::clone(&steps), takes_width)
        });
        shell.update();
        let (width, step) = (*steps.borrow()).expect("the screen is composed");
        for frame in 1..=6 {
            width.set(200.0 + (frame % 3) as f32);
            // Some frames change the width alone.
            if frame % 4 != 0 {
                step.set(frame);
            }
            shell.update();
        }
        checks.mismatches.get()
    };
    CHANGES
        .into_iter()
        .map(|change| (change, mismatches(change)))
        .filter(|&(_, mismatches)| mismatches > 0)
        .collect()
}

#[test]
fn a_change_in_a_resizing_container_draws_what_a_scene_built_from_scratch_draws() {
    assert_eq!(wrong_scenes(Width::Container), []);
}

#[test]
fn a_change_in_a_container_of_one_width_draws_what_a_scene_built_from_scratch_draws() {
    assert_eq!(wrong_scenes(Width::Bar), []);
}

/// Where the window rect that a child reports goes, and the state of its
/// container's width.
type Reported = Rc<RefCell<Option<(MutableState<f32>, MutableState<Rect>)>>>;

/// A container drawn at twice its size, about its middle, around a child that
/// reports where it lies in the window. The child is measured alike at each
/// width of the container.
#[composable]
fn ScaledContainer(window_rect: MutableState<Rect>) {
    let scaled = Modifier::empty().fill_max_width().scale(2.0);
    Column(
        scaled
            .wrap_content_width(HorizontalAlignment::Start, false)
            .width(100.0),
        ColumnSpec::default(),
        move || {
            Box(
                Modifier::empty()
                    .size_points(20.0, 20.0)
                    .report_window_rect_state(window_rect),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

#[composable]
fn ReportingScreen(first_width: f32, reported: Reported) {
    let width = rememberMutableStateOf(|| first_width);
    let window_rect = rememberMutableStateOf(|| Rect::from_size(Size::ZERO));
    *reported.borrow_mut() = Some((width, window_rect));
    Box(
        Modifier::empty().width(width.get()),
        BoxSpec::default(),
        move || ScaledContainer(window_rect),
    );
}

// Where the child of a container that starts at the first of `widths` lies in
// the window once the container took the others.
fn window_rect_after(widths: &[f32]) -> Rect {
    let reported: Reported = Rc::new(RefCell::new(None));
    let first = widths[0];
    let (mut shell, _) = checking_shell(false, {
        let reported = Rc::clone(&reported);
        move || ReportingScreen(first, Rc::clone(&reported))
    });
    shell.update();
    let (width, window_rect) = (*reported.borrow()).expect("the container is composed");
    for &next in &widths[1..] {
        width.set(next);
        shell.update();
    }
    window_rect.get()
}

#[test]
fn a_child_of_a_resized_container_reports_where_its_layer_puts_it() {
    let composed = window_rect_after(&[240.0]);
    assert_ne!(composed, window_rect_after(&[200.0]));
    assert_eq!(window_rect_after(&[200.0, 220.0, 240.0]), composed);
}

type TornState = Rc<RefCell<Option<MutableState<bool>>>>;

/// The window a torn pane opens: the pane's own size.
#[derive(PartialEq)]
struct PaneWindow;

impl WindowRootDescriptor for PaneWindow {
    fn layout_size(&self) -> Size {
        Size::new(90.0, 30.0)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// A stack of a fixed bar and a pane, as a player whose equalizer tears off
/// into its own window: the stack is as tall as the panes it holds.
#[composable]
fn DockingStack(torn: TornState, window: Rc<PaneWindow>, height: Option<f32>) {
    let is_torn = rememberMutableStateOf(|| false);
    *torn.borrow_mut() = Some(is_torn);
    let pane = if is_torn.get() {
        Modifier::empty().window_root(window)
    } else {
        Modifier::empty()
    };
    let stack = Modifier::empty().width(90.0);
    Column(
        match height {
            Some(height) => stack.height(height),
            None => stack,
        },
        ColumnSpec::default(),
        move || {
            Box(
                Modifier::empty()
                    .size_points(90.0, 30.0)
                    .background(Color::BLACK),
                BoxSpec::default(),
                || {},
            );
            Box(pane.clone(), BoxSpec::default(), || {
                Box(
                    Modifier::empty()
                        .size_points(90.0, 30.0)
                        .background(Color::WHITE),
                    BoxSpec::default(),
                    || {},
                );
            });
        },
    );
}

#[test]
fn a_resizing_container_draws_no_child_torn_into_its_own_window() {
    tear_and_dock(None);
}

#[test]
fn a_container_of_a_fixed_size_draws_no_child_torn_into_its_own_window() {
    tear_and_dock(Some(60.0));
}

// Tears the pane off a stack of `height`, or as tall as its panes, and docks
// it again.
fn tear_and_dock(height: Option<f32>) {
    let torn: TornState = Rc::new(RefCell::new(None));
    let (mut shell, checks) = checking_shell(true, {
        let torn = Rc::clone(&torn);
        let window = Rc::new(PaneWindow);
        move || DockingStack(Rc::clone(&torn), Rc::clone(&window), height)
    });
    shell.update();
    let is_torn = (*torn.borrow()).expect("the stack is composed");
    let rebuilds_before = checks.rebuilds.get();

    is_torn.set(true);
    shell.update();
    assert_eq!(
        checks.mismatches.get(),
        0,
        "the stack still draws the pane torn into its own window"
    );

    is_torn.set(false);
    shell.update();
    assert_eq!(
        checks.mismatches.get(),
        0,
        "the stack does not draw the pane docked back into it"
    );
    assert_eq!(
        checks.rebuilds.get(),
        rebuilds_before,
        "tearing or docking the pane rebuilt the whole scene"
    );
}

type BarHeight = Rc<RefCell<Option<MutableState<f32>>>>;

/// A bar above a pane that lies in its own window.
#[composable]
fn BarAboveAWindow(bar_height: BarHeight, window: Rc<PaneWindow>) {
    let height = rememberMutableStateOf(|| 30.0);
    *bar_height.borrow_mut() = Some(height);
    let pane = Modifier::empty().window_root(window);
    Column(
        Modifier::empty().width(90.0),
        ColumnSpec::default(),
        move || {
            let bar = Modifier::empty().size_points(90.0, height.get());
            Box(bar.background(Color::BLACK), BoxSpec::default(), || {});
            Box(pane.clone(), BoxSpec::default(), || {
                let content = Modifier::empty().size_points(90.0, 30.0);
                Box(content.background(Color::WHITE), BoxSpec::default(), || {});
            });
        },
    );
}

#[test]
fn a_window_draws_its_pane_alike_wherever_the_resizing_container_puts_it() {
    let bar_height: BarHeight = Rc::new(RefCell::new(None));
    let (mut shell, checks) = checking_shell(true, {
        let bar_height = Rc::clone(&bar_height);
        let window = Rc::new(PaneWindow);
        move || BarAboveAWindow(Rc::clone(&bar_height), Rc::clone(&window))
    });
    shell.update();
    let window = shell.window_roots()[0].node;
    let window_checks = SceneChecks::default();
    let renderer = CheckingRenderer::new(&window_checks);
    shell.add_window_surface(window, renderer, (90, 30), (90.0, 30.0));
    shell.update();
    let mut drawn = || {
        shell.update();
        let surface = shell.surface(RootId::Window(window));
        signature_of(surface.expect("the window's surface").scene().root_layer())
    };
    let before = drawn();
    assert!(before.is_some(), "the window draws its pane");

    let height = (*bar_height.borrow()).expect("the bar is composed");
    height.set(50.0);
    assert_eq!(drawn(), before);
    assert_eq!(checks.mismatches.get(), 0);
    assert_eq!(window_checks.mismatches.get(), 0);
}
