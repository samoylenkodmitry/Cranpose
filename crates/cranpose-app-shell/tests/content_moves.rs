// A scroll moves the content of its node and keeps every measurement: the
// layout after it is the one that a new composition has at the same offsets,
// whatever lies around the scroll and whatever else changes in its frame.

use std::{
    cell::{Cell, RefCell},
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
};

use cranpose_app_shell::{AppShell, PointerSource};
use cranpose_core::{
    MutableState, NodeId, SideEffect, mutableStateOf, remember, rememberMutableStateOf,
};
use cranpose_foundation::{
    DelegatableNode, LayoutModifierNode, ModifierNode, ModifierNodeContext, ModifierNodeElement,
    NodeCapabilities, NodeState,
};
use cranpose_macros::composable;
use cranpose_ui::{
    Box, BoxSpec, BoxWithConstraints, Column, ColumnSpec, Layout, LayoutBox,
    LayoutModifierMeasureResult, Measurable, Modifier, Row, RowSpec, ScrollState, SemanticsNode,
    schedule_layout_repass,
};
use cranpose_ui_graphics::{Color, GraphicsLayer, Size};
use cranpose_ui_layout::{
    AlignmentLines, Constraints, Measurables, MeasurePolicy, MeasureResult, MeasureScope, Placement,
};

mod support;
use support::{CheckingRenderer, SceneChecks, checking_shell};

const GREY: Color = Color(0.5, 0.5, 0.5, 1.0);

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

// The states of a screen, which its shapes read.
#[derive(Clone, Copy, PartialEq)]
struct States {
    scroll: ScrollState,
    second: ScrollState,
    height: MutableState<f32>,
}

#[derive(Clone, Copy, PartialEq)]
struct Screen {
    states: States,
    // The node that holds the first scroll.
    node: NodeId,
}

impl Screen {
    fn go_to(&self, place: Place) {
        self.states.scroll.scroll_to(place.scroll);
        self.states.second.scroll_to(place.second);
        self.states.height.set(place.height);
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
    // The padding of the content is half the height.
    Padding,
    // Modifiers put the first baseline of the content 40 under their top: the
    // baseline of a label, and one that the layout gives itself.
    LabelBaseline,
    OwnBaseline,
    // A modifier narrows the content by the offset, in a box that is four
    // heights wide.
    Narrowed,
    // The modifier measures the content whole before and after that.
    NarrowedBetween,
}

const SHAPES: [Shape; 18] = [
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
    Shape::Padding,
    Shape::LabelBaseline,
    Shape::OwnBaseline,
    Shape::Narrowed,
    Shape::NarrowedBetween,
];

// How a layout of the test measures.
trait Laid: Clone + PartialEq + 'static {
    fn lay(&self, measurables: Measurables<'_>, constraints: Constraints) -> MeasureResult;

    fn intrinsic(&self) -> Size {
        Size::default()
    }
}

#[derive(Clone, PartialEq)]
struct Lays<T>(T);

impl<T: Laid> MeasurePolicy for Lays<T> {
    fn measure(
        &self,
        _scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
    ) -> MeasureResult {
        self.0.lay(measurables, constraints)
    }

    fn min_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        self.0.intrinsic().width
    }

    fn max_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        self.0.intrinsic().width
    }

    fn min_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        self.0.intrinsic().height
    }

    fn max_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        self.0.intrinsic().height
    }
}

// A leaf whose baselines lie 8 under its top.
#[derive(Clone, PartialEq)]
struct Label {
    width: f32,
    height: f32,
}

impl Laid for Label {
    fn lay(&self, _measurables: Measurables<'_>, _constraints: Constraints) -> MeasureResult {
        let size = Size {
            width: self.width,
            height: self.height,
        };
        MeasureResult::new(size, Vec::new())
            .with_alignment_lines(AlignmentLines::new(Some(8.0), Some(8.0)))
    }

