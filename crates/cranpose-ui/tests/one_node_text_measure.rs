use std::{
    cell::{Cell, RefCell},
    fmt,
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_foundation::{
    DelegatableNode, LayoutModifierNode, LeafHoldRequest, LeafMeasureResult,
    Measurable as FoundationMeasurable, ModifierNode, ModifierNodeContext, ModifierNodeElement,
    NodeCapabilities, NodeState,
};
use cranpose_ui::{
    Alignment, AlignmentLines, BasicTextWithOptions, Box, BoxSpec, Color, Constraints, Layout,
    LayoutBox, LayoutModifierMeasureResult, LayoutTree, Modifier, Rect, Row, RowSpec,
    SemanticsNode, SemanticsRole, Size, Text, TextLayoutOptions, TextModifierElement, TextOverflow,
    WindowRootDescriptor, build_layout_tree_from_applier, build_semantics_tree_from_applier,
    density::{Density, ProvideDensity},
    layout::policies::{BoxMeasurePolicy, EmptyMeasurePolicy},
    text::{AnnotatedString, LinkAnnotation, TextAlign},
    window_roots,
};
use cranpose_ui_layout::{
    AxisHold, BoundRange, ConstraintsHold, MeasurableRef, Measurables, MeasurePolicy,
    MeasureResult, MeasureScope, Placement, VerticalAlignment, WrappedHold,
};

use crate::{
    directional_layout::tagged,
    text_contract::{CHAR_WIDTH, contract_style},
    text_measured_layout_integration::layout_composition,
};

const VIEWPORT: Size = Size {
    width: 320.0,
    height: 160.0,
};

macro_rules! zero_intrinsics {
    () => {
        fn max_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
            0.0
        }
        fn min_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
            0.0
        }
        fn max_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
            0.0
        }
        fn min_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
            0.0
        }
    };
}

// Wraps its single child at the constraints given to it and forwards the
// child's `ConstraintsHold` so tests observe when `TextModifierNode` holds vs
// remeasures.
#[derive(Clone)]
struct HoldProbeParent {
    runs: Rc<Cell<usize>>,
    seen: Rc<Cell<(Size, AlignmentLines)>>,
}

impl HoldProbeParent {
    fn new() -> Self {
        Self {
            runs: Rc::default(),
            seen: Rc::default(),
        }
    }
}

impl PartialEq for HoldProbeParent {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.runs, &other.runs) && Rc::ptr_eq(&self.seen, &other.seen)
    }
}

impl MeasurePolicy for HoldProbeParent {
    fn measure(
        &self,
        _: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
    ) -> MeasureResult {
        self.runs.set(self.runs.get() + 1);
        let child = measurables.iter().next().expect("probe child");
        let placeable = child.measure(constraints);
        let size = Size::new(placeable.width(), placeable.height());
        self.seen.set((size, placeable.alignment_lines()));
        MeasureResult::new(
            size,
            vec![Placement::new(placeable.node_id(), 0.0, 0.0, 0.0)],
        )
    }

    fn measure_hold(
        &self,
        measurables: Measurables<'_>,
        _: Constraints,
        _: Size,
    ) -> Option<ConstraintsHold> {
        measurables
            .iter()
            .next()
            .and_then(MeasurableRef::measured_hold)
            .map(|(_, hold)| hold)
    }

    zero_intrinsics!();
}

// Forces exact incoming `constraints` onto its single child so the test can
// drive `HoldProbeParent` through arbitrary `min`/`max` steps without
// rebuilding `HoldProbeParent`'s own `MeasurePolicy`.
#[derive(Clone, PartialEq)]
struct ConstrainedHost(Constraints);

impl MeasurePolicy for ConstrainedHost {
    fn measure(
        &self,
        _: &dyn MeasureScope,
        measurables: Measurables<'_>,
        _: Constraints,
    ) -> MeasureResult {
        let child = measurables.iter().next().expect("hosted child");
        let placeable = child.measure(self.0);
        MeasureResult::new(
            Size::new(placeable.width(), placeable.height()),
            vec![Placement::new(placeable.node_id(), 0.0, 0.0, 0.0)],
        )
    }

    zero_intrinsics!();
}

// Returns the laid-out rect of the tagged node.
fn rect_of(layout: &LayoutTree, tag: &str) -> (f32, f32, f32, f32) {
    let rect = tagged(layout.root(), tag).rect;
    (rect.x, rect.y, rect.width, rect.height)
}

fn fresh_text_measure(
    text: &str,
    modifier: Modifier,
    options: TextLayoutOptions,
    constraints: Constraints,
    density: Density,
) -> (Size, AlignmentLines) {
    let probe = HoldProbeParent::new();
    let seen = Rc::clone(&probe.seen);
    let owned = text.to_owned();
    let mut composition = cranpose_ui::run_test_composition(move || {
        let owned = owned.clone();
        let modifier = modifier.clone();
        let probe = probe.clone();
        ProvideDensity(density, move || {
            let owned = owned.clone();
            let modifier = modifier.clone();
            Layout(Modifier::empty(), ConstrainedHost(constraints), move || {
                let owned = owned.clone();
                let modifier = modifier.clone();
                Layout(Modifier::empty(), probe.clone(), move || {
                    BasicTextWithOptions(
                        owned.clone(),
                        modifier.clone(),
                        contract_style(),
                        options,
                    );
                });
            });
        });
    });
    layout_composition(&mut composition, VIEWPORT);
    seen.get()
}

