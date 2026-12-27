use std::{
    cell::Cell,
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_core::{MutableState, rememberMutableStateOf};
use cranpose_foundation::{
    DelegatableNode, LayoutModifierNode, Measurable, ModifierNode, ModifierNodeContext,
    ModifierNodeElement, NodeCapabilities, NodeState,
};
use cranpose_ui::{
    Box, BoxSpec, Column, ColumnSpec, Constraints, IntrinsicSize, Layout, LinearArrangement,
    MeasureResult, Modifier, Placement, Row, RowSpec, Size, Text,
};
use cranpose_ui_layout::{Measurables, MeasurePolicy, MeasureScope};

use crate::{text_contract::contract_style, text_measured_layout_integration::layout_composition};

const VIEWPORT: Size = Size {
    width: 480.0,
    height: 320.0,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum MeasureChild {
    Skip,
    Measure,
}

#[derive(Clone)]
struct ProbePolicy {
    cross: f32,
    measure_child: MeasureChild,
    observed: Rc<Cell<[f32; 4]>>,
}

impl PartialEq for ProbePolicy {
    fn eq(&self, other: &Self) -> bool {
        self.cross.to_bits() == other.cross.to_bits()
            && self.measure_child == other.measure_child
            && Rc::ptr_eq(&self.observed, &other.observed)
    }
}

impl MeasurePolicy for ProbePolicy {
    fn measure(
        &self,
        _: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
    ) -> MeasureResult {
        let mut placements = Vec::new();
        if let Some(child) = measurables.get(0) {
            self.observed.set([
                child.min_intrinsic_width(self.cross),
                child.max_intrinsic_width(self.cross),
                child.min_intrinsic_height(self.cross),
                child.max_intrinsic_height(self.cross),
            ]);
            if self.measure_child == MeasureChild::Measure {
                let p = child.measure(Constraints {
                    min_width: 0.0,
                    max_width: self.cross.clamp(1.0, 480.0),
                    min_height: 0.0,
                    max_height: 320.0,
                });
                placements.push(Placement::new(p.node_id(), 0.0, 0.0, 0.0));
            }
        }
        let (w, h) = constraints.constrain(100.0, 40.0);
        MeasureResult::new(Size::new(w, h), placements)
    }

    fn min_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        100.0
    }

    fn max_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        100.0
    }

    fn min_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        40.0
    }

    fn max_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        40.0
    }
}

#[derive(Clone, PartialEq)]
struct StepPolicy;

impl MeasurePolicy for StepPolicy {
    fn measure(
        &self,
        _: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
    ) -> MeasureResult {
        let mut max_w = 12.0_f32;
        let mut max_h = 10.0_f32;
        let mut placements = Vec::new();
        for child in measurables {
            let p = child.measure(Constraints {
                min_width: 0.0,
                max_width: constraints.max_width,
                min_height: 0.0,
                max_height: constraints.max_height,
            });
            max_w = max_w.max(p.width());
            max_h = max_h.max(p.height());
            placements.push(Placement::new(p.node_id(), 0.0, 0.0, 0.0));
        }
        let (w, h) = constraints.constrain(max_w, max_h);
        MeasureResult::new(Size::new(w, h), placements)
    }

    fn min_intrinsic_width(&self, measurables: Measurables<'_>, height: f32) -> f32 {
        let base = if height.is_finite() {
            12.0 + (height.clamp(0.0, 500.0) * 0.2).floor()
        } else {
            18.0
        };
        measurables
            .iter()
            .map(|c| c.min_intrinsic_width(height))
            .fold(base, f32::max)
    }

    fn max_intrinsic_width(&self, measurables: Measurables<'_>, height: f32) -> f32 {
        self.min_intrinsic_width(measurables, height) + 4.0
    }

    fn min_intrinsic_height(&self, measurables: Measurables<'_>, width: f32) -> f32 {
        let base = if width.is_finite() {
            10.0 + (width.clamp(0.0, 500.0) * 0.25).floor()
        } else {
            24.0
        };
        measurables
            .iter()
            .map(|c| c.min_intrinsic_height(width))
            .fold(base, f32::max)
    }