    fn intrinsic(&self) -> Size {
        Size {
            width: self.width,
            height: self.height,
        }
    }
}

// Children one under the other, `height` of a state apart. The layout gives a
// baseline of its own.
#[derive(Clone, PartialEq)]
struct Apart(MutableState<f32>);

impl Laid for Apart {
    fn lay(&self, measurables: Measurables<'_>, constraints: Constraints) -> MeasureResult {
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
            .with_alignment_lines(AlignmentLines::new(Some(13.0), None))
    }
}

// A leaf as high as a scroll's offset.
#[derive(Clone, PartialEq)]
struct ScrolledFar(ScrollState);

impl Laid for ScrolledFar {
    fn lay(&self, _measurables: Measurables<'_>, _constraints: Constraints) -> MeasureResult {
        let size = Size {
            width: 6.0,
            height: self.0.value(),
        };
        MeasureResult::new(size, Vec::new())
    }
}

// Puts the first baseline of the content 40 under the top.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct BaselineAt40;

#[derive(Default)]
struct BaselineAt40Node(NodeState);

impl DelegatableNode for BaselineAt40Node {
    fn node_state(&self) -> &NodeState {
        &self.0
    }
}

impl ModifierNode for BaselineAt40Node {
    fn as_layout_node(&self) -> Option<&dyn LayoutModifierNode> {
        Some(self)
    }

    fn as_layout_node_mut(&mut self) -> Option<&mut dyn LayoutModifierNode> {
        Some(self)
    }
}

impl LayoutModifierNode for BaselineAt40Node {
    fn measure(
        &self,
        _: &mut dyn ModifierNodeContext,
        measurable: &dyn Measurable,
        constraints: Constraints,
    ) -> LayoutModifierMeasureResult {
        let content = measurable.measure(constraints);
        let baseline = content.alignment_lines().first_baseline();
        let size = Size {
            width: content.width(),
            height: content.height(),
        };
        LayoutModifierMeasureResult::new(size, 0.0, 40.0 - baseline.unwrap_or_default())
    }
}

impl ModifierNodeElement for BaselineAt40 {
    type Node = BaselineAt40Node;

    fn create(&self) -> BaselineAt40Node {
        BaselineAt40Node::default()
    }

    fn update(&self, _: &mut BaselineAt40Node) {}

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::LAYOUT
    }
}

// Gives the content a width that the scroll's offset takes from, and asks for
// nothing when the offset changes. It may measure the content whole before and
// after that.
#[derive(Clone, Copy, PartialEq)]
struct NarrowedBy {
    scroll: ScrollState,
    between: bool,
}

impl std::hash::Hash for NarrowedBy {
    fn hash<H: std::hash::Hasher>(&self, _: &mut H) {}
}

impl std::fmt::Debug for NarrowedBy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NarrowedBy")
    }
}

struct NarrowedByNode(NarrowedBy, NodeState);

impl DelegatableNode for NarrowedByNode {
    fn node_state(&self) -> &NodeState {
        &self.1
    }
}

impl ModifierNode for NarrowedByNode {
    fn as_layout_node(&self) -> Option<&dyn LayoutModifierNode> {
        Some(self)
    }

    fn as_layout_node_mut(&mut self) -> Option<&mut dyn LayoutModifierNode> {
        Some(self)
    }
}

impl LayoutModifierNode for NarrowedByNode {
    fn measure(
        &self,
        _: &mut dyn ModifierNodeContext,
        measurable: &dyn Measurable,
        constraints: Constraints,
    ) -> LayoutModifierMeasureResult {
        let NarrowedBy { scroll, between } = self.0;
        let measure = |max_width| {
            measurable.measure(Constraints {
                min_width: 0.0,
                max_width,
                ..constraints
            })
        };
        let narrow = (constraints.max_width - scroll.value_non_reactive()).max(10.0);
        let content = if between {
            measure(constraints.max_width);
            measure(narrow);
            measure(constraints.max_width)
        } else {
            measure(narrow)
        };
        let size = Size {
            width: constraints.max_width,
            height: content.height(),
        };
        LayoutModifierMeasureResult::new(size, 0.0, 0.0)
    }
}