fn run_one_node_hold_steps(
    modifier_factory: fn() -> Modifier,
    options: TextLayoutOptions,
    density: Density,
    steps: &[(&'static str, Constraints, usize)],
) {
    let probe = HoldProbeParent::new();
    let (runs, seen) = (Rc::clone(&probe.runs), Rc::clone(&probe.seen));
    let slot = Rc::new(Cell::new(None));
    let states = Rc::clone(&slot);
    let (initial_text, initial_constraints, _) = steps[0];
    let mut composition = cranpose_ui::run_test_composition(move || {
        let text = cranpose_core::rememberMutableStateOf(|| initial_text.to_owned());
        let constraints = cranpose_core::rememberMutableStateOf(move || initial_constraints);
        states.set(Some((text, constraints)));
        let probe = probe.clone();
        ProvideDensity(density, move || {
            let probe = probe.clone();
            Layout(
                Modifier::empty(),
                ConstrainedHost(constraints.get()),
                move || {
                    let probe = probe.clone();
                    Layout(Modifier::empty(), probe, move || {
                        BasicTextWithOptions(
                            text.value(),
                            modifier_factory(),
                            contract_style(),
                            options,
                        );
                    });
                },
            );
        });
    });
    let (text_state, constraints_state) = slot.take().expect("probe states");
    for &(label, constraints, expected_runs) in steps {
        text_state.set_value(label.to_owned());
        constraints_state.set(constraints);
        while composition.process_invalid_scopes().expect("recompose") {}
        layout_composition(&mut composition, VIEWPORT);
        let expected = fresh_text_measure(label, modifier_factory(), options, constraints, density);
        assert_eq!(
            seen.get(),
            expected,
            "measurement mismatch for {label:?} under {constraints:?}"
        );
        assert_eq!(
            runs.get(),
            expected_runs,
            "hold reuse mismatch for {label:?} under {constraints:?}"
        );
    }
}

#[test]
fn one_node_text_initial_measure_and_hold_reuse_consistent_across_resizes() {
    let steps = [
        ("aaaa bbbb", Constraints::loose(200.0, 100.0), 1),
        // Narrower max_width still fits on one line: hold reuses Frame-0 measure.
        ("aaaa bbbb", Constraints::loose(120.0, 100.0), 1),
        ("aaaa bbbb", Constraints::loose(60.0, 100.0), 1),
        // Raising min_width away from 0.0 leaves `BoundRange::exactly(0.0)` and remeasures.
        (
            "aaaa bbbb",
            Constraints {
                min_width: 40.0,
                max_width: 60.0,
                min_height: 0.0,
                max_height: 100.0,
            },
            2,
        ),
        // Tighter than single-line width (54.0): breaks hold and wraps to 2 lines.
        ("aaaa bbbb", Constraints::loose(40.0, 100.0), 3),
        // Wider room that still wraps into the same 2 lines stays inside hold.
        ("aaaa bbbb", Constraints::loose(50.0, 100.0), 3),
        // Raising min_width past wrapped width (24.0) leaves hold and remeasures.
        (
            "aaaa bbbb",
            Constraints {
                min_width: 30.0,
                max_width: 50.0,
                min_height: 0.0,
                max_height: 100.0,
            },
            4,
        ),
    ];
    for modifier_factory in [
        Modifier::empty as fn() -> Modifier,
        || Modifier::empty().background(Color::RED),
        || Modifier::empty().padding(0.0),
    ] {
        run_one_node_hold_steps(
            modifier_factory,
            TextLayoutOptions::default(),
            Density::new(1.0, 1.0),
            &steps,
        );
    }
}

#[test]
fn one_node_text_flag_changed_updates_with_and_without_held_constraints() {
    // When constraints previously moved / parent watches hold (`needs_hold()`),
    // a `FLAG_CHANGED` text update must still compute its new `ConstraintsHold`.
    let held_steps = [
        ("aaaa", Constraints::loose(100.0, 100.0), 1),
        // Move constraints inside initial hold to mark `CONSTRAINTS_MOVE_BIT` + watch.
        ("aaaa", Constraints::loose(120.0, 100.0), 1),
        // Update text in place (`FLAG_CHANGED` set) at the same constraints.
        ("dddddd", Constraints::loose(120.0, 100.0), 2),
        // Moving constraints inside the NEW text's hold must still reuse (runs stays 2).
        ("dddddd", Constraints::loose(160.0, 100.0), 2),
        // Dropping max_width below 36.0 leaves the new hold and remeasures.
        ("dddddd", Constraints::loose(20.0, 100.0), 3),
    ];
    run_one_node_hold_steps(
        Modifier::empty,
        TextLayoutOptions::default(),
        Density::new(1.0, 1.0),
        &held_steps,
    );

    // Without prior constraint movement or hold watch (`!needs_hold()`), repeated
    // in-place text updates followed by constraint resizes still match fresh layout.
    let slot = Rc::new(Cell::new(None));
    let states = Rc::clone(&slot);
    let mut composition = cranpose_ui::run_test_composition(move || {
        let text = cranpose_core::rememberMutableStateOf(|| "aaaa".to_owned());
        let width = cranpose_core::rememberMutableStateOf(|| 100.0_f32);
        states.set(Some((text, width)));
        Box(
            Modifier::empty().width(width.get()),
            BoxSpec::default(),
            move || {
                Text(
                    text.value(),
                    Modifier::empty().content_description("ticker"),
                    contract_style(),
                );
            },
        );
    });
    layout_composition(&mut composition, VIEWPORT);
    let (text_state, width_state) = slot.take().expect("ticker states");
    for (label, width) in [
        ("aaaa bbbb", 100.0),
        ("aaaa bbbb", 40.0),
        ("cc", 40.0),
        ("cc", 80.0),
        ("dddd eeee", 80.0),
    ] {
        text_state.set_value(label.to_owned());
        width_state.set(width);
        while composition.process_invalid_scopes().expect("recompose") {}
        let layout = layout_composition(&mut composition, VIEWPORT);
        let mut fresh = cranpose_ui::run_test_composition(move || {
            Box(
                Modifier::empty().width(width),
                BoxSpec::default(),
                move || {
                    Text(
                        label,
                        Modifier::empty().content_description("ticker"),
                        contract_style(),
                    );
                },
            );
        });
        let fresh = layout_composition(&mut fresh, VIEWPORT);
        assert_eq!(
            rect_of(&layout, "ticker"),
            rect_of(&fresh, "ticker"),
            "ticker mismatch for {label:?} at width {width}"
        );
    }
}

#[test]
fn one_node_text_fractional_density_clamped_and_scale_down_holds_match_general_chain() {
    // At density 1.75 with `soft_wrap: false`, `"aaaa"` stays single-line (24.0);
    // clamping to non-grid `max_width = 20.1` causes `own(...)` in
    // `text_constraints_hold` to return `None`, so widening to `20.5` and `30.0`
    // remeasures while `40.0` reuses the unconstrained hold.
    let single_line = TextLayoutOptions {
        soft_wrap: false,
        ..TextLayoutOptions::default()
    };
    let fractional_steps = [
        ("aaaa", Constraints::loose(20.1, 100.0), 1),
        ("aaaa", Constraints::loose(20.5, 100.0), 2),
        ("aaaa", Constraints::loose(30.0, 100.0), 3),
        ("aaaa", Constraints::loose(40.0, 100.0), 3),
    ];
    for modifier_factory in [Modifier::empty as fn() -> Modifier, || {
        Modifier::empty().padding(0.0)
    }] {
        run_one_node_hold_steps(
            modifier_factory,
            single_line,
            Density::new(1.75, 1.0),
            &fractional_steps,
        );
    }

    // `TextOverflow::ScaleDown` uses `Many` cache and finite `max_height` hold.
    let scale_down = TextLayoutOptions {
        overflow: TextOverflow::ScaleDown {
            min_font_size_sp: 5.0,
        },
        soft_wrap: false,
        max_lines: 1,
        min_lines: 1,
    };
    let scale_down_steps = [
        ("aaaa", Constraints::loose(100.0, 20.0), 1),
        ("aaaa", Constraints::loose(140.0, 20.0), 1),
        ("aaaa", Constraints::loose(140.0, 15.0), 2),
        ("aaaa", Constraints::loose(100.0, 6.0), 3),
        ("aaaa", Constraints::loose(140.0, 6.0), 3),
    ];
    for modifier_factory in [Modifier::empty as fn() -> Modifier, || {
        Modifier::empty().padding(0.0)
    }] {
        run_one_node_hold_steps(
            modifier_factory,
            scale_down,
            Density::new(1.0, 1.0),
            &scale_down_steps,
        );
    }
}

fn transition_text_mod(step: usize) -> Modifier {
    let base = Modifier::empty().content_description("target");
    match step {
        0 => base,
        1 => base.padding(4.0),
        2 => base.background(Color::WHITE),
        3 => base.size_points(80.0, 30.0),
        _ => base,
    }
}

fn compose_transition_scene(step: usize, label: String) {
    Row(
        Modifier::empty(),
        RowSpec::default().vertical_alignment(VerticalAlignment::Top),
        move || {
            let label = label.clone();
            Text(
                label,
                transition_text_mod(step).align_by_baseline(),
                contract_style(),
            );
            Box(
                Modifier::empty()
                    .size_points(10.0, 24.0)
                    .align_by_baseline()
                    .content_description("marker"),
                BoxSpec::default(),
                || {},
            );
            // Non-TextModifierNode single layout modifier fallback (`EmptyMeasurePolicy`).
            Box(
                Modifier::empty().content_description("custom"),
                BoxSpec::default(),
                || {
                    Layout(
                        Modifier::empty().layout(|_, measurable, constraints| {
                            let inner = measurable.measure(constraints);
                            LayoutModifierMeasureResult::with_size(Size::new(
                                inner.width() + 18.0,
                                inner.height() + 12.0,
                            ))
                        }),
                        EmptyMeasurePolicy::new(),
                        || {},
                    );
                },
            );
        },
    );
}

#[test]
fn one_node_text_transitions_with_multi_modifier_and_baseline_and_custom_one_node() {
    // Multi-modifier fallback & switching between `OneNode` and multi-node chains,
    // plus baseline alignment inside `Row` across `FLAG_CHANGED`.
    let slot = Rc::new(Cell::new(None));
    let states = Rc::clone(&slot);

    let mut composition = cranpose_ui::run_test_composition(move || {
        let step = cranpose_core::rememberMutableStateOf(|| 0_usize);
        let label = cranpose_core::rememberMutableStateOf(|| "aaaa".to_owned());
        states.set(Some((step, label)));
        compose_transition_scene(step.get(), label.value());
    });
    layout_composition(&mut composition, VIEWPORT);
    let (step_state, label_state) = slot.take().expect("scene states");
    for (step, next_label) in [
        (0, "bbbb"),
        (1, "bbbb"),
        (2, "cccccc"),
        (3, "cccccc"),
        (4, "dd"),
    ] {
        step_state.set(step);
        label_state.set_value(next_label.to_owned());
        while composition.process_invalid_scopes().expect("recompose") {}
        let layout = layout_composition(&mut composition, VIEWPORT);
        let owned = next_label.to_owned();
        let mut fresh = cranpose_ui::run_test_composition(move || {
            compose_transition_scene(step, owned.clone());
        });
        let fresh = layout_composition(&mut fresh, VIEWPORT);
        for tag in ["target", "marker", "custom"] {
            assert_eq!(
                rect_of(&layout, tag),
                rect_of(&fresh, tag),
                "{tag} mismatch at step {step} with {next_label:?}"
            );
        }
        assert_eq!(
            rect_of(&layout, "target").2,
            match step {
                1 => next_label.len() as f32 * CHAR_WIDTH + 8.0,
                3 => 80.0,
                _ => next_label.len() as f32 * CHAR_WIDTH,
            },
            "unexpected target width at step {step}"
        );
    }
}

struct TestWindowRoot;

impl WindowRootDescriptor for TestWindowRoot {
    fn layout_size(&self) -> Size {
        Size::new(200.0, 120.0)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[derive(Clone)]
struct ChildMeasureCounter(Rc<Cell<usize>>);

impl PartialEq for ChildMeasureCounter {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl MeasurePolicy for ChildMeasureCounter {
    fn measure(
        &self,
        _: &dyn MeasureScope,
        _: Measurables<'_>,
        constraints: Constraints,
    ) -> MeasureResult {
        self.0.set(self.0.get() + 1);
        let (width, height) = constraints.constrain(12.0, 12.0);
        MeasureResult::new(Size::new(width, height), Vec::new())
    }

    zero_intrinsics!();
}

#[derive(Clone)]
struct CustomHeldPadElement {
    pad_x: f32,
    pad_y: f32,
    runs: Rc<Cell<usize>>,
}

impl PartialEq for CustomHeldPadElement {
    fn eq(&self, other: &Self) -> bool {
        self.pad_x.to_bits() == other.pad_x.to_bits()
            && self.pad_y.to_bits() == other.pad_y.to_bits()
            && Rc::ptr_eq(&self.runs, &other.runs)
    }
}

impl fmt::Debug for CustomHeldPadElement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CustomHeldPadElement")
            .field("pad_x", &self.pad_x)
            .field("pad_y", &self.pad_y)
            .finish()
    }
}

impl Hash for CustomHeldPadElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.pad_x.to_bits().hash(state);
        self.pad_y.to_bits().hash(state);
        Rc::as_ptr(&self.runs).hash(state);
    }
}

struct CustomHeldPadNode {
    pad_x: f32,
    pad_y: f32,
    runs: Rc<Cell<usize>>,
    state: NodeState,
}

impl DelegatableNode for CustomHeldPadNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl ModifierNode for CustomHeldPadNode {
    fn as_layout_node(&self) -> Option<&dyn LayoutModifierNode> {
        Some(self)
    }

    fn as_layout_node_mut(&mut self) -> Option<&mut dyn LayoutModifierNode> {
        Some(self)
    }
}

impl LayoutModifierNode for CustomHeldPadNode {
    fn measure(
        &self,
        _: &mut dyn ModifierNodeContext,
        measurable: &dyn FoundationMeasurable,
        constraints: Constraints,
    ) -> LayoutModifierMeasureResult {
        self.runs.set(self.runs.get() + 1);
        let inner = measurable.measure(constraints);
        let size = Size::new(inner.width() + self.pad_x, inner.height() + self.pad_y);
        let lines = AlignmentLines::new(Some(self.pad_y * 0.5), Some(self.pad_y * 0.5));
        LayoutModifierMeasureResult::new(size, self.pad_x * 0.5, self.pad_y * 0.5)
            .with_alignment_lines(lines)
    }

    fn measure_hold(
        &self,
        _: f32,
        constraints: Constraints,
        size: Size,
        _: WrappedHold,
    ) -> Option<ConstraintsHold> {
        (constraints.min_width <= 0.0
            && constraints.min_height <= 0.0
            && size.width <= constraints.max_width
            && size.height <= constraints.max_height)
            .then_some(ConstraintsHold {
                width: AxisHold {
                    min: BoundRange::exactly(0.0),
                    max: BoundRange::from(size.width),
                },
                height: AxisHold {
                    min: BoundRange::exactly(0.0),
                    max: BoundRange::from(size.height),
                },
            })
    }
}

impl ModifierNodeElement for CustomHeldPadElement {
    type Node = CustomHeldPadNode;

    fn create(&self) -> Self::Node {
        CustomHeldPadNode {
            pad_x: self.pad_x,
            pad_y: self.pad_y,
            runs: Rc::clone(&self.runs),
            state: NodeState::new(),
        }
    }

    fn update(&self, node: &mut Self::Node) {
        node.pad_x = self.pad_x;
        node.pad_y = self.pad_y;
        node.runs = Rc::clone(&self.runs);
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::LAYOUT
    }
}

fn text_box_by_content<'a>(node: &'a LayoutBox, expected: &str) -> &'a LayoutBox {
    fn find<'a>(node: &'a LayoutBox, expected: &str) -> Option<&'a LayoutBox> {
        if node
            .node_data
            .modifier_slices()
            .text_content()
            .is_some_and(|text| &*text == expected)
        {
            return Some(node);
        }
        node.children.iter().find_map(|child| find(child, expected))
    }
    find(node, expected).expect("text box in layout tree")
}

