// A scroll moves the content of its node and keeps every measurement: the
// layout after it is the one that a new composition has at the same offsets,
// whatever lies around the scroll and whatever else changes in its frame.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_app_shell::{AppShell, PointerSource};
use cranpose_core::{MutableState, NodeId, SideEffect, rememberMutableStateOf};
use cranpose_macros::composable;
use cranpose_ui::{
    Box, BoxSpec, BoxWithConstraints, Column, ColumnSpec, Layout, LayoutBox, Modifier, Row,
    RowSpec, ScrollState, SemanticsNode, rememberScrollState, schedule_layout_repass,
};
use cranpose_ui_graphics::Size;
use cranpose_ui_layout::{
    AlignmentLines, Constraints, Measurables, MeasurePolicy, MeasureResult, MeasureScope, Placement,
};

mod support;
use support::{CheckingRenderer, SceneChecks, checking_shell};

// What the screen is at: two scrolls and a height that a part of it follows.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    scroll: f32,
    second: f32,
    height: f32,
}

const START: Place = Place {
    scroll: 0.0,
    second: 0.0,
    height: 30.0,
};

#[derive(Clone, Copy, PartialEq)]
struct Screen {
    scroll: ScrollState,
    second: ScrollState,
    height: MutableState<f32>,
    // The node that holds the first scroll.
    node: NodeId,
}

impl Screen {
    fn go_to(&self, place: Place) {
        self.scroll.scroll_to(place.scroll);
        self.second.scroll_to(place.second);
        self.height.set(place.height);
    }
}

type Captured = Rc<RefCell<Option<Screen>>>;

// What lies around the first scroll.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    Column,
    Reversed,
    PaddedOutside,
    PaddedInside,
    // A row that scrolls along its width.
    Row,
    // One node scrolls both ways.
    BothWays,
    // A row that scrolls by itself inside a column that scrolls.
    RowInColumn,
    // A row lines a scrolled column up with a text beside it.
    Baseline,
    // The layout that scrolls reads the height while it measures.
    Policy,
    // A bar beside the column is as high as the column has scrolled.
    Bar,
    // The column fills a box that is four heights high.
    Filled,
    // The column has the constraints of content that a layout composes.
    Subcomposed,
    // A layout measures the column while the height is over 25.
    Hidden,
}

const SHAPES: [Shape; 13] = [
    Shape::Column,
    Shape::Reversed,
    Shape::PaddedOutside,
    Shape::PaddedInside,
    Shape::Row,
    Shape::BothWays,
    Shape::RowInColumn,
    Shape::Baseline,
    Shape::Policy,
    Shape::Bar,
    Shape::Filled,
    Shape::Subcomposed,
    Shape::Hidden,
];

// A leaf whose baselines lie 8 under its top.
#[derive(Clone, PartialEq)]
struct Label {
    width: f32,
    height: f32,
}

impl MeasurePolicy for Label {
    fn measure(
        &self,
        _scope: &dyn MeasureScope,
        _measurables: Measurables<'_>,
        _constraints: Constraints,
    ) -> MeasureResult {
        let size = Size {
            width: self.width,
            height: self.height,
        };
        MeasureResult::new(size, Vec::new())
            .with_alignment_lines(AlignmentLines::new(Some(8.0), Some(8.0)))
    }

    fn min_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        self.width
    }

    fn max_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        self.width
    }

    fn min_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        self.height
    }

    fn max_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        self.height
    }
}

// Children one under the other, `height` of a state apart.
#[derive(Clone, PartialEq)]
struct Apart(MutableState<f32>);

impl MeasurePolicy for Apart {
    fn measure(
        &self,
        _scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
    ) -> MeasureResult {
        let step = self.0.get();
        let mut placements = Vec::new();
        for index in 0..measurables.len() {
            let child = measurables.at(index).measure(Constraints {
                min_height: 0.0,
                ..constraints
            });
            let y = step * index as f32;
            placements.push(Placement::new(child.node_id(), 0.0, y, 0.0));
        }
        let size = Size {
            width: constraints.max_width,
            height: step * measurables.len() as f32,
        };
        MeasureResult::new(size, placements)
    }

    fn min_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        0.0
    }

    fn max_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        0.0
    }

    fn min_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        0.0
    }

    fn max_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        0.0
    }
}

// A leaf as high as a scroll's offset.
#[derive(Clone, PartialEq)]
struct ScrolledFar(ScrollState);

impl MeasurePolicy for ScrolledFar {
    fn measure(
        &self,
        _scope: &dyn MeasureScope,
        _measurables: Measurables<'_>,
        _constraints: Constraints,
    ) -> MeasureResult {
        let size = Size {
            width: 6.0,
            height: self.0.value(),
        };
        MeasureResult::new(size, Vec::new())
    }

    fn min_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        6.0
    }

    fn max_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        6.0
    }

    fn min_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        0.0
    }

    fn max_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        0.0
    }
}

#[composable]
fn Labels(count: usize, width: f32, height: f32) {
    for _ in 0..count {
        Layout(
            Modifier::empty().clickable(|_| {}),
            Label { width, height },
            || {},
        );
    }
}