impl ModifierNodeElement for NarrowedBy {
    type Node = NarrowedByNode;

    fn create(&self) -> NarrowedByNode {
        NarrowedByNode(*self, NodeState::default())
    }

    fn update(&self, node: &mut NarrowedByNode) {
        node.0 = *self;
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::LAYOUT
    }
}

#[composable]
fn Labels(count: usize, width: f32, height: f32) {
    for _ in 0..count {
        Layout(
            Modifier::empty().background(GREY).clickable(|_| {}),
            Lays(Label { width, height }),
            || {},
        );
    }
}

// Shows its child while the state is over 25.
#[derive(Clone, PartialEq)]
struct ShownOver25(MutableState<f32>);

impl Laid for ShownOver25 {
    fn lay(&self, measurables: Measurables<'_>, constraints: Constraints) -> MeasureResult {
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
}

// Labels in layers of their own: turned, moved, and in a container.
#[composable]
fn Layers() {
    let label = Label {
        width: 40.0,
        height: 20.0,
    };
    let turned = GraphicsLayer {
        rotation_z: 20.0,
        scale_x: 1.5,
        ..GraphicsLayer::default()
    };
    let moved = GraphicsLayer {
        translation_x: 3.0,
        translation_y: 2.5,
        alpha: 0.5,
        ..GraphicsLayer::default()
    };
    for layer in [turned, moved] {
        let inner = label.clone();
        Box(
            Modifier::empty()
                .graphics_layer_value(layer)
                .background(GREY),
            BoxSpec::default(),
            move || {
                Layout(
                    Modifier::empty().background(GREY),
                    Lays(inner.clone()),
                    || {},
                );
            },
        );
    }
    Column(
        Modifier::empty().background(GREY),
        ColumnSpec::default(),
        || Labels(2, 30.0, 10.0),
    );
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
    Layers();
    Labels(12, 60.0, 30.0);
}

fn at_40() -> Modifier {
    Modifier::with_element(BaselineAt40)
}

// Fills its parent and scrolls labels that never change.
#[composable]
fn Scrolled(scroll: ScrollState) {
    Column(
        Modifier::empty()
            .fill_max_size()
            .vertical_scroll(scroll, false),
        ColumnSpec::default(),
        || {
            Labels(7, 60.0, 30.0);
            Layers();
            Labels(7, 60.0, 30.0);
        },
    );
}

fn whole() -> Modifier {
    Modifier::empty().size(Size {
        width: 120.0,
        height: 100.0,
    })
}

// The modifiers of a shape that is a column of rows.
fn column_modifier(shape: Shape, states: States) -> Option<Modifier> {
    let States { scroll, second, .. } = states;
    Some(match shape {
        Shape::Column | Shape::Bar => whole().vertical_scroll(scroll, false),
        Shape::Reversed => whole().vertical_scroll(scroll, true),
        Shape::PaddedOutside => whole().padding(7.0).vertical_scroll(scroll, false),
        Shape::PaddedInside => whole().vertical_scroll(scroll, false).padding(7.0),
        Shape::BothWays => whole()
            .vertical_scroll(scroll, false)
            .horizontal_scroll(second, false)
            .width(200.0),
        Shape::Baseline => Modifier::empty()
            .align_by_baseline()
            .height(60.0)
            .vertical_scroll(scroll, false),
        Shape::LabelBaseline => whole().then(at_40()).vertical_scroll(scroll, false),
        _ => return None,
    })
}

// The scroll of a shape that lies in no other layout.
#[composable]
fn ScrollAlone(shape: Shape, states: States) -> Option<NodeId> {
    let States {
        scroll,
        second,
        height,
    } = states;
    let scrolled = whole().vertical_scroll(scroll, false);
    Some(match shape {
        Shape::Row => Row(
            whole().horizontal_scroll(scroll, false),
            RowSpec::default(),
            move || Rows(height),
        ),
        Shape::RowInColumn => Column(scrolled, ColumnSpec::default(), move || {
            Labels(1, 60.0, 30.0);
            Row(
                Modifier::empty().horizontal_scroll(second, false),
                RowSpec::default(),
                move || Rows(height),
            );
            Rows(height);
        }),
        Shape::Policy => Layout(scrolled, Lays(Apart(height)), || Labels(9, 60.0, 30.0)),
        Shape::Padding => Column(
            scrolled.padding(height.get() / 2.0),
            ColumnSpec::default(),
            || Labels(14, 60.0, 30.0),
        ),
        Shape::OwnBaseline => Layout(
            whole().then(at_40()).vertical_scroll(scroll, false),
            Lays(Apart(height)),
            || Labels(9, 60.0, 30.0),
        ),
        _ => return None,
    })
}

// The layout that holds the scroll of any other shape.
#[composable]
fn ScrollInside(shape: Shape, states: States) -> NodeId {
    let States { scroll, height, .. } = states;
    match shape {
        Shape::Subcomposed => BoxWithConstraints(whole(), move |_| {
            Scrolled(scroll);
        }),
        Shape::Hidden => Layout(whole(), Lays(ShownOver25(height)), move || {
            Scrolled(scroll);
        }),
        Shape::Narrowed | Shape::NarrowedBetween => {
            let size = Size {
                width: height.get() * 4.0,
                height: 100.0,
            };
            Box(
                Modifier::empty().size(size),
                BoxSpec::default(),
                move || Narrowed(scroll, shape == Shape::NarrowedBetween),
            )
        }
        _ => {
            let size = Size {
                width: 120.0,
                height: height.get() * 4.0,
            };
            Box(
                Modifier::empty().size(size),
                BoxSpec::default(),
                move || Scrolled(scroll),
            )
        }
    }
}

// Scrolls labels and a bar as wide as `NarrowedBy` lets it be.
#[composable]
fn Narrowed(scroll: ScrollState, between: bool) {
    let narrowed = Modifier::empty()
        .fill_max_size()
        .vertical_scroll(scroll, false)
        .then(Modifier::with_element(NarrowedBy { scroll, between }));
    Column(narrowed, ColumnSpec::default(), || {
        let bar = Modifier::empty().fill_max_width().height(20.0);
        Labels(7, 60.0, 30.0);
        Box(bar.background(GREY), BoxSpec::default(), || {});
        Labels(7, 60.0, 30.0);
    });
}

// What stands beside the scroll.
#[composable]
fn Beside(shape: Shape, scroll: ScrollState) {
    if shape == Shape::Bar {
        Layout(Modifier::empty(), Lays(ScrolledFar(scroll)), || {});
    }
    if shape == Shape::Baseline {
        let label = Label {
            width: 20.0,
            height: 20.0,
        };
        Layout(Modifier::empty().align_by_baseline(), Lays(label), || {});
    }
}

#[composable]
fn ScrolledScreen(shape: Shape, start: Place, captured: Captured) {
    let states = remember(move || States {
        scroll: ScrollState::new(start.scroll),
        second: ScrollState::new(start.second),
        height: mutableStateOf(start.height),
    })
    .with(|states| *states);
    let node = Rc::new(RefCell::new(None));
    let found = Rc::clone(&node);
    Row(
        Modifier::empty().padding(10.0),
        RowSpec::default(),
        move || {
            Labels(1, 20.0, 20.0);
            let scrolled = if let Some(modifier) = column_modifier(shape, states) {
                let height = states.height;
                Column(modifier, ColumnSpec::default(), move || Rows(height))
            } else if let Some(alone) = ScrollAlone(shape, states) {
                alone
            } else {
                ScrollInside(shape, states)
            };
            Beside(shape, states.scroll);
            *found.borrow_mut() = Some(scrolled);
        },
    );
    *captured.borrow_mut() = node.borrow().map(|node| Screen { states, node });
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
        // A scroll in the frame that hides what scrolls, then no scroll.
        at(33.0, 5.0, 24.0),
        at(33.0, 5.0, 40.0),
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
                scroll: live.screen.states.scroll.value_non_reactive(),
                second: live.screen.states.second.value_non_reactive(),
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
                    live.screen.states.scroll.max_value(),
                    new.screen.states.scroll.max_value(),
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

// A layout as high as a value that is no state, so its owner asks for the
// measure.
#[derive(Clone)]
struct Told(Rc<Cell<f32>>);

impl PartialEq for Told {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Laid for Told {
    fn lay(&self, measurables: Measurables<'_>, constraints: Constraints) -> MeasureResult {
        let child = measurables.at(0).measure(constraints);
        let size = Size {
            width: child.width(),
            height: self.0.get(),
        };
        MeasureResult::new(size, vec![Placement::new(child.node_id(), 0.0, 0.0, 0.0)])
    }
}

// What the owner of the layout does once it is composed, in this order.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Asks {
    ScrollThenMeasure(f32),
    MeasureThenScroll(f32),
    Measure,
    Nothing,
}

#[derive(Clone, Copy, PartialEq)]
struct ToldStates {
    scroll: ScrollState,
    asks: MutableState<Asks>,
    // Over 25 while the layout is measured.
    shown: MutableState<f32>,
}

#[composable]
fn ToldScreen(told: Told, states_out: Rc<Cell<Option<ToldStates>>>) {
    let states = remember(|| ToldStates {
        scroll: ScrollState::new(0.0),
        asks: mutableStateOf(Asks::Nothing),
        shown: mutableStateOf(30.0),
    })
    .with(|states| *states);
    states_out.set(Some(states));
    let node = Rc::new(Cell::new(None));
    let found = Rc::clone(&node);
    Row(Modifier::empty(), RowSpec::default(), move || {
        let (found, told) = (Rc::clone(&found), told.clone());
        Layout(
            Modifier::empty(),
            Lays(ShownOver25(states.shown)),
            move || {
                let whole = Modifier::empty().size(Size {
                    width: 120.0,
                    height: 100.0,
                });
                found.set(Some(Layout(
                    whole.vertical_scroll(states.scroll, false),
                    Lays(told.clone()),
                    || Labels(1, 60.0, 30.0),
                )));
            },
        );
    });
    let node = node.get().expect("the layout is composed");
    let (asks, scroll) = (states.asks.get(), states.scroll);
    SideEffect(move || match asks {
        Asks::ScrollThenMeasure(to) => {
            scroll.scroll_to(to);
            schedule_layout_repass(node);
        }
        Asks::MeasureThenScroll(to) => {
            schedule_layout_repass(node);
            scroll.scroll_to(to);
        }
        Asks::Measure => schedule_layout_repass(node),
        Asks::Nothing => {}
    });
}

#[test]
fn a_scroll_takes_no_measure_away() {
    for order in [Asks::ScrollThenMeasure, Asks::MeasureThenScroll] {
        let told = Told(Rc::new(Cell::new(300.0)));
        let found = Rc::new(Cell::new(None));
        let (mut shell, _) = checking_shell(false, {
            let (told, found) = (told.clone(), Rc::clone(&found));
            move || ToldScreen(told.clone(), Rc::clone(&found))
        });
        shell.update();
        let states: ToldStates = found.get().expect("the screen is composed");
        let ends = || {
            (
                states.scroll.value_non_reactive(),
                states.scroll.max_value(),
            )
        };
        assert_eq!(ends(), (0.0, 200.0));
        for (height, to) in [(300.0, 20.0), (420.0, 35.0), (260.0, 50.0), (500.0, 51.0)] {
            told.0.set(height);
            states.asks.set(order(to));
            shell.update();
            assert_eq!(ends(), (to, height - 100.0), "{:?}", order(to));
        }
        states.scroll.scroll_to(51.5);
        shell.update();
        assert_eq!(ends(), (51.5, 400.0));
        // The frame that asks for the measure hides the layout, so the measure
        // waits for the frame that shows it, which scrolls too.
        told.0.set(700.0);
        states.shown.set(0.0);
        states.asks.set(Asks::Measure);
        shell.update();
        assert_eq!(ends(), (51.5, 400.0));
        states.shown.set(30.0);
        states.scroll.scroll_to(52.0);
        shell.update();
        assert_eq!(ends(), (52.0, 600.0));
    }
}

// As high as its state. Its measure panics while it is told to.
#[derive(Clone)]
struct Breaks {
    panics: Rc<Cell<bool>>,
    height: MutableState<f32>,
}

impl PartialEq for Breaks {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.panics, &other.panics) && self.height == other.height
    }
}