fn collect_semantics_texts(node: &SemanticsNode, out: &mut Vec<String>) {
    if let SemanticsRole::Text { value } = &node.role {
        out.push(value.as_str().to_owned());
    }
    for child in &node.children {
        collect_semantics_texts(child, out);
    }
}

fn annotated_with_link(label: &'static str, tag: &'static str) -> AnnotatedString {
    AnnotatedString::builder()
        .push_link(LinkAnnotation::Clickable {
            tag: tag.into(),
            handler: Rc::new(|| {}),
        })
        .append(label)
        .pop()
        .to_annotated_string()
}

fn aligned_style(align: TextAlign) -> cranpose_ui::TextStyle {
    let mut style = contract_style();
    style.paragraph_style.text_align = align;
    style
}

fn run_annotated_steps(
    options: TextLayoutOptions,
    density: Density,
    style: &cranpose_ui::TextStyle,
    steps: &[(&'static str, &'static str, Constraints)],
) {
    let probe = HoldProbeParent::new();
    let seen = Rc::clone(&probe.seen);
    let slot = Rc::new(Cell::new(None));
    let states = Rc::clone(&slot);
    let (first_label, first_tag, first_constraints) = steps[0];
    let style_comp = style.clone();
    let mut composition = cranpose_ui::run_test_composition(move || {
        let label = cranpose_core::rememberMutableStateOf(|| (first_label, first_tag));
        let constraints = cranpose_core::rememberMutableStateOf(move || first_constraints);
        states.set(Some((label, constraints)));
        let probe = probe.clone();
        let style = style_comp.clone();
        ProvideDensity(density, move || {
            let probe = probe.clone();
            let style = style.clone();
            Layout(
                Modifier::empty(),
                ConstrainedHost(constraints.get()),
                move || {
                    let probe = probe.clone();
                    let style = style.clone();
                    Layout(Modifier::empty(), probe, move || {
                        let (text, tag) = label.get();
                        BasicTextWithOptions(
                            annotated_with_link(text, tag),
                            Modifier::empty(),
                            style.clone(),
                            options,
                        );
                    });
                },
            );
        });
    });
    let (label_state, constraints_state) = slot.take().expect("annotated probe states");
    for &(label, tag, constraints) in steps {
        label_state.set((label, tag));
        constraints_state.set(constraints);
        while composition.process_invalid_scopes().expect("recompose") {}
        layout_composition(&mut composition, VIEWPORT);
        let probe_fresh = HoldProbeParent::new();
        let seen_fresh = Rc::clone(&probe_fresh.seen);
        let style_fresh = style.clone();
        let mut fresh = cranpose_ui::run_test_composition(move || {
            let probe_fresh = probe_fresh.clone();
            let style_fresh = style_fresh.clone();
            ProvideDensity(density, move || {
                let probe_fresh = probe_fresh.clone();
                let style_fresh = style_fresh.clone();
                Layout(Modifier::empty(), ConstrainedHost(constraints), move || {
                    let probe_fresh = probe_fresh.clone();
                    let style_fresh = style_fresh.clone();
                    Layout(Modifier::empty(), probe_fresh, move || {
                        BasicTextWithOptions(
                            annotated_with_link(label, tag),
                            Modifier::empty(),
                            style_fresh.clone(),
                            options,
                        );
                    });
                });
            });
        });
        layout_composition(&mut fresh, VIEWPORT);
        assert_eq!(
            seen.get(),
            seen_fresh.get(),
            "annotated mismatch for {label:?}/{tag:?} under {constraints:?}"
        );
    }
}