    fn max_intrinsic_height(&self, measurables: Measurables<'_>, width: f32) -> f32 {
        self.min_intrinsic_height(measurables, width) + 2.0
    }
}

#[derive(Debug)]
struct AspectRatioNode {
    ratio: f32,
    state: NodeState,
}

impl DelegatableNode for AspectRatioNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl ModifierNode for AspectRatioNode {
    fn as_layout_node(&self) -> Option<&dyn LayoutModifierNode> {
        Some(self)
    }
}

impl LayoutModifierNode for AspectRatioNode {
    fn measure(
        &self,
        _: &mut dyn ModifierNodeContext,
        measurable: &dyn Measurable,
        constraints: Constraints,
    ) -> cranpose_ui::LayoutModifierMeasureResult {
        let width = constraints.max_width.min(200.0).max(constraints.min_width);
        let height = (width / self.ratio).clamp(constraints.min_height, constraints.max_height);
        let p = measurable.measure(Constraints::tight(width, height));
        cranpose_ui::LayoutModifierMeasureResult::with_size(Size::new(p.width(), p.height()))
    }

    fn min_intrinsic_width(&self, measurable: &dyn Measurable, height: f32, _: f32) -> f32 {
        if cranpose_ui_graphics::float::is_finite_positive(height) {
            height * self.ratio
        } else {
            measurable.min_intrinsic_width(height)
        }
    }

    fn max_intrinsic_width(&self, measurable: &dyn Measurable, height: f32, _: f32) -> f32 {
        if cranpose_ui_graphics::float::is_finite_positive(height) {
            height * self.ratio
        } else {
            measurable.max_intrinsic_width(height)
        }
    }

    fn min_intrinsic_height(&self, measurable: &dyn Measurable, width: f32, _: f32) -> f32 {
        if cranpose_ui_graphics::float::is_finite_positive(width) {
            width / self.ratio
        } else {
            measurable.min_intrinsic_height(width)
        }
    }

    fn max_intrinsic_height(&self, measurable: &dyn Measurable, width: f32, _: f32) -> f32 {
        if cranpose_ui_graphics::float::is_finite_positive(width) {
            width / self.ratio
        } else {
            measurable.max_intrinsic_height(width)
        }
    }
}

#[derive(Clone, Debug)]
struct AspectRatioElement {
    ratio: f32,
}

impl PartialEq for AspectRatioElement {
    fn eq(&self, other: &Self) -> bool {
        self.ratio.to_bits() == other.ratio.to_bits()
    }
}

impl Eq for AspectRatioElement {}

impl Hash for AspectRatioElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.ratio.to_bits().hash(state);
    }
}

impl ModifierNodeElement for AspectRatioElement {
    type Node = AspectRatioNode;

    fn create(&self) -> Self::Node {
        AspectRatioNode {
            ratio: self.ratio,
            state: NodeState::new(),
        }
    }

    fn update(&self, node: &mut Self::Node) {
        node.ratio = self.ratio;
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::LAYOUT
    }
}

fn bits4(values: [f32; 4]) -> [u32; 4] {
    values.map(f32::to_bits)
}

