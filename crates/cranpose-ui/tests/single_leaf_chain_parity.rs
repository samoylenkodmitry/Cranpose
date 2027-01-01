// Parity between the single-leaf layout fast path (`PassThrough* + Node`) and
// the general modifier chain (forced with `.padding(0.0)`): sizes, placements,
// coordinator rects, semantics bounds, watched holds, second measures in one
// frame, and custom non-text leaf fallbacks stay identical across mutations.

use std::{
    cell::Cell,
    fmt,
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_core::MutableState;
use cranpose_foundation::{
    DelegatableNode, LayoutModifierNode, Measurable as FoundationMeasurable, ModifierNode,
    ModifierNodeContext, ModifierNodeElement, NodeCapabilities, NodeState,
};
use cranpose_ui::{
    AlignmentLines, BasicTextWithOptions, Box, BoxSpec, Color, Constraints, Layout,
    LayoutModifierMeasureResult, LayoutTree, Modifier, Rect, Row, RowSpec, SemanticsNode,
    SemanticsRole, Size, TestComposition, Text, TextLayoutOptions,
    build_semantics_tree_from_applier, layout::policies::EmptyMeasurePolicy,
};
use cranpose_ui_layout::{
    AxisHold, BoundRange, ConstraintsHold, MeasurableRef, Measurables, MeasurePolicy,
    MeasureResult, MeasureScope, Placement, VerticalAlignment, WrappedHold,
};

use crate::{
    directional_layout::tagged, text_contract::contract_style,
    text_measured_layout_integration::layout_composition,
};

const VIEWPORT: Size = Size {
    width: 320.0,
    height: 160.0,
};

#[derive(Clone, Copy, PartialEq)]
struct ChipStep {
    row_width: f32,
    text: &'static str,
    weight: f32,
    show_background: bool,
    rounded: bool,
    extra_padding: Option<f32>,
}

fn chip_modifier(step: ChipStep, force_general: bool) -> Modifier {
    let mut modifier = Modifier::empty().weight(step.weight);
    if step.show_background {
        modifier = modifier.background(Color(0.24, 0.42, 0.78, 1.0));
    }
    if step.rounded {
        modifier = modifier.rounded_corners(6.0);
    }
    if let Some(pad) = step.extra_padding {
        modifier = modifier.padding(pad);
    } else if force_general {
        modifier = modifier.padding(0.0);
    }
    modifier.content_description("chip")
}

fn compose_chip_row(step: ChipStep, force_general: bool) {
    Row(
        Modifier::empty()
            .width(step.row_width)
            .content_description("row"),
        RowSpec::default().vertical_alignment(VerticalAlignment::CenterVertically),
        move || {
            Text(
                step.text,
                chip_modifier(step, force_general),
                contract_style(),
            );
            Text(
                "tail",
                Modifier::empty()
                    .weight(1.0)
                    .background(Color(0.18, 0.22, 0.28, 1.0))
                    .rounded_corners(4.0)
                    .content_description("tail"),
                contract_style(),
            );
            Box(
                Modifier::empty()
                    .size_points(12.0, 12.0)
                    .content_description("badge"),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

#[derive(Debug, PartialEq)]
struct SemanticsSnapshot {
    bounds: Rect,
    role: String,
    description: Option<String>,
}

fn collect_semantics(node: &SemanticsNode, out: &mut Vec<SemanticsSnapshot>) {
    let role = match &node.role {
        SemanticsRole::Text { value } => format!("text:{}", value.as_str()),
        other => format!("{other:?}"),
    };
    out.push(SemanticsSnapshot {
        bounds: node.bounds,
        role,
        description: node.description.clone(),
    });
    for child in &node.children {
        collect_semantics(child, out);
    }
}

fn step_layout_and_semantics(
    composition: &mut TestComposition,
) -> (LayoutTree, Vec<SemanticsSnapshot>) {
    while composition.process_invalid_scopes().expect("recompose") {}
    let layout = layout_composition(composition, VIEWPORT);
    let root = composition.root().expect("root");
    let sem_tree = build_semantics_tree_from_applier(&composition.applier_handle(), root)
        .expect("semantics build")
        .expect("semantics tree");
    let mut sem = Vec::new();
    collect_semantics(sem_tree.root(), &mut sem);
    (layout, sem)
}

fn chip_rects(layout: &LayoutTree, tag: &str) -> (Rect, Rect, Rect) {
    let node = tagged(layout.root(), tag);
    let size = Size::new(node.rect.width, node.rect.height);
    let slices = node.node_data.modifier_slices();
    (
        node.rect,
        slices.text_content_rect(size),
        slices.layer_bounds(size),
    )
}

fn chip_mutation_sequence() -> Vec<ChipStep> {
    let base = |row_width, text, weight, show_background, rounded, extra_padding| ChipStep {
        row_width,
        text,
        weight,
        show_background,
        rounded,
        extra_padding,
    };
    vec![
        base(240.0, "alpha beta", 1.0, true, true, None),
        // Narrow row width (wraps chip text), then widen back out.
        base(110.0, "alpha beta", 1.0, true, true, None),
        base(220.0, "alpha beta", 1.0, true, true, None),
        // Change text in place, then change weight.
        base(220.0, "longer chip label value", 1.0, true, true, None),
        base(220.0, "longer chip label value", 2.5, true, true, None),
        // Remove background while keeping rounded_corners and weight.
        base(220.0, "longer chip label value", 2.5, false, true, None),
        // Remove rounded_corners too (`OneNode` chain).
        base(220.0, "short", 2.5, false, false, None),
        // Add non-zero padding then return to `PassThrough + Text` to verify
        // content_offset resets from `(4, 4)` back to `(0, 0)`.
        base(220.0, "short", 1.5, true, true, Some(4.0)),
        base(220.0, "short", 1.5, true, true, None),
    ]
}

#[test]
fn weighted_rounded_chip_matches_general_chain_across_mutations() {
    let sequence = chip_mutation_sequence();
    let initial = sequence[0];
    let build = |force_general: bool| {
        let slot: Rc<Cell<Option<MutableState<ChipStep>>>> = Rc::new(Cell::new(None));
        let capture = Rc::clone(&slot);
        let comp = cranpose_ui::run_test_composition(move || {
            let step = cranpose_core::rememberMutableStateOf(|| initial);
            capture.set(Some(step));
            compose_chip_row(step.get(), force_general);
        });
        (comp, slot.take().expect("step state"))
    };

    let (mut short_comp, short_state) = build(false);
    let (mut general_comp, general_state) = build(true);

    for (idx, &step) in sequence.iter().enumerate() {
        short_state.set(step);
        let (short_layout, short_sem) = step_layout_and_semantics(&mut short_comp);

        general_state.set(step);
        let (general_layout, general_sem) = step_layout_and_semantics(&mut general_comp);

        for tag in ["row", "chip", "tail", "badge"] {
            assert_eq!(
                tagged(short_layout.root(), tag).rect,
                tagged(general_layout.root(), tag).rect,
                "layout rect mismatch on {tag} at step {idx}"
            );
        }
        assert_eq!(
            chip_rects(&short_layout, "chip"),
            chip_rects(&general_layout, "chip"),
            "coordinator rects mismatch on chip at step {idx}"
        );
        assert_eq!(
            short_sem, general_sem,
            "semantics bounds mismatch at step {idx}"
        );
    }
}

#[derive(Clone)]
struct WatchedProbe {
    runs: Rc<Cell<usize>>,
    last: Rc<Cell<(Size, AlignmentLines)>>,
    constraints: Constraints,
}

impl PartialEq for WatchedProbe {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.runs, &other.runs)
            && Rc::ptr_eq(&self.last, &other.last)
            && self.constraints == other.constraints
    }
}

impl MeasurePolicy for WatchedProbe {
    fn measure(
        &self,
        _: &dyn MeasureScope,
        measurables: Measurables<'_>,
        _: Constraints,
    ) -> MeasureResult {
        self.runs.set(self.runs.get() + 1);
        let child = measurables.iter().next().expect("watched child");
        let placeable = child.measure(self.constraints);
        let size = Size::new(placeable.width(), placeable.height());
        self.last.set((size, placeable.alignment_lines()));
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

#[derive(Clone, PartialEq)]
struct MeasureChildTwice {
    first: Constraints,
    second: Constraints,
    seen: Rc<Cell<(Size, Size, AlignmentLines)>>,
}

impl MeasurePolicy for MeasureChildTwice {
    fn measure(
        &self,
        _: &dyn MeasureScope,
        measurables: Measurables<'_>,
        _: Constraints,
    ) -> MeasureResult {
        let child = measurables.iter().next().expect("child");
        let first = child.measure(self.first);
        let second = child.measure(self.second);
        let second_size = Size::new(second.width(), second.height());
        self.seen.set((
            Size::new(first.width(), first.height()),
            second_size,
            second.alignment_lines(),
        ));
        MeasureResult::new(
            second_size,
            vec![Placement::new(second.node_id(), 0.0, 0.0, 0.0)],
        )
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

#[test]
fn passthrough_text_watched_hold_matches_general_chain() {
    // Watched hold: parent forwards child's `ConstraintsHold` across resizes
    // and in-place text changes on `background + rounded_corners + Text`.
    let run_watched = |force_general: bool| {
        let runs = Rc::new(Cell::new(0_usize));
        let last = Rc::new(Cell::new((Size::default(), AlignmentLines::default())));
        let slot = Rc::new(Cell::new(None));
        let capture = Rc::clone(&slot);
        let runs_c = Rc::clone(&runs);
        let last_c = Rc::clone(&last);
        let mut comp = cranpose_ui::run_test_composition(move || {
            let text = cranpose_core::rememberMutableStateOf(|| "aaaa bbbb");
            let constraints =
                cranpose_core::rememberMutableStateOf(|| Constraints::loose(120.0, 100.0));
            capture.set(Some((text, constraints)));
            let probe = WatchedProbe {
                runs: Rc::clone(&runs_c),
                last: Rc::clone(&last_c),
                constraints: constraints.get(),
            };
            Layout(Modifier::empty(), probe, move || {
                let mut m = Modifier::empty()
                    .background(Color::RED)
                    .rounded_corners(4.0);
                if force_general {
                    m = m.padding(0.0);
                }
                BasicTextWithOptions(
                    text.get(),
                    m.content_description("watched"),
                    contract_style(),
                    TextLayoutOptions::default(),
                );
            });
        });
        let (text_s, cons_s) = slot.take().expect("watched states");
        let mut out = Vec::new();
        for (label, cons) in [
            ("aaaa bbbb", Constraints::loose(120.0, 100.0)),
            ("aaaa bbbb", Constraints::loose(90.0, 100.0)),
            ("aaaa bbbbb", Constraints::loose(90.0, 100.0)),
            ("aaaa bbbbb", Constraints::loose(110.0, 100.0)),
            ("aaaa bbbbb", Constraints::loose(36.0, 100.0)),
            ("aaaa bbbbb", Constraints::loose(46.0, 100.0)),
        ] {
            text_s.set(label);
            cons_s.set(cons);
            let (layout, _) = step_layout_and_semantics(&mut comp);
            out.push((runs.get(), last.get(), chip_rects(&layout, "watched")));
        }
        out
    };
    assert_eq!(
        run_watched(false),
        run_watched(true),
        "watched hold parity mismatch between short path and general chain"
    );
}

#[test]
fn passthrough_text_second_measure_matches_general_chain() {
    // Second measure in one frame on `PassThrough + Text`.
    let run_twice = |force_general: bool| {
        let seen = Rc::new(Cell::new((
            Size::default(),
            Size::default(),
            AlignmentLines::default(),
        )));
        let slot = Rc::new(Cell::new(None));
        let capture = Rc::clone(&slot);
        let seen_c = Rc::clone(&seen);
        let mut comp = cranpose_ui::run_test_composition(move || {
            let cfg = cranpose_core::rememberMutableStateOf(|| {
                (
                    Constraints::loose(200.0, 100.0),
                    Constraints::loose(36.0, 100.0),
                    "aaaa bbbb",
                )
            });
            capture.set(Some(cfg));
            let (first, second, label) = cfg.get();
            Layout(
                Modifier::empty(),
                MeasureChildTwice {
                    first,
                    second,
                    seen: Rc::clone(&seen_c),
                },
                move || {
                    let mut m = Modifier::empty()
                        .background(Color::BLUE)
                        .rounded_corners(5.0);
                    if force_general {
                        m = m.padding(0.0);
                    }
                    Text(label, m.content_description("twice"), contract_style());
                },
            );
        });
        let cfg_s = slot.take().expect("twice state");
        let mut out = Vec::new();
        for step in [
            (
                Constraints::loose(200.0, 100.0),
                Constraints::loose(36.0, 100.0),
                "aaaa bbbb",
            ),
            (
                Constraints::loose(36.0, 100.0),
                Constraints::loose(180.0, 100.0),
                "aaaa bbbb",
            ),
            (
                Constraints::loose(180.0, 100.0),
                Constraints::loose(36.0, 100.0),
                "cccc dddd eeee",
            ),
        ] {
            cfg_s.set(step);
            let (layout, _) = step_layout_and_semantics(&mut comp);
            out.push((seen.get(), chip_rects(&layout, "twice")));
        }
        out
    };
    assert_eq!(
        run_twice(false),
        run_twice(true),
        "second-measure parity mismatch between short path and general chain"
    );
}

#[derive(Clone)]
struct CustomLeafElement {
    width: f32,
    height: f32,
    runs: Rc<Cell<usize>>,
}

impl PartialEq for CustomLeafElement {
    fn eq(&self, other: &Self) -> bool {
        self.width.to_bits() == other.width.to_bits()
            && self.height.to_bits() == other.height.to_bits()
            && Rc::ptr_eq(&self.runs, &other.runs)
    }
}

impl fmt::Debug for CustomLeafElement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CustomLeafElement")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish()
    }
}

impl Hash for CustomLeafElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.width.to_bits().hash(state);
        self.height.to_bits().hash(state);
        Rc::as_ptr(&self.runs).hash(state);
    }
}

struct CustomLeafNode {
    width: f32,
    height: f32,
    runs: Rc<Cell<usize>>,
    state: NodeState,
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
    fn measure(
        &self,
        _: &mut dyn ModifierNodeContext,
        measurable: &dyn FoundationMeasurable,
        constraints: Constraints,
    ) -> LayoutModifierMeasureResult {
        self.runs.set(self.runs.get() + 1);
        let _ = measurable.measure(constraints);
        let (w, h) = constraints.constrain(self.width, self.height);
        LayoutModifierMeasureResult::with_size(Size::new(w, h))
            .with_alignment_lines(AlignmentLines::new(Some(h * 0.5), Some(h * 0.5)))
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

impl ModifierNodeElement for CustomLeafElement {
    type Node = CustomLeafNode;

    fn create(&self) -> Self::Node {
        CustomLeafNode {
            width: self.width,
            height: self.height,
            runs: Rc::clone(&self.runs),
            state: NodeState::new(),
        }
    }

    fn update(&self, node: &mut Self::Node) {
        node.width = self.width;
        node.height = self.height;
        node.runs = Rc::clone(&self.runs);
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::LAYOUT
    }
}

#[test]
fn custom_layout_node_after_passthrough_falls_back_cleanly() {
    let run_custom = |force_general: bool| {
        let leaf_runs = Rc::new(Cell::new(0_usize));
        let probe_runs = Rc::new(Cell::new(0_usize));
        let last = Rc::new(Cell::new((Size::default(), AlignmentLines::default())));
        let slot: Rc<Cell<Option<MutableState<Constraints>>>> = Rc::new(Cell::new(None));
        let capture = Rc::clone(&slot);
        let elem = CustomLeafElement {
            width: 30.0,
            height: 16.0,
            runs: Rc::clone(&leaf_runs),
        };
        let probe_runs_c = Rc::clone(&probe_runs);
        let last_c = Rc::clone(&last);
        let mut comp = cranpose_ui::run_test_composition(move || {
            let constraints =
                cranpose_core::rememberMutableStateOf(|| Constraints::loose(120.0, 80.0));
            capture.set(Some(constraints));
            let elem = elem.clone();
            let probe = WatchedProbe {
                runs: Rc::clone(&probe_runs_c),
                last: Rc::clone(&last_c),
                constraints: constraints.get(),
            };
            Layout(Modifier::empty(), probe, move || {
                let mut m = Modifier::empty()
                    .background(Color::WHITE)
                    .rounded_corners(4.0);
                if force_general {
                    m = m.padding(0.0);
                }
                Layout(
                    m.then(Modifier::with_element(elem.clone()))
                        .content_description("custom_pt"),
                    EmptyMeasurePolicy::new(),
                    || {},
                );
            });
        });
        let cons_s = slot.take().expect("custom state");
        let mut out = Vec::new();
        for cons in [
            Constraints::loose(120.0, 80.0),
            Constraints::loose(80.0, 80.0),
            Constraints::tight(20.0, 12.0),
        ] {
            cons_s.set(cons);
            let (layout, _) = step_layout_and_semantics(&mut comp);
            out.push((
                leaf_runs.get(),
                probe_runs.get(),
                last.get(),
                tagged(layout.root(), "custom_pt").rect,
            ));
        }
        out
    };
    assert_eq!(
        run_custom(false),
        run_custom(true),
        "custom leaf node after PassThrough diverged from general chain"
    );
}