fn text_element(label: &str) -> TextModifierElement {
    TextModifierElement::new(
        label.into(),
        contract_style(),
        TextLayoutOptions::default(),
        Density::default(),
    )
}

#[test]
fn one_node_text_parent_watched_hold_keeps_parent_hold_on_wider_text() {
    // `HOLD_STAYS_BIT` (`watch_hold`) keeps `needs_hold()` true even when
    // the text node's own constraints never moved (`CONSTRAINTS_MOVE_BIT == 0`).
    let steps = [
        ("aaaa bbbb", Constraints::loose(36.0, 100.0), 1),
        // Parent widens inside `[24, 54)` without touching child; parent sets `CONSTRAINTS_MOVE_BIT`.
        ("aaaa bbbb", Constraints::loose(38.0, 100.0), 1),
        // Child changes in place (`FLAG_CHANGED = 1`) at its prior constraints (`38.0`); parent watches hold
        // (`HOLD_STAYS_BIT = 1`). New text `"aaaa bbbbb"` holds `[24, 60)` covering `[24, 54)`.
        ("aaaa bbbbb", Constraints::loose(38.0, 100.0), 2),
        // Parent widens again inside `[24, 54)`: parent keeps its hold only if `HOLD_STAYS_BIT` ran `Compute`.
        ("aaaa bbbbb", Constraints::loose(48.0, 100.0), 2),
        // Child changes to `"aaaa bbbb"` whose hold `[24, 54)` wraps at `48.0`.
        ("aaaa bbbb", Constraints::loose(48.0, 100.0), 3),
        // Parent moves past `54.0` and remeasures `"aaaa bbbb"` onto 1 line (`54.0`).
        ("aaaa bbbb", Constraints::loose(56.0, 100.0), 4),
    ];
    run_one_node_hold_steps(
        Modifier::empty,
        TextLayoutOptions::default(),
        Density::new(1.0, 1.0),
        &steps,
    );
}

#[test]
fn one_node_text_pre_layout_flag_changed_skips_first_hold_then_computes() {
    // `FLAG_CHANGED` set by an in-place update before Frame 0 layout still
    // skips Frame 0 hold when `!needs_hold()`, then computes hold on Frame 1.
    let probe = HoldProbeParent::new();
    let (runs, seen) = (Rc::clone(&probe.runs), Rc::clone(&probe.seen));
    let slot = Rc::new(Cell::new(None));
    let states = Rc::clone(&slot);
    let mut composition = cranpose_ui::run_test_composition(move || {
        let text = cranpose_core::rememberMutableStateOf(|| "aaaa".to_owned());
        let constraints =
            cranpose_core::rememberMutableStateOf(|| Constraints::loose(100.0, 100.0));
        states.set(Some((text, constraints)));
        let probe = probe.clone();
        Layout(
            Modifier::empty(),
            ConstrainedHost(constraints.get()),
            move || {
                Layout(Modifier::empty(), probe.clone(), move || {
                    BasicTextWithOptions(
                        text.value(),
                        Modifier::empty(),
                        contract_style(),
                        TextLayoutOptions::default(),
                    );
                });
            },
        );
    });
    let (text_state, constraints_state) = slot.take().expect("pre-layout states");
    text_state.set_value("dddddd".to_owned());
    while composition.process_invalid_scopes().expect("recompose") {}
    layout_composition(&mut composition, VIEWPORT);
    assert_eq!(runs.get(), 1, "first layout runs once");
    assert_eq!(
        seen.get(),
        fresh_text_measure(
            "dddddd",
            Modifier::empty(),
            TextLayoutOptions::default(),
            Constraints::loose(100.0, 100.0),
            Density::new(1.0, 1.0),
        ),
        "pre-layout FLAG_CHANGED matches fresh layout"
    );

    for (max_w, expected_runs) in [(120.0, 2), (140.0, 2)] {
        constraints_state.set(Constraints::loose(max_w, 100.0));
        while composition.process_invalid_scopes().expect("recompose") {}
        layout_composition(&mut composition, VIEWPORT);
        assert_eq!(
            runs.get(),
            expected_runs,
            "hold behavior mismatch at max_width {max_w}"
        );
    }
}