// Shows its child while the state is over 25.
#[derive(Clone, PartialEq)]
struct ShownOver25(MutableState<f32>);

impl MeasurePolicy for ShownOver25 {
    fn measure(
        &self,
        _scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
    ) -> MeasureResult {
        if self.0.get() <= 25.0 {
            return MeasureResult::new(Size::default(), Vec::new());
        }
        let child = measurables.at(0).measure(constraints);
        let size = Size {
            width: child.width(),
            height: child.height(),
        };
        MeasureResult::new(size, vec![Placement::new(child.node_id(), 0.0, 0.0, 0.0)])
    }

    fn min_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        0.0
    }

    fn max_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        0.0
    }

    fn min_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        0.0
    }

    fn max_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        0.0
    }
}

// The third label follows the height of the screen, and one more comes over
// 45.
#[composable]
fn Rows(height: MutableState<f32>) {
    Labels(2, 60.0, 30.0);
    Labels(1, 70.0, height.get());
    if height.get() > 45.0 {
        Labels(1, 80.0, 12.0);
    }
    Labels(12, 60.0, 30.0);
}

#[composable]
fn Scrolled(scroll: ScrollState, height: MutableState<f32>) {
    Column(
        Modifier::empty()
            .fill_max_size()
            .vertical_scroll(scroll, false),
        ColumnSpec::default(),
        move || Rows(height),
    );
}

#[composable]
fn ScrolledScreen(shape: Shape, start: Place, captured: Captured) {
    let scroll = rememberScrollState!(start.scroll);
    let second = rememberScrollState!(start.second);
    let height = rememberMutableStateOf(move || start.height);
    let node = Rc::new(RefCell::new(None));
    let found = Rc::clone(&node);
    Row(
        Modifier::empty().padding(10.0),
        RowSpec::default(),
        move || {
            Labels(1, 20.0, 20.0);
            let whole = Modifier::empty().size(Size {
                width: 120.0,
                height: 100.0,
            });
            let column =
                |modifier: Modifier| Column(modifier, ColumnSpec::default(), move || Rows(height));
            let scrolled = match shape {
                Shape::Column => column(whole.vertical_scroll(scroll, false)),
                Shape::Reversed => column(whole.vertical_scroll(scroll, true)),
                Shape::PaddedOutside => column(whole.padding(7.0).vertical_scroll(scroll, false)),
                Shape::PaddedInside => column(whole.vertical_scroll(scroll, false).padding(7.0)),
                Shape::Row => Row(
                    whole.horizontal_scroll(scroll, false),
                    RowSpec::default(),
                    move || Rows(height),
                ),
                Shape::BothWays => column(
                    whole
                        .vertical_scroll(scroll, false)
                        .horizontal_scroll(second, false)
                        .width(200.0),
                ),
                Shape::RowInColumn => Column(
                    whole.vertical_scroll(scroll, false),
                    ColumnSpec::default(),
                    move || {
                        Labels(1, 60.0, 30.0);
                        Row(
                            Modifier::empty().horizontal_scroll(second, false),
                            RowSpec::default(),
                            move || Rows(height),
                        );
                        Rows(height);
                    },
                ),
                Shape::Baseline => {
                    let scrolled = Modifier::empty()
                        .align_by_baseline()
                        .height(60.0)
                        .vertical_scroll(scroll, false);
                    let column = column(scrolled);
                    Layout(
                        Modifier::empty().align_by_baseline(),
                        Label {
                            width: 20.0,
                            height: 20.0,
                        },
                        || {},
                    );
                    column
                }
                Shape::Policy => {
                    Layout(whole.vertical_scroll(scroll, false), Apart(height), || {
                        Labels(9, 60.0, 30.0)
                    })
                }
                Shape::Bar => {
                    let column = column(whole.vertical_scroll(scroll, false));
                    Layout(Modifier::empty(), ScrolledFar(scroll), || {});
                    column
                }
                Shape::Filled => {
                    let size = Size {
                        width: 120.0,
                        height: height.get() * 4.0,
                    };
                    Box(
                        Modifier::empty().size(size),
                        BoxSpec::default(),
                        move || {
                            Scrolled(scroll, height);
                        },
                    )
                }
                Shape::Subcomposed => BoxWithConstraints(whole, move |_| {
                    Scrolled(scroll, height);
                }),
                Shape::Hidden => Layout(whole, ShownOver25(height), move || {
                    Scrolled(scroll, height);
                }),
            };
            *found.borrow_mut() = Some(scrolled);
        },
    );
    *captured.borrow_mut() = node.borrow().map(|node| Screen {
        scroll,
        second,
        height,
        node,
    });
}

struct Run {
    shell: AppShell<CheckingRenderer>,
    checks: SceneChecks,
    screen: Screen,
}

impl Run {
    fn start(shape: Shape, start: Place) -> Self {
        Self::start_with(shape, start, || {})
    }