#[test]
fn unclean_node_does_not_keep_stale_intrinsic_across_skipped_dirty_bubble() {
    let observed = Rc::new(Cell::new([0.0; 4]));
    let observed_ref = Rc::clone(&observed);
    let label_slot = Rc::new(Cell::new(None));
    let width_slot = Rc::new(Cell::new(None));
    let mode_slot = Rc::new(Cell::new(None));
    let ls = Rc::clone(&label_slot);
    let ws = Rc::clone(&width_slot);
    let ms = Rc::clone(&mode_slot);

    let mut composition = cranpose_ui::run_test_composition(move || {
        let label = rememberMutableStateOf(|| "one".to_string());
        let width = rememberMutableStateOf(|| 100.0_f32);
        let mode = rememberMutableStateOf(|| MeasureChild::Measure);
        ls.set(Some(label));
        ws.set(Some(width));
        ms.set(Some(mode));
        Layout(
            Modifier::empty(),
            ProbePolicy {
                cross: width.get(),
                measure_child: mode.get(),
                observed: Rc::clone(&observed_ref),
            },
            move || {
                Column(Modifier::empty(), ColumnSpec::default(), move || {
                    Text(label.get(), Modifier::empty(), contract_style());
                });
            },
        );
    });
    let label = label_slot.get().expect("label state");
    let width = width_slot.get().expect("width state");
    let mode = mode_slot.get().expect("mode state");

    // Frame 1: measure N cleanly with short 1-line text.
    layout_composition(&mut composition, VIEWPORT);
    let single_line_h = observed.get()[2];

    // Frame 2: text changes to tall wrapping string; N is marked dirty, asked
    // at 100.0, and NOT measured so N remains marked.
    label.set("alpha beta gamma delta epsilon zeta eta theta iota kappa".to_string());
    width.set(100.0);
    mode.set(MeasureChild::Skip);
    while composition.process_invalid_scopes().expect("recompose") {}
    layout_composition(&mut composition, VIEWPORT);
    let tall_h = observed.get()[2];
    assert!(tall_h > single_line_h, "wrapped text should be taller");

    // Frame 3: text changes back to 1-line string; DirtyBubble skips N (already
    // marked), parent asks at 120.0 and NOW measures N so N becomes clean.
    label.set("short".to_string());
    width.set(120.0);
    mode.set(MeasureChild::Measure);
    while composition.process_invalid_scopes().expect("recompose") {}
    layout_composition(&mut composition, VIEWPORT);
    assert_eq!(observed.get()[2].to_bits(), single_line_h.to_bits());

    // Frame 4: parent asks at 100.0 again; must see the current 1-line height,
    // not stale `tall_h` from Frame 2.
    width.set(100.0);
    while composition.process_invalid_scopes().expect("recompose") {}
    layout_composition(&mut composition, VIEWPORT);
    assert_eq!(
        observed.get()[2].to_bits(),
        single_line_h.to_bits(),
        "stale intrinsic from Frame 2 survived into clean Frame 4"
    );
}

fn measure_fresh<F: Fn() + Clone + 'static>(cross: f32, content: F) -> [f32; 4] {
    let observed = Rc::new(Cell::new([0.0; 4]));
    let observed_ref = Rc::clone(&observed);
    let mut fresh = cranpose_ui::run_test_composition(move || {
        Layout(
            Modifier::empty(),
            ProbePolicy {
                cross,
                measure_child: MeasureChild::Measure,
                observed: Rc::clone(&observed_ref),
            },
            content.clone(),
        );
    });
    layout_composition(&mut fresh, VIEWPORT);
    observed.get()
}

fn emit_two_chips(text: String) {
    let ta = text.clone();
    let tb = text;
    Row(
        Modifier::empty().height_intrinsic(IntrinsicSize::Min),
        RowSpec::default(),
        move || {
            let ta2 = ta.clone();
            let tb2 = tb.clone();
            Box(
                Modifier::empty().width(55.0).padding(3.0),
                BoxSpec::default(),
                move || {
                    Text(ta2.clone(), Modifier::empty(), contract_style());
                },
            );
            Box(
                Modifier::empty().weight(1.0).padding(3.0),
                BoxSpec::default(),
                move || {
                    Text(tb2.clone(), Modifier::empty(), contract_style());
                },
            );
        },
    );
}