#[test]
fn one_node_text_tight_and_many_promotion_match_fresh() {
    // Tight constraints (`BODY_FLAG_FIXED_WIDTH`), promotion from `OneBody` to `Many`
    // (`0 < min_width < max_width`), and empty text (`AlignmentLines` none).
    let mixed_steps = [
        ("aaaa bbbb", Constraints::loose(120.0, 100.0), 1),
        ("aaaa bbbb", Constraints::tight(60.0, 20.0), 2),
        ("aaaa bbbb", Constraints::tight(48.0, 20.0), 3),
        (
            "aaaa bbbb",
            Constraints {
                min_width: 10.0,
                max_width: 120.0,
                min_height: 0.0,
                max_height: 100.0,
            },
            4,
        ),
        (
            "aaaa bbbb",
            Constraints {
                min_width: 10.0,
                max_width: 100.0,
                min_height: 0.0,
                max_height: 100.0,
            },
            4,
        ),
        ("", Constraints::loose(100.0, 100.0), 5),
        ("", Constraints::loose(80.0, 100.0), 5),
    ];
    run_one_node_hold_steps(
        Modifier::empty,
        TextLayoutOptions::default(),
        Density::new(1.0, 1.0),
        &mixed_steps,
    );
}

#[test]
fn one_node_text_align_realign_and_ellipsis_match_fresh() {
    // `TextAlign::Center` / `TextAlign::End` (`try_realign` in `measure_in`) + `Ellipsis`.
    for align in [TextAlign::Center, TextAlign::End] {
        let style = aligned_style(align);
        let probe = HoldProbeParent::new();
        let seen = Rc::clone(&probe.seen);
        let slot = Rc::new(Cell::new(None));
        let states = Rc::clone(&slot);
        let options = TextLayoutOptions {
            overflow: TextOverflow::Ellipsis,
            max_lines: 1,
            ..TextLayoutOptions::default()
        };
        let mut composition = cranpose_ui::run_test_composition(move || {
            let max_w = cranpose_core::rememberMutableStateOf(|| 120.0_f32);
            states.set(Some(max_w));
            let probe = probe.clone();
            let style = style.clone();
            Layout(
                Modifier::empty(),
                ConstrainedHost(Constraints::loose(max_w.get(), 100.0)),
                move || {
                    let probe = probe.clone();
                    let style = style.clone();
                    Layout(Modifier::empty(), probe, move || {
                        BasicTextWithOptions("aaaa", Modifier::empty(), style.clone(), options);
                    });
                },
            );
        });
        let max_w_state = slot.take().expect("align width state");
        for width in [120.0, 80.0, 16.0, 100.0] {
            max_w_state.set(width);
            while composition.process_invalid_scopes().expect("recompose") {}
            layout_composition(&mut composition, VIEWPORT);
            let probe_fresh = HoldProbeParent::new();
            let seen_fresh = Rc::clone(&probe_fresh.seen);
            let style_fresh = aligned_style(align);
            let mut fresh = cranpose_ui::run_test_composition(move || {
                let probe_fresh = probe_fresh.clone();
                let style_fresh = style_fresh.clone();
                Layout(
                    Modifier::empty(),
                    ConstrainedHost(Constraints::loose(width, 100.0)),
                    move || {
                        let probe_fresh = probe_fresh.clone();
                        let style_fresh = style_fresh.clone();
                        Layout(Modifier::empty(), probe_fresh, move || {
                            BasicTextWithOptions(
                                "aaaa",
                                Modifier::empty(),
                                style_fresh.clone(),
                                options,
                            );
                        });
                    },
                );
            });
            layout_composition(&mut fresh, VIEWPORT);
            assert_eq!(
                seen.get(),
                seen_fresh.get(),
                "aligned text mismatch for {align:?} at width {width}"
            );
        }
    }
}

#[test]
fn one_node_text_rare_density_and_links_work_without_cache_borrow_conflict() {
    // Rare density (`DENSITY_ID_RARE` stored inside `WithRare`) across resizes + `show_text`.
    let rare_density = Density::new(1.37, 1.13);
    run_one_node_hold_steps(
        Modifier::empty,
        TextLayoutOptions {
            max_lines: 300,
            min_lines: 1,
            ..TextLayoutOptions::default()
        },
        rare_density,
        &[
            ("aaaa bbbb", Constraints::loose(120.0, 100.0), 1),
            ("aaaa bbbb", Constraints::loose(90.0, 100.0), 1),
            ("cccccc dddd", Constraints::loose(90.0, 100.0), 2),
            ("cccccc dddd", Constraints::loose(40.0, 100.0), 3),
        ],
    );

    // `AnnotatedString` with clickable link handlers (`WithRare` + `handled_text`).
    run_annotated_steps(
        TextLayoutOptions {
            max_lines: 300,
            ..TextLayoutOptions::default()
        },
        rare_density,
        &contract_style(),
        &[
            ("aaaa bbbb", "first", Constraints::loose(120.0, 100.0)),
            ("aaaa bbbb", "first", Constraints::loose(80.0, 100.0)),
            ("aaaa bbbb", "second", Constraints::loose(80.0, 100.0)),
            ("cccccc", "second", Constraints::loose(30.0, 100.0)),
        ],
    );
}

#[test]
fn one_node_fast_path_window_root_fallback() {
    // `!chain.window_root` and `Text` inside a `window_root`.
    let mut win_comp = cranpose_ui::run_test_composition(|| {
        Row(
            Modifier::empty().content_description("win_row"),
            RowSpec::default(),
            || {
                Layout(
                    Modifier::with_element(text_element("win_root"))
                        .window_root(Rc::new(TestWindowRoot))
                        .content_description("win_text_root"),
                    EmptyMeasurePolicy::new(),
                    || {},
                );
                Box(
                    Modifier::empty()
                        .window_root(Rc::new(TestWindowRoot))
                        .content_description("win_container"),
                    BoxSpec::default(),
                    || {
                        Text(
                            "inside",
                            Modifier::empty().content_description("win_child"),
                            contract_style(),
                        );
                    },
                );
            },
        );
    });
    let win_layout = layout_composition(&mut win_comp, VIEWPORT);
    assert_eq!(
        rect_of(&win_layout, "win_row"),
        (0.0, 0.0, 0.0, 0.0),
        "window roots contribute zero seen size to parent Row"
    );
    let roots = window_roots();
    assert_eq!(roots.len(), 2, "two window roots attached");
    let applier = win_comp.applier_handle();
    let text_win = build_layout_tree_from_applier(&applier, roots[0].node)
        .expect("window text tree")
        .expect("placed window text root");
    let win_text_rect = rect_of(&text_win, "win_text_root");
    assert_eq!(
        (win_text_rect.0, win_text_rect.1, win_text_rect.2),
        (0.0, 0.0, 8.0 * CHAR_WIDTH),
        "window root with TextModifierNode measures text on general chain"
    );
    assert!(
        win_text_rect.3 > 0.0,
        "window root TextModifierNode measures non-zero height"
    );
    let box_win = build_layout_tree_from_applier(&applier, roots[1].node)
        .expect("window box tree")
        .expect("placed window container");
    assert_eq!(
        rect_of(&box_win, "win_container"),
        (0.0, 0.0, 200.0, 120.0),
        "window root keeps descriptor layout size"
    );
    assert_eq!(
        rect_of(&box_win, "win_child").2,
        6.0 * CHAR_WIDTH,
        "Text inside window_root measures through fast path"
    );
}