impl Laid for Breaks {
    fn lay(&self, _: Measurables<'_>, _: Constraints) -> MeasureResult {
        let height = self.height.get();
        assert!(!self.panics.get(), "the measure is told to fail");
        let size = Size {
            width: 10.0,
            height,
        };
        MeasureResult::new(size, Vec::new())
    }
}

#[composable]
fn BreaksBetween(breaks: Breaks, scrolls: [ScrollState; 2]) {
    Row(
        Modifier::empty().fill_max_size(),
        RowSpec::default(),
        move || {
            let breaks = breaks.clone();
            let column = |scroll| {
                let size = Size {
                    width: 60.0,
                    height: 100.0,
                };
                Column(
                    Modifier::empty().size(size).vertical_scroll(scroll, false),
                    ColumnSpec::default(),
                    || Labels(9, 60.0, 30.0),
                );
            };
            column(scrolls[0]);
            Layout(Modifier::empty(), Lays(breaks), || {});
            column(scrolls[1]);
        },
    );
}

// The top of the first label of each column.
fn first_labels_of(layout: &LayoutBox, tops: &mut Vec<f32>) {
    if layout.children.len() == 9 {
        tops.push(layout.children[0].rect.y);
    }
    for child in &layout.children {
        first_labels_of(child, tops);
    }
}

