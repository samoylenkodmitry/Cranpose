use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, rememberMutableStateOf, with_key};
use cranpose_ui::{
    Alignment, Box, BoxSpec, Column, ColumnSpec, Constraints, Density, IntrinsicSize, Layout,
    LayoutDirection, LayoutTree, MeasureResult, Modifier, Placement, ProvideLayoutDirection, Row,
    RowSpec, Size, Text, density::ProvideDensity,
};
use cranpose_ui_layout::{Measurables, MeasurePolicy, MeasureScope};

use crate::{
    directional_layout::tagged, text_contract::contract_style,
    text_measured_layout_integration::layout_composition,
};

const VIEWPORT: Size = Size {
    width: 260.0,
    height: 180.0,
};

fn rect_of(layout: &LayoutTree, tag: &str) -> (f32, f32, f32, f32) {
    let rect = tagged(layout.root(), tag).rect;
    (rect.x, rect.y, rect.width, rect.height)
}

fn layout_frame(comp: &mut cranpose_ui::TestComposition, viewport: Size) -> LayoutTree {
    while comp.process_invalid_scopes().expect("recompose frame") {}
    layout_composition(comp, viewport)
}

fn emit_children_list(ids: Vec<u32>) {
    Column(
        Modifier::empty()
            .fill_max_width()
            .content_description("list"),
        ColumnSpec::default(),
        move || {
            for &id in &ids {
                with_key(&id, || {
                    let h = 10.0 + (id as f32) * 5.0;
                    let w = 20.0 + (id as f32) * 8.0;
                    Box(
                        Modifier::empty()
                            .size_points(w, h)
                            .content_description(format!("item-{id}")),
                        BoxSpec::default(),
                        || {},
                    );
                });
            }
        },
    );
}