#[test]
fn one_node_fast_path_children_and_non_empty_policy_fallbacks() {
    // Non-empty `child_states` guard + `settle_children` when children are removed,
    // plus non-empty `MeasurePolicy` (`BoxMeasurePolicy`) with empty children.
    let child_measures = Rc::new(Cell::new(0_usize));
    let slot = Rc::new(Cell::new(None));
    let states = Rc::clone(&slot);
    let counter = ChildMeasureCounter(Rc::clone(&child_measures));
    let mut child_comp = cranpose_ui::run_test_composition(move || {
        let has_child = cranpose_core::rememberMutableStateOf(|| true);
        states.set(Some(has_child));
        let counter = counter.clone();
        Row(Modifier::empty(), RowSpec::default(), move || {
            let counter = counter.clone();
            Layout(
                Modifier::with_element(text_element("aaaa")).content_description("leaf_host"),
                EmptyMeasurePolicy::new(),
                move || {
                    if has_child.get() {
                        Layout(Modifier::empty(), counter.clone(), || {});
                    }
                },
            );
            Layout(
                Modifier::with_element(text_element("bbbb")).content_description("box_policy_host"),
                BoxMeasurePolicy::new(Alignment::TOP_START, false),
                || {},
            );
        });
    });
    let has_child_state = slot.take().expect("has_child state");
    let frame0 = layout_composition(&mut child_comp, VIEWPORT);
    assert_eq!(
        child_measures.get(),
        0,
        "TextModifierNode leaves children unmeasured when child_states is non-empty"
    );
    assert_eq!(
        rect_of(&frame0, "leaf_host").2,
        4.0 * CHAR_WIDTH,
        "non-empty child_states falls back to TextModifierNode measure"
    );
    assert_eq!(
        rect_of(&frame0, "box_policy_host").2,
        4.0 * CHAR_WIDTH,
        "non-empty MeasurePolicy with TextModifierNode sizes by text"
    );
    has_child_state.set(false);
    while child_comp.process_invalid_scopes().expect("recompose") {}
    let frame1 = layout_composition(&mut child_comp, VIEWPORT);
    assert_eq!(
        rect_of(&frame1, "leaf_host").2,
        4.0 * CHAR_WIDTH,
        "removing children settles cleanly through non-direct leaf fast path"
    );
}

#[test]
fn one_node_fast_path_passthrough_fallbacks() {
    // Leading vs trailing `PassThrough` (`align` / `clip_to_bounds` before vs after `TextModifierNode`).
    let mut pt_comp = cranpose_ui::run_test_composition(|| {
        Box(
            Modifier::empty().size_points(200.0, 120.0),
            BoxSpec::default(),
            || {
                Text(
                    "aaaa",
                    Modifier::empty()
                        .align(Alignment::BOTTOM_END)
                        .content_description("lead_pt"),
                    contract_style(),
                );
                Layout(
                    Modifier::empty()
                        .clip_to_bounds()
                        .then(Modifier::with_element(text_element("aaaa")))
                        .align(Alignment::CENTER)
                        .content_description("outer_clip_pt"),
                    EmptyMeasurePolicy::new(),
                    || {},
                );
                Layout(
                    Modifier::with_element(text_element("aaaa"))
                        .align(Alignment::CENTER)
                        .clip_to_bounds()
                        .content_description("trail_pt"),
                    EmptyMeasurePolicy::new(),
                    || {},
                );
            },
        );
    });
    let pt_layout = layout_composition(&mut pt_comp, VIEWPORT);
    assert_eq!(
        rect_of(&pt_layout, "lead_pt").2,
        4.0 * CHAR_WIDTH,
        "leading PassThrough falls back cleanly"
    );
    let outer_box = tagged(pt_layout.root(), "outer_clip_pt");
    let outer_size = Size::new(outer_box.rect.width, outer_box.rect.height);
    assert_eq!(
        outer_box
            .node_data
            .modifier_slices()
            .layer_bounds(outer_size),
        Rect::from_size(outer_size),
        "clip before TextModifierNode bounds outermost text size"
    );
    let trail_box = tagged(pt_layout.root(), "trail_pt");
    let trail_size = Size::new(trail_box.rect.width, trail_box.rect.height);
    assert_eq!(
        trail_box
            .node_data
            .modifier_slices()
            .layer_bounds(trail_size),
        Rect::default(),
        "trailing PassThrough inside TextModifierNode sees zero inner content size"
    );
}

#[test]
fn one_node_custom_modifier_node_fallback() {
    // Custom non-`TextModifierNode` `OneNode` falls back through `measure_through_general_chain`
    // while preserving `ConstraintsHold`, alignment lines, and constraint centering.
    let custom_runs = Rc::new(Cell::new(0_usize));
    let custom_probe = HoldProbeParent::new();
    let custom_probe_runs = Rc::clone(&custom_probe.runs);
    let custom_probe_seen = Rc::clone(&custom_probe.seen);
    let custom_slot = Rc::new(Cell::new(None));
    let custom_states = Rc::clone(&custom_slot);
    let custom_elem = CustomHeldPadElement {
        pad_x: 14.0,
        pad_y: 8.0,
        runs: Rc::clone(&custom_runs),
    };
    let mut comp = cranpose_ui::run_test_composition(move || {
        let constraints = cranpose_core::rememberMutableStateOf(|| Constraints::loose(120.0, 80.0));
        custom_states.set(Some(constraints));
        let custom_probe = custom_probe.clone();
        let custom_elem = custom_elem.clone();
        Layout(
            Modifier::empty(),
            ConstrainedHost(constraints.get()),
            move || {
                let custom_elem = custom_elem.clone();
                Layout(Modifier::empty(), custom_probe.clone(), move || {
                    Layout(
                        Modifier::with_element(custom_elem.clone()),
                        EmptyMeasurePolicy::new(),
                        || {},
                    );
                });
            },
        );
    });
    let constraints_state = custom_slot.take().expect("custom constraints state");
    layout_composition(&mut comp, VIEWPORT);
    constraints_state.set(Constraints::loose(90.0, 80.0));
    while comp.process_invalid_scopes().expect("recompose") {}
    layout_composition(&mut comp, VIEWPORT);
    assert_eq!(
        (custom_runs.get(), custom_probe_runs.get()),
        (1, 1),
        "custom OneNode fallback preserves ConstraintsHold"
    );
    assert_eq!(
        custom_probe_seen.get(),
        (
            Size::new(14.0, 8.0),
            AlignmentLines::new(Some(4.0), Some(4.0))
        ),
        "custom OneNode preserves size and alignment lines"
    );
    constraints_state.set(Constraints::tight(8.0, 4.0));
    while comp.process_invalid_scopes().expect("recompose") {}
    layout_composition(&mut comp, VIEWPORT);
    assert_eq!(
        custom_probe_seen.get(),
        (
            Size::new(8.0, 4.0),
            AlignmentLines::new(Some(0.0), Some(0.0))
        ),
        "custom OneNode fallback centers constrained size"
    );
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum CustomLeafMode {
    Leaf,
    DeferToMeasure,
}

#[derive(Clone)]
struct CustomLeafElement {
    width_dp: f32,
    height_dp: f32,
    mode: CustomLeafMode,
    leaf_runs: Rc<Cell<usize>>,
    general_runs: Rc<Cell<usize>>,
    seen_density: Rc<Cell<f32>>,
    seen_hold_requests: Rc<RefCell<Vec<LeafHoldRequest>>>,
}

impl CustomLeafElement {
    fn new(width_dp: f32, height_dp: f32) -> Self {
        Self {
            width_dp,
            height_dp,
            mode: CustomLeafMode::Leaf,
            leaf_runs: Rc::new(Cell::new(0)),
            general_runs: Rc::new(Cell::new(0)),
            seen_density: Rc::new(Cell::new(0.0)),
            seen_hold_requests: Rc::new(RefCell::new(Vec::new())),
        }
    }
}

impl PartialEq for CustomLeafElement {
    fn eq(&self, other: &Self) -> bool {
        self.width_dp.to_bits() == other.width_dp.to_bits()
            && self.height_dp.to_bits() == other.height_dp.to_bits()
            && self.mode == other.mode
            && Rc::ptr_eq(&self.leaf_runs, &other.leaf_runs)
            && Rc::ptr_eq(&self.general_runs, &other.general_runs)
            && Rc::ptr_eq(&self.seen_density, &other.seen_density)
            && Rc::ptr_eq(&self.seen_hold_requests, &other.seen_hold_requests)
    }
}

impl fmt::Debug for CustomLeafElement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CustomLeafElement")
            .field("width_dp", &self.width_dp)
            .field("height_dp", &self.height_dp)
            .finish()
    }
}