#[test]
fn two_chips_same_text_other_widths_and_same_node_two_widths() {
    let text = "same chip text wrapping across narrow width".to_string();
    let observed = Rc::new(Cell::new([0.0; 4]));
    let observed_ref = Rc::clone(&observed);
    let width_slot = Rc::new(Cell::new(None));
    let ws = Rc::clone(&width_slot);
    let text_live = text.clone();

    let mut composition = cranpose_ui::run_test_composition(move || {
        let width = rememberMutableStateOf(|| 60.0_f32);
        ws.set(Some(width));
        let t = text_live.clone();
        Layout(
            Modifier::empty(),
            ProbePolicy {
                cross: width.get(),
                measure_child: MeasureChild::Measure,
                observed: Rc::clone(&observed_ref),
            },
            move || emit_two_chips(t.clone()),
        );
    });
    let width = width_slot.get().expect("width state");

    for &w in &[60.0, 420.0, 95.0, 420.0, 60.0, 140.0, f32::INFINITY, 60.0] {
        width.set(w);
        while composition.process_invalid_scopes().expect("recompose") {}
        layout_composition(&mut composition, VIEWPORT);
        let t = text.clone();
        let expected = measure_fresh(w, move || emit_two_chips(t.clone()));
        assert_eq!(
            bits4(observed.get()),
            bits4(expected),
            "mismatch at width {w}"
        );
    }
}

fn emit_weighted_pair(label: String) {
    Row(
        Modifier::empty()
            .padding(4.0)
            .height_intrinsic(IntrinsicSize::Min),
        RowSpec::default().horizontal_arrangement(LinearArrangement::SpacedBy(6.0)),
        move || {
            let text = label.clone();
            Column(
                Modifier::empty().weight(1.0),
                ColumnSpec::default(),
                move || {
                    Text(text.clone(), Modifier::empty(), contract_style());
                },
            );
            Column(Modifier::empty().weight(1.0), ColumnSpec::default(), || {
                Text("tag".to_string(), Modifier::empty(), contract_style());
            });
        },
    );
}

#[test]
fn in_place_same_length_text_change_invalidates_ancestor_intrinsics() {
    let narrow_same_len = "iiiiiiiiiiii".to_string();
    let wide_same_len = "MMMMMMMMMMMM".to_string();
    assert_eq!(narrow_same_len.len(), wide_same_len.len());

    let observed = Rc::new(Cell::new([0.0; 4]));
    let observed_ref = Rc::clone(&observed);
    let label_slot = Rc::new(Cell::new(None));
    let width_slot = Rc::new(Cell::new(None));
    let ls = Rc::clone(&label_slot);
    let ws = Rc::clone(&width_slot);
    let init_label = narrow_same_len.clone();

    let mut composition = cranpose_ui::run_test_composition(move || {
        let label = rememberMutableStateOf(|| init_label.clone());
        let width = rememberMutableStateOf(|| 130.0_f32);
        ls.set(Some(label));
        ws.set(Some(width));
        Layout(
            Modifier::empty(),
            ProbePolicy {
                cross: width.get(),
                measure_child: MeasureChild::Measure,
                observed: Rc::clone(&observed_ref),
            },
            move || emit_weighted_pair(label.get()),
        );
    });
    let label = label_slot.get().expect("label state");
    let width = width_slot.get().expect("width state");

    let steps = [
        (&narrow_same_len, 130.0_f32),
        (&narrow_same_len, 145.0_f32),
        (&wide_same_len, 145.0_f32),
        (&wide_same_len, 130.0_f32),
        (&narrow_same_len, 130.0_f32),
    ];
    for (text, w) in steps {
        label.set(text.clone());
        width.set(w);
        while composition.process_invalid_scopes().expect("recompose") {}
        layout_composition(&mut composition, VIEWPORT);
        let text_copy = text.clone();
        let expected = measure_fresh(w, move || emit_weighted_pair(text_copy.clone()));
        assert_eq!(
            bits4(observed.get()),
            bits4(expected),
            "mismatch for `{text}` at width {w}"
        );
    }
}