#[test]
fn direct_parts_invalidation_children_added_removed_and_reordered() {
    let state_slot: Rc<Cell<Option<MutableState<Vec<u32>>>>> = Rc::new(Cell::new(None));
    let slot_ui = Rc::clone(&state_slot);

    let mut comp = cranpose_ui::run_test_composition(move || {
        let items = rememberMutableStateOf(|| vec![1u32, 2, 3]);
        slot_ui.set(Some(items));
        emit_children_list(items.get());
    });
    // Settle two frames so every node becomes direct-ready before mutating children.
    let _first = layout_frame(&mut comp, VIEWPORT);
    let _second = layout_frame(&mut comp, VIEWPORT);

    let items = state_slot.take().expect("items state");
    let sequences: &[&[u32]] = &[
        &[1, 2, 3, 4],
        &[4, 2, 1, 3],
        &[4, 3],
        &[3, 5, 4, 6],
        &[],
        &[2, 1],
    ];
    for seq in sequences {
        items.set(seq.to_vec());
        let updated = layout_frame(&mut comp, VIEWPORT);
        let expected_seq = seq.to_vec();
        let mut fresh_comp = cranpose_ui::run_test_composition(move || {
            emit_children_list(expected_seq.clone());
        });
        let fresh = layout_frame(&mut fresh_comp, VIEWPORT);
        assert_eq!(
            rect_of(&updated, "list"),
            rect_of(&fresh, "list"),
            "list rect mismatch for sequence {seq:?}"
        );
        for &id in *seq {
            let tag = format!("item-{id}");
            assert_eq!(
                rect_of(&updated, &tag),
                rect_of(&fresh, &tag),
                "child {tag} rect mismatch for sequence {seq:?}"
            );
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModStep {
    Initial,
    PaddingChange,
    SizeInPlace,
    FillChange,
    OffsetChange,
    ParentDataWeight,
    ParentDataBoxAlign,
    TextTick,
}

fn emit_mod_step(step: ModStep) {
    let row_a_mod = match step {
        ModStep::Initial => Modifier::empty().padding(4.0).size_points(40.0, 20.0),
        ModStep::PaddingChange => Modifier::empty().padding(12.0).size_points(40.0, 20.0),
        ModStep::SizeInPlace => Modifier::empty().padding(12.0).size_points(68.0, 32.0),
        ModStep::FillChange => Modifier::empty()
            .padding(12.0)
            .fill_max_height_fraction(0.5),
        ModStep::OffsetChange => Modifier::empty().offset(7.0, 3.0).size_points(44.0, 22.0),
        ModStep::ParentDataWeight | ModStep::ParentDataBoxAlign | ModStep::TextTick => {
            Modifier::empty().weight(2.0).height(24.0)
        }
    };
    let row_b_mod = Modifier::empty().weight(1.0).height(20.0);
    let align = match step {
        ModStep::ParentDataBoxAlign | ModStep::TextTick => Alignment::BOTTOM_END,
        _ => Alignment::TOP_START,
    };
    let box_child_mod = Modifier::empty().size_points(20.0, 12.0).align(align);
    let text_value = match step {
        ModStep::TextTick => "tick-99999",
        _ => "tick-0",
    };
    Column(
        Modifier::empty().width(220.0),
        ColumnSpec::default(),
        move || {
            let row_a = row_a_mod.clone();
            let row_b = row_b_mod.clone();
            let box_child = box_child_mod.clone();
            Row(
                Modifier::empty()
                    .fill_max_width()
                    .height(60.0)
                    .content_description("row"),
                RowSpec::default(),
                move || {
                    Box(
                        row_a.clone().content_description("a"),
                        BoxSpec::default(),
                        || {},
                    );
                    Box(
                        row_b.clone().content_description("b"),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
            Box(
                Modifier::empty()
                    .size_points(100.0, 50.0)
                    .content_description("aligned-box"),
                BoxSpec::default(),
                move || {
                    Box(
                        box_child.clone().content_description("aligned-child"),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
            Text(
                text_value,
                Modifier::empty().content_description("ticker"),
                contract_style(),
            );
        },
    );
}

#[test]
fn direct_parts_invalidation_modifier_and_parent_data_changes() {
    let step_slot: Rc<Cell<Option<MutableState<ModStep>>>> = Rc::new(Cell::new(None));
    let slot_ui = Rc::clone(&step_slot);

    let mut comp = cranpose_ui::run_test_composition(move || {
        let step = rememberMutableStateOf(|| ModStep::Initial);
        slot_ui.set(Some(step));
        emit_mod_step(step.get());
    });
    let _f1 = layout_frame(&mut comp, VIEWPORT);
    let _f2 = layout_frame(&mut comp, VIEWPORT);

    let step = step_slot.take().expect("mod step state");
    for next in [
        ModStep::PaddingChange,
        ModStep::SizeInPlace,
        ModStep::FillChange,
        ModStep::OffsetChange,
        ModStep::ParentDataWeight,
        ModStep::ParentDataBoxAlign,
        ModStep::TextTick,
        ModStep::Initial,
    ] {
        step.set(next);
        let updated = layout_frame(&mut comp, VIEWPORT);
        let mut fresh_comp = cranpose_ui::run_test_composition(move || emit_mod_step(next));
        let fresh = layout_frame(&mut fresh_comp, VIEWPORT);
        for tag in ["row", "a", "b", "aligned-box", "aligned-child", "ticker"] {
            assert_eq!(
                rect_of(&updated, tag),
                rect_of(&fresh, tag),
                "{tag} mismatch after transitioning to {next:?}"
            );
        }
    }
}

fn emit_environment_scene(density_scale: f32, font_scale: f32, direction: LayoutDirection) {
    ProvideDensity(Density::new(density_scale, font_scale), move || {
        ProvideLayoutDirection(direction, || {
            Row(
                Modifier::empty()
                    .width(180.0)
                    .padding(2.3)
                    .content_description("env-row"),
                RowSpec::default(),
                || {
                    Box(
                        Modifier::empty()
                            .offset(5.0, 1.5)
                            .size_points(30.3, 18.7)
                            .content_description("env-first"),
                        BoxSpec::default(),
                        || {},
                    );
                    Text(
                        "scale",
                        Modifier::empty()
                            .padding(1.3)
                            .content_description("env-text"),
                        contract_style(),
                    );
                },
            );
        });
    });
}

#[test]
fn direct_parts_invalidation_density_and_layout_direction_changes() {
    let slot: Rc<Cell<Option<MutableState<(f32, f32, LayoutDirection)>>>> =
        Rc::new(Cell::new(None));
    let slot_ui = Rc::clone(&slot);

    let mut comp = cranpose_ui::run_test_composition(move || {
        let env = rememberMutableStateOf(|| (1.0f32, 1.0f32, LayoutDirection::Ltr));
        slot_ui.set(Some(env));
        let (density, font_scale, direction) = env.get();
        emit_environment_scene(density, font_scale, direction);
    });
    let _f1 = layout_frame(&mut comp, VIEWPORT);
    let _f2 = layout_frame(&mut comp, VIEWPORT);

    let env = slot.take().expect("env state");
    for &(density, font_scale, direction) in &[
        (2.0, 1.0, LayoutDirection::Ltr),
        (2.0, 1.5, LayoutDirection::Ltr),
        (2.0, 1.5, LayoutDirection::Rtl),
        (3.0, 1.25, LayoutDirection::Rtl),
        (1.0, 1.0, LayoutDirection::Ltr),
    ] {
        env.set((density, font_scale, direction));
        let updated = layout_frame(&mut comp, VIEWPORT);
        let mut fresh_comp = cranpose_ui::run_test_composition(move || {
            emit_environment_scene(density, font_scale, direction);
        });
        let fresh = layout_frame(&mut fresh_comp, VIEWPORT);
        for tag in ["env-row", "env-first", "env-text"] {
            assert_eq!(
                rect_of(&updated, tag),
                rect_of(&fresh, tag),
                "{tag} mismatch at density={density}, font_scale={font_scale}, dir={direction:?}"
            );
        }
    }
}

fn emit_intrinsic_footer(tall: f32, label: &'static str) {
    Row(
        Modifier::empty()
            .fill_max_width()
            .height_intrinsic(IntrinsicSize::Min)
            .content_description("footer"),
        RowSpec::default(),
        move || {
            Box(
                Modifier::empty()
                    .width(24.0)
                    .fill_max_height()
                    .content_description("divider"),
                BoxSpec::default(),
                || {},
            );
            Box(
                Modifier::empty()
                    .size_points(50.0, tall)
                    .content_description("tall"),
                BoxSpec::default(),
                || {},
            );
            Text(
                label,
                Modifier::empty()
                    .weight(1.0)
                    .content_description("footer-text"),
                contract_style(),
            );
        },
    );
}

#[test]
fn direct_parts_steady_held_and_intrinsic_measure_after_invalidation() {
    let slot: Rc<Cell<Option<MutableState<(f32, &'static str)>>>> = Rc::new(Cell::new(None));
    let slot_ui = Rc::clone(&slot);

    let mut comp = cranpose_ui::run_test_composition(move || {
        let state = rememberMutableStateOf(|| (28.0f32, "short"));
        slot_ui.set(Some(state));
        let (tall, label) = state.get();
        emit_intrinsic_footer(tall, label);
    });
    let _f1 = layout_frame(&mut comp, VIEWPORT);
    let _f2 = layout_frame(&mut comp, VIEWPORT);

    let state = slot.take().expect("footer state");
    for &(tall, label, viewport) in &[
        (28.0, "tick 1", VIEWPORT),
        (46.0, "tick 2", VIEWPORT),
        (46.0, "tick 2", Size::new(140.0, 180.0)),
        (16.0, "longer footer line wrapping", Size::new(110.0, 180.0)),
        (32.0, "restored", VIEWPORT),
    ] {
        state.set((tall, label));
        let updated = layout_frame(&mut comp, viewport);
        let mut fresh_comp =
            cranpose_ui::run_test_composition(move || emit_intrinsic_footer(tall, label));
        let fresh = layout_frame(&mut fresh_comp, viewport);
        for tag in ["footer", "divider", "tall", "footer-text"] {
            assert_eq!(
                rect_of(&updated, tag),
                rect_of(&fresh, tag),
                "{tag} mismatch at tall={tall}, label={label}, viewport={viewport:?}"
            );
        }
    }
}

fn intrinsic_modifier(kind: usize) -> Modifier {
    match kind {
        0 => Modifier::empty().width_intrinsic(IntrinsicSize::Min),
        1 => Modifier::empty().width_intrinsic(IntrinsicSize::Max),
        2 => Modifier::empty().height_intrinsic(IntrinsicSize::Min),
        _ => Modifier::empty().height_intrinsic(IntrinsicSize::Max),
    }
}

fn companion_modifier(kind: usize) -> Modifier {
    match kind {
        0 => Modifier::empty().fill_max_width(),
        1 => Modifier::empty().fill_max_height(),
        2 => Modifier::empty().fill_max_size(),
        3 => Modifier::empty().padding(6.0),
        4 => Modifier::empty().padding_symmetric(10.0, 4.0),
        5 => Modifier::empty().width(120.0),
        6 => Modifier::empty().height(64.0),
        _ => Modifier::empty().size_points(110.0, 72.0),
    }
}

fn emit_intrinsic_container(container_mod: Modifier) {
    Row(
        container_mod.content_description("container"),
        RowSpec::default(),
        || {
            Box(
                Modifier::empty()
                    .width(20.0)
                    .fill_max_height()
                    .content_description("bar"),
                BoxSpec::default(),
                || {},
            );
            Text(
                "one two three",
                Modifier::empty().padding(3.0).content_description("body"),
                contract_style(),
            );
        },
    );
}

#[test]
fn intrinsic_size_direct_chain_combinations_match_general_chain() {
    let mut cases: Vec<(String, Modifier)> = Vec::new();
    for intr in 0..4 {
        cases.push((format!("one({intr})"), intrinsic_modifier(intr)));
        for comp in 0..8 {
            cases.push((
                format!("comp-then-intr({comp},{intr})"),
                companion_modifier(comp).then(intrinsic_modifier(intr)),
            ));
            cases.push((
                format!("intr-then-comp({intr},{comp})"),
                intrinsic_modifier(intr).then(companion_modifier(comp)),
            ));
        }
        cases.push((
            format!("many-3({intr})"),
            Modifier::empty()
                .fill_max_width()
                .padding(5.0)
                .then(intrinsic_modifier(intr)),
        ));
        cases.push((
            format!("many-wrap({intr})"),
            Modifier::empty()
                .padding(5.0)
                .then(intrinsic_modifier(intr))
                .padding(4.0),
        ));
    }

    for (label, direct_mod) in cases {
        let control_mod = direct_mod
            .clone()
            .report_size(Rc::new(Cell::new(Size::default())));
        let mut direct_comp =
            cranpose_ui::run_test_composition(move || emit_intrinsic_container(direct_mod.clone()));
        let mut control_comp = cranpose_ui::run_test_composition(move || {
            emit_intrinsic_container(control_mod.clone());
        });
        let direct_tree = layout_frame(&mut direct_comp, VIEWPORT);
        let control_tree = layout_frame(&mut control_comp, VIEWPORT);
        for tag in ["container", "bar", "body"] {
            assert_eq!(
                rect_of(&direct_tree, tag),
                rect_of(&control_tree, tag),
                "{tag} geometry mismatch for {label}"
            );
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChainMode {
    Direct,
    General,
}

#[test]
fn nested_direct_intrinsic_queries_match_general_chain() {
    let emit = |mode: ChainMode| {
        let outer_mod = Modifier::empty()
            .fill_max_width()
            .height_intrinsic(IntrinsicSize::Min)
            .content_description("outer");
        let inner_base = Modifier::empty()
            .padding(6.0)
            .height_intrinsic(IntrinsicSize::Max);
        let inner_mod = match mode {
            ChainMode::Direct => inner_base,
            ChainMode::General => inner_base.report_size(Rc::new(Cell::new(Size::default()))),
        }
        .content_description("inner");
        Row(outer_mod, RowSpec::default(), move || {
            Box(
                Modifier::empty()
                    .width(12.0)
                    .fill_max_height()
                    .content_description("stripe"),
                BoxSpec::default(),
                || {},
            );
            Column(inner_mod.clone(), ColumnSpec::default(), || {
                Text(
                    "alpha beta",
                    Modifier::empty()
                        .padding_symmetric(4.0, 2.0)
                        .content_description("line-a"),
                    contract_style(),
                );
                Box(
                    Modifier::empty()
                        .size_points(40.0, 18.0)
                        .content_description("line-b"),
                    BoxSpec::default(),
                    || {},
                );
            });
        });
    };
    let mut direct_comp = cranpose_ui::run_test_composition(move || emit(ChainMode::Direct));
    let mut control_comp = cranpose_ui::run_test_composition(move || emit(ChainMode::General));
    let direct_tree = layout_frame(&mut direct_comp, VIEWPORT);
    let control_tree = layout_frame(&mut control_comp, VIEWPORT);
    for tag in ["outer", "stripe", "inner", "line-a", "line-b"] {
        assert_eq!(
            rect_of(&direct_tree, tag),
            rect_of(&control_tree, tag),
            "{tag} mismatch between nested direct and general intrinsic chains"
        );
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChildSet {
    All,
    OmitFirst,
}

#[derive(Clone, PartialEq)]
struct ReverseZPolicy {
    children: ChildSet,
}

impl MeasurePolicy for ReverseZPolicy {
    fn measure(
        &self,
        _scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
    ) -> MeasureResult {
        let mut placed = Vec::new();
        for (idx, child) in measurables.iter().enumerate() {
            if self.children == ChildSet::OmitFirst && idx == 0 {
                continue;
            }
            let p = child.measure(Constraints::loose(
                constraints.max_width,
                constraints.max_height,
            ));
            placed.push((idx, p.node_id()));
        }
        // Emit placements in reverse child order with non-zero z-index so
        // `ChildPlacements::of_sorted` acquires, sorts, and returns scratch.
        let mut placements = Vec::with_capacity(placed.len());
        for (idx, node_id) in placed.into_iter().rev() {
            placements.push(Placement::new(
                node_id,
                (idx as f32) * 30.0,
                (idx as f32) * 10.0,
                (idx as f32) + 1.0,
            ));
        }
        MeasureResult::new(Size::new(200.0, 100.0), placements)
    }

    fn min_intrinsic_width(&self, _measurables: Measurables<'_>, _height: f32) -> f32 {
        200.0
    }

    fn max_intrinsic_width(&self, _measurables: Measurables<'_>, _height: f32) -> f32 {
        200.0
    }

    fn min_intrinsic_height(&self, _measurables: Measurables<'_>, _width: f32) -> f32 {
        100.0
    }

    fn max_intrinsic_height(&self, _measurables: Measurables<'_>, _width: f32) -> f32 {
        100.0
    }
}

#[test]
fn out_of_order_and_z_indexed_placements_use_lazy_sorted_lookup() {
    let slot: Rc<Cell<Option<MutableState<ChildSet>>>> = Rc::new(Cell::new(None));
    let slot_ui = Rc::clone(&slot);

    let mut comp = cranpose_ui::run_test_composition(move || {
        let children = rememberMutableStateOf(|| ChildSet::All);
        slot_ui.set(Some(children));
        Layout(
            Modifier::empty().content_description("custom-z"),
            ReverseZPolicy {
                children: children.get(),
            },
            || {
                for idx in 0..4usize {
                    Box(
                        Modifier::empty()
                            .size_points(20.0, 15.0)
                            .content_description(format!("z-{idx}")),
                        BoxSpec::default(),
                        || {},
                    );
                }
            },
        );
    });

    let tree_all = layout_frame(&mut comp, VIEWPORT);
    for idx in 0..4usize {
        assert_eq!(
            rect_of(&tree_all, &format!("z-{idx}")),
            ((idx as f32) * 30.0, (idx as f32) * 10.0, 20.0, 15.0),
            "reverse-placed child z-{idx} rect mismatch"
        );
    }

    let children = slot.take().expect("children state");
    children.set(ChildSet::OmitFirst);
    let tree_omitted = layout_frame(&mut comp, VIEWPORT);
    assert_eq!(
        tagged(tree_omitted.root(), "custom-z").children.len(),
        3,
        "omitted first child must be unplaced"
    );
    for idx in 1..4usize {
        assert_eq!(
            rect_of(&tree_omitted, &format!("z-{idx}")),
            ((idx as f32) * 30.0, (idx as f32) * 10.0, 20.0, 15.0),
            "remaining reverse-placed child z-{idx} rect mismatch"
        );
    }
}