impl Hash for CustomLeafElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.width_dp.to_bits().hash(state);
        self.height_dp.to_bits().hash(state);
        self.mode.hash(state);
        Rc::as_ptr(&self.leaf_runs).hash(state);
        Rc::as_ptr(&self.general_runs).hash(state);
        Rc::as_ptr(&self.seen_density).hash(state);
        Rc::as_ptr(&self.seen_hold_requests).hash(state);
    }
}

struct CustomLeafNode {
    width_dp: f32,
    height_dp: f32,
    mode: CustomLeafMode,
    leaf_runs: Rc<Cell<usize>>,
    general_runs: Rc<Cell<usize>>,
    seen_density: Rc<Cell<f32>>,
    seen_hold_requests: Rc<RefCell<Vec<LeafHoldRequest>>>,
    state: NodeState,
}

impl CustomLeafNode {
    fn target_size(&self, density: f32) -> Size {
        Size::new(self.width_dp * density, self.height_dp * density)
    }

    fn alignment_lines(&self, density: f32) -> AlignmentLines {
        let baseline = 3.0 * density;
        AlignmentLines::new(Some(baseline), Some(baseline + 4.0 * density))
    }
}

impl DelegatableNode for CustomLeafNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl ModifierNode for CustomLeafNode {
    fn as_layout_node(&self) -> Option<&dyn LayoutModifierNode> {
        Some(self)
    }

    fn as_layout_node_mut(&mut self) -> Option<&mut dyn LayoutModifierNode> {
        Some(self)
    }
}

impl LayoutModifierNode for CustomLeafNode {
    fn measure_leaf(
        &self,
        density: f32,
        constraints: Constraints,
        hold: LeafHoldRequest,
    ) -> Option<LeafMeasureResult> {
        self.leaf_runs.set(self.leaf_runs.get() + 1);
        self.seen_density.set(density);
        self.seen_hold_requests.borrow_mut().push(hold);
        if self.mode == CustomLeafMode::DeferToMeasure {
            return None;
        }
        let target = self.target_size(density);
        let (width, height) = constraints.constrain(target.width, target.height);
        let computed_hold = match hold {
            LeafHoldRequest::Skip => None,
            LeafHoldRequest::IfUnchanged | LeafHoldRequest::Compute => {
                Some(ConstraintsHold::sized(width, height))
            }
        };
        Some(
            LeafMeasureResult::with_size(Size::new(width, height))
                .with_alignment_lines(self.alignment_lines(density))
                .with_hold(computed_hold),
        )
    }

    fn measure(
        &self,
        context: &mut dyn ModifierNodeContext,
        _measurable: &dyn FoundationMeasurable,
        _constraints: Constraints,
    ) -> LayoutModifierMeasureResult {
        self.general_runs.set(self.general_runs.get() + 1);
        let density = context.density();
        LayoutModifierMeasureResult::with_size(self.target_size(density))
            .with_alignment_lines(self.alignment_lines(density))
    }

    fn measure_hold(
        &self,
        _density: f32,
        constraints: Constraints,
        size: Size,
        _wrapped: WrappedHold,
    ) -> Option<ConstraintsHold> {
        (constraints.min_width <= 0.0
            && constraints.min_height <= 0.0
            && size.width <= constraints.max_width
            && size.height <= constraints.max_height)
            .then_some(ConstraintsHold::sized(size.width, size.height))
    }
}

impl ModifierNodeElement for CustomLeafElement {
    type Node = CustomLeafNode;

    fn create(&self) -> Self::Node {
        CustomLeafNode {
            width_dp: self.width_dp,
            height_dp: self.height_dp,
            mode: self.mode,
            leaf_runs: Rc::clone(&self.leaf_runs),
            general_runs: Rc::clone(&self.general_runs),
            seen_density: Rc::clone(&self.seen_density),
            seen_hold_requests: Rc::clone(&self.seen_hold_requests),
            state: NodeState::new(),
        }
    }

    fn update(&self, node: &mut Self::Node) {
        node.width_dp = self.width_dp;
        node.height_dp = self.height_dp;
        node.mode = self.mode;
        node.leaf_runs = Rc::clone(&self.leaf_runs);
        node.general_runs = Rc::clone(&self.general_runs);
        node.seen_density = Rc::clone(&self.seen_density);
        node.seen_hold_requests = Rc::clone(&self.seen_hold_requests);
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::LAYOUT
    }
}

fn setup_custom_leaf_probe(
    element_template: CustomLeafElement,
) -> (
    cranpose_ui::TestComposition,
    HoldProbeParent,
    cranpose_core::MutableState<Constraints>,
    cranpose_core::MutableState<CustomLeafMode>,
    cranpose_core::MutableState<bool>,
) {
    let probe = HoldProbeParent::new();
    let probe_handle = probe.clone();
    let slot = Rc::new(Cell::new(None));
    let states = Rc::clone(&slot);
    let comp = cranpose_ui::run_test_composition(move || {
        let constraints =
            cranpose_core::rememberMutableStateOf(|| Constraints::loose(200.0, 120.0));
        let mode = cranpose_core::rememberMutableStateOf(|| CustomLeafMode::Leaf);
        let wrap_padding = cranpose_core::rememberMutableStateOf(|| false);
        states.set(Some((constraints, mode, wrap_padding)));
        let mut element = element_template.clone();
        element.mode = mode.get();
        let modifier = if wrap_padding.get() {
            Modifier::empty()
                .padding(4.0)
                .then(Modifier::with_element(element))
        } else {
            Modifier::with_element(element)
        };
        let probe = probe_handle.clone();
        ProvideDensity(Density::new(2.0, 1.0), move || {
            let (probe, modifier) = (probe.clone(), modifier.clone());
            Layout(
                Modifier::empty(),
                ConstrainedHost(constraints.get()),
                move || {
                    let modifier = modifier.clone();
                    Layout(Modifier::empty(), probe.clone(), move || {
                        Layout(modifier.clone(), EmptyMeasurePolicy::new(), || {});
                    });
                },
            );
        });
    });
    let (constraints, mode, wrap_padding) = slot.take().expect("leaf states");
    (comp, probe, constraints, mode, wrap_padding)
}