#[test]
fn bottom_up_invalidates_transitive_intrinsic_reader_when_measured_size_stays() {
    let observed = Rc::new(Cell::new([0.0; 4]));
    let observed_ref = Rc::clone(&observed);
    let label_slot = Rc::new(Cell::new(None));
    let ls = Rc::clone(&label_slot);

    let mut composition = cranpose_ui::run_test_composition(move || {
        let label =
            rememberMutableStateOf(|| "alpha beta gamma delta epsilon zeta eta theta".to_string());
        ls.set(Some(label));
        Layout(
            Modifier::empty(),
            ProbePolicy {
                cross: 95.5,
                measure_child: MeasureChild::Measure,
                observed: Rc::clone(&observed_ref),
            },
            move || {
                Column(
                    Modifier::empty(),
                    ColumnSpec::default().vertical_arrangement(LinearArrangement::SpacedBy(4.0)),
                    move || {
                        Box(
                            Modifier::empty().padding(4.0).fill_max_width(),
                            BoxSpec::default(),
                            || {
                                Text(
                                    "two words wrap nicely".to_string(),
                                    Modifier::empty().padding(3.0).width(90.0),
                                    contract_style(),
                                );
                            },
                        );
                        Column(
                            Modifier::empty().padding(6.0),
                            ColumnSpec::default()
                                .vertical_arrangement(LinearArrangement::SpacedBy(4.0)),
                            move || {
                                Text(label.get(), Modifier::empty().weight(1.0), contract_style());
                                Text(
                                    "MMMMMMMMMMMM".to_string(),
                                    Modifier::empty().offset(2.0, 1.0),
                                    contract_style(),
                                );
                            },
                        );
                    },
                );
            },
        );
    });
    let label = label_slot.get().expect("label state");

    layout_composition(&mut composition, VIEWPORT);
    let wide_max_w = observed.get()[1];

    // Inner Column keeps the same measured width (dominated by "MMMMMMMMMMMM")
    // and weighted height, yet its max_intrinsic_width shrinks sharply.
    label.set("a".to_string());
    while composition.process_invalid_scopes().expect("recompose") {}
    layout_composition(&mut composition, VIEWPORT);
    let narrow_max_w = observed.get()[1];
    assert!(
        narrow_max_w < wide_max_w,
        "transitive intrinsic reader stayed stale at {wide_max_w} instead of shrinking"
    );
}

#[test]
fn inner_intrinsic_cache_hit_preserves_child_invalidation() {
    let label_slot = Rc::new(Cell::new(None));
    let width_slot = Rc::new(Cell::new(None));
    let ls = Rc::clone(&label_slot);
    let ws = Rc::clone(&width_slot);

    let mut composition = cranpose_ui::run_test_composition(move || {
        let label = rememberMutableStateOf(|| "short".to_string());
        let width = rememberMutableStateOf(|| 240.0_f32);
        ls.set(Some(label));
        ws.set(Some(width));
        Box(
            Modifier::empty().width(width.get()),
            BoxSpec::default(),
            move || {
                emit_weighted_pair(label.get());
            },
        );
    });
    let label = label_slot.get().expect("label state");
    let width = width_slot.get().expect("width state");

    // Frame 0 (unclean), Frame 1 (clean miss -> stores inner intrinsic range),
    // Frame 2 (clean hit inside range -> skips inner walk, must carry forward
    // FLAG_READ_INTRINSICS on the Row's children).
    let t0 = layout_composition(&mut composition, VIEWPORT);
    let h0 = t0.root().rect.height;

    width.set(220.0);
    while composition.process_invalid_scopes().expect("recompose") {}
    let t1 = layout_composition(&mut composition, VIEWPORT);
    assert_eq!(t1.root().rect.height.to_bits(), h0.to_bits());

    width.set(200.0);
    while composition.process_invalid_scopes().expect("recompose") {}
    let t2 = layout_composition(&mut composition, VIEWPORT);
    assert_eq!(t2.root().rect.height.to_bits(), h0.to_bits());

    // Frame 3: child text grows to wrap across multiple lines at the same Row
    // width. Bottom-up pass must still re-measure Row and grow its height.
    label.set("alpha beta gamma delta epsilon zeta eta theta iota kappa".to_string());
    while composition.process_invalid_scopes().expect("recompose") {}
    let t3 = layout_composition(&mut composition, VIEWPORT);
    assert!(
        t3.root().rect.height > h0,
        "Row height stayed at {h0} after inner-link cache hit and child text growth"
    );
}