#[test]
fn a_scroll_of_a_pass_that_panicked_comes_with_the_next_scroll() {
    for scrolled in [0, 1] {
        let found = Rc::new(Cell::new(None));
        let panics = Rc::new(Cell::new(false));
        let (mut shell, _) = checking_shell(false, {
            let (found, panics) = (Rc::clone(&found), Rc::clone(&panics));
            move || {
                let scrolls = remember(|| [ScrollState::new(0.0), ScrollState::new(0.0)])
                    .with(|scrolls| *scrolls);
                let height = rememberMutableStateOf(|| 20.0f32);
                found.set(Some((scrolls, height)));
                let panics = Rc::clone(&panics);
                BreaksBetween(Breaks { panics, height }, scrolls);
            }
        });
        shell.update();
        let (scrolls, height) = found.get().expect("the screen is composed");
        panics.set(true);
        height.set(30.0);
        scrolls[scrolled].scroll_to(40.0);
        let update = catch_unwind(AssertUnwindSafe(|| shell.update()));
        assert!(update.is_err(), "the measure fails");
        panics.set(false);
        scrolls[1 - scrolled].scroll_to(25.0);
        shell.update();
        let mut tops = Vec::new();
        first_labels_of(shell.layout_tree().expect("a layout").root(), &mut tops);
        let moved = scrolls.map(|scroll| -scroll.value_non_reactive());
        assert_eq!(tops, moved, "column {scrolled} moved first");
    }
}