#[test]
fn custom_layout_modifier_leaf_uses_measure_leaf_fast_path() {
    // Runs without constructing any `TextModifierNode` to confirm the
    // `LayoutModifierNode::measure_leaf` fast path works generically for any
    // standalone leaf node.
    let template = CustomLeafElement::new(15.0, 10.0);
    let (mut comp, probe, constraints_state, _, _) = setup_custom_leaf_probe(template.clone());

    // Frame 0: `measure_leaf` takes the fast path instead of `measure`.
    layout_composition(&mut comp, VIEWPORT);
    assert_eq!(
        (
            template.leaf_runs.get(),
            template.general_runs.get(),
            probe.runs.get(),
        ),
        (1, 0, 1)
    );
    assert_eq!(template.seen_density.get(), 2.0);
    assert_eq!(
        &*template.seen_hold_requests.borrow(),
        &[LeafHoldRequest::IfUnchanged]
    );
    assert_eq!(
        probe.seen.get(),
        (
            Size::new(30.0, 20.0),
            AlignmentLines::new(Some(6.0), Some(14.0)),
        ),
    );

    // Resizing inside the hold reuses Frame 0 without invoking `measure_leaf` or `measure`.
    constraints_state.set(Constraints::loose(150.0, 90.0));
    while comp.process_invalid_scopes().expect("recompose") {}
    layout_composition(&mut comp, VIEWPORT);
    assert_eq!(
        (
            template.leaf_runs.get(),
            template.general_runs.get(),
            probe.runs.get(),
        ),
        (1, 0, 1)
    );

    // Tightening below 30.0 breaks the hold and invokes `measure_leaf` with `Compute`.
    constraints_state.set(Constraints::loose(24.0, 20.0));
    while comp.process_invalid_scopes().expect("recompose") {}
    layout_composition(&mut comp, VIEWPORT);
    assert_eq!(
        (
            template.leaf_runs.get(),
            template.general_runs.get(),
            probe.runs.get(),
        ),
        (2, 0, 2)
    );
    assert_eq!(
        &*template.seen_hold_requests.borrow(),
        &[LeafHoldRequest::IfUnchanged, LeafHoldRequest::Compute]
    );
    assert_eq!(probe.seen.get().0, Size::new(24.0, 20.0));
}

#[test]
fn custom_leaf_fallback_on_none_and_multi_node_chain() {
    let template = CustomLeafElement::new(15.0, 10.0);
    let (mut comp, probe, constraints_state, mode_state, wrap_padding_state) =
        setup_custom_leaf_probe(template.clone());
    layout_composition(&mut comp, VIEWPORT);

    // Returning `None` from `measure_leaf` falls back to `measure` and centers broken sizes.
    mode_state.set(CustomLeafMode::DeferToMeasure);
    constraints_state.set(Constraints::tight(12.0, 8.0));
    while comp.process_invalid_scopes().expect("recompose") {}
    layout_composition(&mut comp, VIEWPORT);
    assert_eq!(
        (
            template.leaf_runs.get(),
            template.general_runs.get(),
            probe.runs.get(),
        ),
        (2, 1, 2)
    );
    assert_eq!(probe.seen.get().0, Size::new(12.0, 8.0));

    // Multi-modifier chain bypasses `OneNode` fast path and runs `measure` directly.
    mode_state.set(CustomLeafMode::Leaf);
    wrap_padding_state.set(true);
    constraints_state.set(Constraints::loose(200.0, 120.0));
    while comp.process_invalid_scopes().expect("recompose") {}
    layout_composition(&mut comp, VIEWPORT);
    assert_eq!(
        (
            template.leaf_runs.get(),
            template.general_runs.get(),
            probe.runs.get(),
        ),
        (2, 2, 3)
    );
    assert_eq!(
        probe.seen.get(),
        (
            Size::new(38.0, 28.0),
            AlignmentLines::new(Some(10.0), Some(18.0)),
        ),
    );
}

#[test]
fn custom_leaf_skip_request_passes_through_fast_path() {
    // Updating the node at unchanged constraints when no parent watches holds passes
    // `LeafHoldRequest::Skip` into `measure_leaf`.
    let skip_template = CustomLeafElement::new(12.0, 8.0);
    let leaf_runs = Rc::clone(&skip_template.leaf_runs);
    let general_runs = Rc::clone(&skip_template.general_runs);
    let skip_requests = Rc::clone(&skip_template.seen_hold_requests);
    let slot = Rc::new(Cell::new(None));
    let states = Rc::clone(&slot);
    let mut comp = cranpose_ui::run_test_composition(move || {
        let width_dp = cranpose_core::rememberMutableStateOf(|| 12.0_f32);
        states.set(Some(width_dp));
        let mut element = skip_template.clone();
        element.width_dp = width_dp.get();
        Box(
            Modifier::empty().size_points(100.0, 80.0),
            BoxSpec::default(),
            move || {
                Layout(
                    Modifier::with_element(element.clone()),
                    EmptyMeasurePolicy::new(),
                    || {},
                );
            },
        );
    });
    let width = slot.take().expect("skip width state");
    layout_composition(&mut comp, VIEWPORT);
    width.set(20.0);
    while comp.process_invalid_scopes().expect("recompose") {}
    layout_composition(&mut comp, VIEWPORT);
    assert_eq!((leaf_runs.get(), general_runs.get()), (2, 0));
    assert_eq!(
        &*skip_requests.borrow(),
        &[LeafHoldRequest::IfUnchanged, LeafHoldRequest::Skip],
        "same-constraint invalidation without hold watch passes LeafHoldRequest::Skip"
    );
}

#[test]
fn one_node_text_draw_layout_and_semantics_stay_coherent_across_fast_path_updates() {
    let slot = Rc::new(Cell::new(None));
    let states = Rc::clone(&slot);
    let mut composition = cranpose_ui::run_test_composition(move || {
        let text = cranpose_core::rememberMutableStateOf(|| "aaaa bbbb".to_owned());
        let width = cranpose_core::rememberMutableStateOf(|| 120.0_f32);
        states.set(Some((text, width)));
        Box(
            Modifier::empty().width(width.get()),
            BoxSpec::default(),
            move || {
                Text(text.value(), Modifier::empty(), contract_style());
            },
        );
    });
    let (text_state, width_state) = slot.take().expect("coherence states");

    for (label, width) in [
        ("aaaa bbbb", 120.0),
        ("aaaa bbbb", 90.0),
        ("aaaa bbbb", 40.0),
        ("cc dd ee", 40.0),
    ] {
        text_state.set_value(label.to_owned());
        width_state.set(width);
        while composition.process_invalid_scopes().expect("recompose") {}
        let layout = layout_composition(&mut composition, VIEWPORT);
        let root = composition.root().expect("composition root");
        let sem_tree = build_semantics_tree_from_applier(&composition.applier_handle(), root)
            .expect("semantics build")
            .expect("semantics tree");
        let mut texts = Vec::new();
        collect_semantics_texts(sem_tree.root(), &mut texts);

        let mut fresh = cranpose_ui::run_test_composition(move || {
            Box(
                Modifier::empty().width(width),
                BoxSpec::default(),
                move || {
                    Text(label, Modifier::empty(), contract_style());
                },
            );
        });
        let fresh_layout = layout_composition(&mut fresh, VIEWPORT);
        let actual_box = text_box_by_content(layout.root(), label);
        let fresh_box = text_box_by_content(fresh_layout.root(), label);
        assert_eq!(
            actual_box.rect, fresh_box.rect,
            "layout rect mismatch for {label:?} at {width}"
        );
        let actual_size = Size::new(actual_box.rect.width, actual_box.rect.height);
        let fresh_size = Size::new(fresh_box.rect.width, fresh_box.rect.height);
        assert_eq!(
            actual_box
                .node_data
                .modifier_slices()
                .text_content_rect(actual_size),
            fresh_box
                .node_data
                .modifier_slices()
                .text_content_rect(fresh_size),
            "drawn text rect mismatch for {label:?} at {width}"
        );
        assert!(
            actual_box
                .node_data
                .modifier_slices()
                .measured_text_layout()
                .is_some(),
            "measured layout missing for {label:?} at {width}"
        );
        assert_eq!(
            texts,
            vec![label.to_owned()],
            "semantics mismatch for {label:?} at {width}"
        );
    }
}