struct Rng(u64);

impl Rng {
    fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        (x >> 16) as u32
    }

    fn range(&mut self, upper: usize) -> usize {
        (self.next_u32() as usize) % upper
    }
}

#[derive(Clone)]
struct TextSpec {
    slot: usize,
    pad: f32,
    fixed_w: Option<f32>,
    offset: bool,
    aspect: Option<f32>,
}

#[derive(Clone)]
struct BoxNodeSpec {
    pad: f32,
    fill_w: bool,
    intrinsic: Option<IntrinsicSize>,
    children: Vec<Spec>,
}

#[derive(Clone)]
enum Spec {
    Text(TextSpec),
    BoxNode(BoxNodeSpec),
    ColumnNode {
        pad: f32,
        spacing: f32,
        children: Vec<(Self, Option<f32>)>,
    },
    RowNode {
        pad: f32,
        spacing: f32,
        intrinsic: Option<IntrinsicSize>,
        children: Vec<(Self, Option<f32>)>,
    },
    CustomStep {
        children: Vec<Self>,
    },
}

const TEXT_BANK: &[&str] = &[
    "",
    "a",
    "short text",
    "iiiiiiiiiiii",
    "MMMMMMMMMMMM",
    "two words wrap nicely across narrow cards",
    "alpha beta gamma delta epsilon zeta eta theta",
];

fn random_spec(rng: &mut Rng, depth: usize, slots: usize) -> Spec {
    if depth == 0 {
        return Spec::Text(TextSpec {
            slot: rng.range(slots),
            pad: [0.0, 3.0, 5.5][rng.range(3)],
            fixed_w: [None, None, Some(48.0), Some(90.0)][rng.range(4)],
            offset: rng.range(3) == 0,
            aspect: [None, None, None, Some(1.5)][rng.range(4)],
        });
    }
    match rng.range(5) {
        0 => Spec::BoxNode(BoxNodeSpec {
            pad: [0.0, 4.0][rng.range(2)],
            fill_w: rng.range(3) == 0,
            intrinsic: [None, None, Some(IntrinsicSize::Min)][rng.range(3)],
            children: (0..1 + rng.range(2))
                .map(|_| random_spec(rng, depth - 1, slots))
                .collect(),
        }),
        1 => Spec::ColumnNode {
            pad: [0.0, 2.0, 6.0][rng.range(3)],
            spacing: [0.0, 4.0][rng.range(2)],
            children: (0..1 + rng.range(3))
                .map(|_| {
                    let w = [None, None, Some(1.0), Some(2.0)][rng.range(4)];
                    (random_spec(rng, depth - 1, slots), w)
                })
                .collect(),
        },
        2 => Spec::RowNode {
            pad: [0.0, 4.0][rng.range(2)],
            spacing: [0.0, 5.0][rng.range(2)],
            intrinsic: [None, Some(IntrinsicSize::Min), Some(IntrinsicSize::Max)][rng.range(3)],
            children: (0..1 + rng.range(3))
                .map(|_| {
                    let w = [None, Some(1.0), Some(1.5), Some(2.0)][rng.range(4)];
                    (random_spec(rng, depth - 1, slots), w)
                })
                .collect(),
        },
        3 => Spec::CustomStep {
            children: vec![random_spec(rng, depth - 1, slots)],
        },
        _ => random_spec(rng, 0, slots),
    }
}

#[derive(Clone, Copy, PartialEq)]
struct FrameTweaks {
    pad_delta: f32,
    width_delta: f32,
    weight_scale: f32,
}

#[derive(Clone)]
enum TreeSource {
    Live {
        texts: MutableState<Vec<String>>,
        tweaks: MutableState<FrameTweaks>,
    },
    Fixed {
        texts: Rc<[String]>,
        tweaks: FrameTweaks,
    },
}