    // A screen with `beside` composed after it.
    fn start_with(shape: Shape, start: Place, beside: impl Fn() + 'static) -> Self {
        let captured: Captured = Rc::new(RefCell::new(None));
        let (mut shell, checks) = checking_shell(true, {
            let captured = Rc::clone(&captured);
            move || {
                ScrolledScreen(shape, start, Rc::clone(&captured));
                beside();
            }
        });
        shell.set_semantics_enabled(true);
        shell.update();
        shell.update();
        let screen = (*captured.borrow()).expect("the screen is composed");
        Self {
            shell,
            checks,
            screen,
        }
    }

    // Every box of the layout and every node of the semantics, as they lie.
    fn lies(&mut self) -> Vec<String> {
        let mut lines = Vec::new();
        let tree = self.shell.layout_tree().expect("a layout");
        boxes_of(tree.root(), 0, &mut lines);
        let semantics = self.shell.semantics_tree().expect("semantics");
        semantics_of(semantics.root(), 0, &mut lines);
        lines
    }
}

// Two compositions number their nodes apart, so a line holds the depth of its
// node and not its number.
fn boxes_of(layout: &LayoutBox, depth: usize, lines: &mut Vec<String>) {
    lines.push(format!(
        "{depth} {:?} {:?}",
        layout.rect, layout.content_offset
    ));
    for child in &layout.children {
        boxes_of(child, depth + 1, lines);
    }
}

fn semantics_of(node: &SemanticsNode, depth: usize, lines: &mut Vec<String>) {
    lines.push(format!("{depth} semantics {:?}", node.bounds));
    for child in &node.children {
        semantics_of(child, depth + 1, lines);
    }
}

fn at(scroll: f32, second: f32, height: f32) -> Place {
    Place {
        scroll,
        second,
        height,
    }
}

#[test]
fn a_scrolled_layout_is_the_one_a_new_composition_has_there() {
    let places = [
        at(12.0, 0.0, 30.0),
        at(45.5, 20.0, 30.0),
        at(45.5, 31.25, 30.0),
        // A row of the content grows in the frame of a scroll.
        at(60.0, 20.0, 50.0),
        at(61.0, 20.0, 50.0),
        // It shrinks with no scroll.
        at(61.0, 20.0, 24.0),
        at(30.0, 5.0, 24.0),
        at(30.0, 5.0, 40.0),
        at(33.0, 5.0, 24.0),
        // Past the end.
        at(9000.0, 9000.0, 24.0),
        at(9000.0, 9000.0, 60.0),
        at(0.0, 0.0, 60.0),
    ];
    for shape in SHAPES {
        let mut live = Run::start(shape, START);
        for place in places {
            live.screen.go_to(place);
            live.shell.update();
            let stands = Place {
                scroll: live.screen.scroll.value_non_reactive(),
                second: live.screen.second.value_non_reactive(),
                height: place.height,
            };
            let mut new = Run::start(shape, stands);
            assert_eq!(
                live.lies(),
                new.lies(),
                "{shape:?} after it went to {place:?}"
            );
            // A column that no measure reached has no end yet.
            if shape != Shape::Hidden {
                assert_eq!(
                    live.screen.scroll.max_value(),
                    new.screen.scroll.max_value(),
                    "the end of the scroll of {shape:?} at {place:?}"
                );
            }
        }
        assert_eq!(live.checks.mismatches.get(), 0, "scene of {shape:?}");
    }
}

// Asks for a whole measure of the scrolled node when its state changes.
#[composable]
fn MeasureAgain(asked: MutableState<u32>, node: Rc<Cell<Option<NodeId>>>) {
    let asked = asked.get();
    SideEffect(move || {
        if asked != 0
            && let Some(node) = node.get()
        {
            schedule_layout_repass(node);
        }
    });
}

// A drag past the start of a scroll stretches the content away from the edge
// and lets it come back, which a whole measure of the node places alike.
#[test]
fn a_stretched_scroll_places_its_content_as_a_whole_measure_does() {
    let scrolled = Rc::new(Cell::new(None));
    let ask = Rc::new(Cell::new(None));
    let mut run = Run::start_with(Shape::Column, START, {
        let (scrolled, ask) = (Rc::clone(&scrolled), Rc::clone(&ask));
        move || {
            let asked = rememberMutableStateOf(|| 0u32);
            ask.set(Some(asked));
            MeasureAgain(asked, Rc::clone(&scrolled));
        }
    });
    scrolled.set(Some(run.screen.node));
    let ask: MutableState<u32> = ask.get().expect("the screen is composed");
    run.shell.set_pointer_source(PointerSource::Touch);
    run.shell.pointer_pressed_at_position(90.0, 40.0);
    let mut offsets = Vec::new();
    for step in 1..30u16 {
        if step < 8 {
            run.shell.set_cursor(90.0, 40.0 + f32::from(step) * 9.0);
        } else if step == 8 {
            run.shell.pointer_released();
        }
        run.shell
            .update_at_frame_time_nanos(u64::from(step) * 16_000_000);
        let moved = run.lies();
        ask.set(u32::from(step));
        run.shell.update_without_frame();
        assert_eq!(moved, run.lies(), "frame {step} of the drag");
        offsets.push(moved);
    }
    offsets.dedup();
    assert!(offsets.len() > 6, "the drag moved the content");
}