impl TreeSource {
    fn text(&self, slot: usize) -> String {
        match self {
            Self::Live { texts, .. } => texts.get()[slot].clone(),
            Self::Fixed { texts, .. } => texts[slot].clone(),
        }
    }

    fn tweaks(&self) -> FrameTweaks {
        match self {
            Self::Live { tweaks, .. } => tweaks.get(),
            Self::Fixed { tweaks, .. } => *tweaks,
        }
    }
}

fn emit_text_spec(spec: &TextSpec, source: &TreeSource, mut modifier: Modifier) {
    let tweaks = source.tweaks();
    let pad = spec.pad
        + if spec.pad > 0.0 {
            tweaks.pad_delta
        } else {
            0.0
        };
    if pad > 0.0 {
        modifier = modifier.padding(pad);
    }
    if let Some(w) = spec.fixed_w {
        modifier = modifier.width((w + tweaks.width_delta).max(16.0));
    }
    if spec.offset {
        modifier = modifier.offset(2.0, 1.0);
    }
    if let Some(ratio) = spec.aspect {
        modifier = modifier.then(Modifier::from_element(AspectRatioElement { ratio }));
    }
    Text(source.text(spec.slot), modifier, contract_style());
}

fn emit_box_spec(spec: &BoxNodeSpec, source: &TreeSource, mut modifier: Modifier) {
    let pad = spec.pad
        + if spec.pad > 0.0 {
            source.tweaks().pad_delta
        } else {
            0.0
        };
    if pad > 0.0 {
        modifier = modifier.padding(pad);
    }
    if spec.fill_w {
        modifier = modifier.fill_max_width();
    }
    if let Some(kind) = spec.intrinsic {
        modifier = modifier.height_intrinsic(kind);
    }
    let children = spec.children.clone();
    let source = source.clone();
    Box(modifier, BoxSpec::default(), move || {
        for child in &children {
            emit_spec(child, &source, Modifier::empty());
        }
    });
}

fn emit_flex_children(children: &[(Spec, Option<f32>)], source: &TreeSource) {
    let scale = source.tweaks().weight_scale;
    for (child, weight) in children {
        let modifier = match *weight {
            Some(w) => Modifier::empty().weight(w * scale),
            None => Modifier::empty(),
        };
        emit_spec(child, source, modifier);
    }
}

fn emit_spec(spec: &Spec, source: &TreeSource, extra: Modifier) {
    match spec {
        Spec::Text(text) => emit_text_spec(text, source, extra),
        Spec::BoxNode(box_spec) => emit_box_spec(box_spec, source, extra),
        Spec::ColumnNode {
            pad,
            spacing,
            children,
        } => {
            let eff_pad = *pad
                + if *pad > 0.0 {
                    source.tweaks().pad_delta
                } else {
                    0.0
                };
            let m = if eff_pad > 0.0 {
                extra.padding(eff_pad)
            } else {
                extra
            };
            let spec = if *spacing > 0.0 {
                ColumnSpec::default().vertical_arrangement(LinearArrangement::SpacedBy(*spacing))
            } else {
                ColumnSpec::default()
            };
            let children = children.clone();
            let source = source.clone();
            Column(m, spec, move || emit_flex_children(&children, &source));
        }
        Spec::RowNode {
            pad,
            spacing,
            intrinsic,
            children,
        } => {
            let eff_pad = *pad
                + if *pad > 0.0 {
                    source.tweaks().pad_delta
                } else {
                    0.0
                };
            let mut m = if eff_pad > 0.0 {
                extra.padding(eff_pad)
            } else {
                extra
            };
            if let Some(kind) = *intrinsic {
                m = m.height_intrinsic(kind);
            }
            let spec = if *spacing > 0.0 {
                RowSpec::default().horizontal_arrangement(LinearArrangement::SpacedBy(*spacing))
            } else {
                RowSpec::default()
            };
            let children = children.clone();
            let source = source.clone();
            Row(m, spec, move || emit_flex_children(&children, &source));
        }
        Spec::CustomStep { children } => {
            let children = children.clone();
            let source = source.clone();
            Layout(extra, StepPolicy, move || {
                for child in &children {
                    emit_spec(child, &source, Modifier::empty());
                }
            });
        }
    }
}

#[test]
fn random_trees_match_uncached_oracle_by_bits() {
    let mut rng = Rng(0xC0A4_D05E_5EED_CAFE);
    let widths = [
        0.0,
        1.0,
        32.0,
        64.0,
        95.5,
        137.0,
        210.0,
        420.0,
        f32::INFINITY,
    ];
    let pad_deltas = [0.0_f32, 0.0, 2.0, 5.0];
    let width_deltas = [0.0_f32, 0.0, -12.0, 18.0];
    let weight_scales = [1.0_f32, 1.0, 0.5, 2.5];
    for tree_idx in 0..24 {
        let slots = 3;
        let spec = random_spec(&mut rng, 2, slots);
        let init_texts: Vec<String> = (0..slots)
            .map(|_| TEXT_BANK[rng.range(TEXT_BANK.len())].to_string())
            .collect();
        let observed = Rc::new(Cell::new([0.0; 4]));
        let observed_ref = Rc::clone(&observed);
        let texts_slot = Rc::new(Cell::new(None));
        let tweaks_slot = Rc::new(Cell::new(None));
        let width_slot = Rc::new(Cell::new(None));
        let ts = Rc::clone(&texts_slot);
        let tws = Rc::clone(&tweaks_slot);
        let ws = Rc::clone(&width_slot);
        let spec_live = spec.clone();

        let mut composition = cranpose_ui::run_test_composition(move || {
            let texts = rememberMutableStateOf(|| init_texts.clone());
            let tweaks = rememberMutableStateOf(|| FrameTweaks {
                pad_delta: 0.0,
                width_delta: 0.0,
                weight_scale: 1.0,
            });
            let width = rememberMutableStateOf(|| 120.0_f32);
            ts.set(Some(texts));
            tws.set(Some(tweaks));
            ws.set(Some(width));
            let s = spec_live.clone();
            let live = TreeSource::Live { texts, tweaks };
            Layout(
                Modifier::empty(),
                ProbePolicy {
                    cross: width.get(),
                    measure_child: MeasureChild::Measure,
                    observed: Rc::clone(&observed_ref),
                },
                move || emit_spec(&s, &live, Modifier::empty()),
            );
        });
        let texts_state = texts_slot.get().expect("texts state");
        let tweaks_state = tweaks_slot.get().expect("tweaks state");
        let width_state = width_slot.get().expect("width state");

        for frame in 0..6 {
            let w = widths[rng.range(widths.len())];
            if frame % 2 == 1 {
                let mut next = texts_state.get();
                let slot = rng.range(slots);
                next[slot] = TEXT_BANK[rng.range(TEXT_BANK.len())].to_string();
                texts_state.set(next);
            }
            if frame % 3 == 2 {
                tweaks_state.set(FrameTweaks {
                    pad_delta: pad_deltas[rng.range(pad_deltas.len())],
                    width_delta: width_deltas[rng.range(width_deltas.len())],
                    weight_scale: weight_scales[rng.range(weight_scales.len())],
                });
            }
            width_state.set(w);
            while composition.process_invalid_scopes().expect("recompose") {}
            layout_composition(&mut composition, VIEWPORT);
            let snapshot = TreeSource::Fixed {
                texts: Rc::from(texts_state.get()),
                tweaks: tweaks_state.get(),
            };
            let s = spec.clone();
            let expected = measure_fresh(w, move || emit_spec(&s, &snapshot, Modifier::empty()));
            assert_eq!(
                bits4(observed.get()),
                bits4(expected),
                "tree {tree_idx} frame {frame} width {w}: cached {:?} != oracle {:?}",
                observed.get(),
                expected,
            );
        }
    }
}
