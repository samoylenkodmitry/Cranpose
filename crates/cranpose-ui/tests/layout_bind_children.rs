use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, remember, rememberMovableContentOf, with_key};
use cranpose_ui::{
    Box, BoxSpec, Column, ColumnSpec, Constraints, Layout, Measurables, MeasurePolicy,
    MeasureResult, MeasureScope, Modifier, Placement, Row, RowSpec, Size, TestComposition,
};

use crate::text_measured_layout_integration::layout_composition;

const ROW_WIDTH: f32 = 1200.0;
const ROW_HEIGHT: f32 = 100.0;

#[derive(Clone, Copy, PartialEq)]
struct ChildSpec {
    key: u64,
    weight: f32,
    height: f32,
}

fn assert_row_matches(composition: &mut TestComposition, expected: &[ChildSpec], label: &str) {
    while composition.process_invalid_scopes().expect("recompose") {}
    let layout = layout_composition(composition, Size::new(ROW_WIDTH, ROW_HEIGHT));
    let row = layout.root();
    assert_eq!(
        row.children.len(),
        expected.len(),
        "{label}: child count mismatch"
    );
    let total_weight: f32 = expected.iter().map(|spec| spec.weight).sum();
    let mut cursor_x = 0.0f32;
    for (index, (child, spec)) in row.children.iter().zip(expected.iter()).enumerate() {
        let expected_width = ROW_WIDTH * (spec.weight / total_weight);
        assert!(
            (child.rect.height - spec.height).abs() < 0.01,
            "{label}: child {index} (key {}) height {}, expected {}",
            spec.key,
            child.rect.height,
            spec.height,
        );
        assert!(
            (child.rect.width - expected_width).abs() < 0.05,
            "{label}: child {index} (key {}) width {}, expected {expected_width} (weight {})",
            spec.key,
            child.rect.width,
            spec.weight,
        );
        assert!(
            (child.rect.x - cursor_x).abs() < 0.05,
            "{label}: child {index} (key {}) x {}, expected {cursor_x}",
            spec.key,
            child.rect.x,
        );
        assert!(
            child.rect.y.abs() < 0.01,
            "{label}: child {index} (key {}) y {}, expected 0.0",
            spec.key,
            child.rect.y,
        );
        cursor_x += expected_width;
    }
}

#[test]
fn replace_all_reverse_and_replace_half_preserve_order_parent_data_and_placement() {
    let initial: Vec<ChildSpec> = [1.0, 2.0, 3.0, 4.0, 2.0, 3.0, 1.0, 4.0]
        .into_iter()
        .enumerate()
        .map(|(i, weight)| ChildSpec {
            key: i as u64,
            weight,
            height: 10.0 + i as f32,
        })
        .collect();
    let state_slot: Rc<Cell<Option<MutableState<Vec<ChildSpec>>>>> = Rc::default();
    let state_handle = Rc::clone(&state_slot);
    let seed = initial.clone();

    let mut composition = cranpose_ui::run_test_composition(move || {
        let seed = seed.clone();
        let items = remember(move || cranpose_core::mutableStateOf(seed)).with(|s| *s);
        state_handle.set(Some(items));
        let current = items.value();
        Row(
            Modifier::empty().width(ROW_WIDTH).height(ROW_HEIGHT),
            RowSpec::default(),
            move || {
                for spec in &current {
                    let spec = *spec;
                    with_key(&spec.key, || {
                        Box(
                            Modifier::empty().weight(spec.weight).height(spec.height),
                            BoxSpec::default(),
                            || {},
                        );
                    });
                }
            },
        );
    });

    assert_row_matches(&mut composition, &initial, "initial");
    let items = state_slot.get().expect("items state");

    let replaced_all: Vec<ChildSpec> = [4.0, 1.0, 3.0, 2.0, 4.0, 2.0, 3.0, 1.0]
        .into_iter()
        .enumerate()
        .map(|(i, weight)| ChildSpec {
            key: 100 + i as u64,
            weight,
            height: 20.0 + i as f32,
        })
        .collect();
    items.set(replaced_all.clone());
    assert_row_matches(&mut composition, &replaced_all, "replace all (8)");

    let replaced_large: Vec<ChildSpec> = (0..32)
        .map(|i| ChildSpec {
            key: 1000 + i as u64,
            weight: [1.0, 2.0, 3.0, 4.0][i % 4],
            height: 12.0 + (i % 20) as f32,
        })
        .collect();
    items.set(replaced_large.clone());
    assert_row_matches(&mut composition, &replaced_large, "replace all (32)");

    let replaced_large_2: Vec<ChildSpec> = (0..32)
        .map(|i| ChildSpec {
            key: 2000 + i as u64,
            weight: [4.0, 3.0, 2.0, 1.0][i % 4],
            height: 30.0 + (i % 15) as f32,
        })
        .collect();
    items.set(replaced_large_2.clone());
    assert_row_matches(
        &mut composition,
        &replaced_large_2,
        "replace all (32 -> 32)",
    );

    items.set(replaced_all.clone());
    assert_row_matches(&mut composition, &replaced_all, "restore 8");

    let mut reversed: Vec<ChildSpec> = replaced_all.iter().copied().rev().collect();
    for (idx, spec) in reversed.iter_mut().enumerate() {
        if idx % 2 == 0 {
            spec.weight += 1.0;
        }
    }
    items.set(reversed.clone());
    assert_row_matches(&mut composition, &reversed, "reverse all");

    let mut leading_half_replaced = Vec::with_capacity(8);
    for (i, weight) in [3.0, 2.0, 4.0, 3.0].into_iter().enumerate() {
        leading_half_replaced.push(ChildSpec {
            key: 200 + i as u64,
            weight,
            height: 40.0 + i as f32,
        });
    }
    leading_half_replaced.extend_from_slice(&reversed[4..]);
    items.set(leading_half_replaced.clone());
    assert_row_matches(
        &mut composition,
        &leading_half_replaced,
        "replace leading half",
    );

    let mut trailing_half_replaced = leading_half_replaced[..4].to_vec();
    for (i, weight) in [1.0, 4.0, 2.0, 1.0].into_iter().enumerate() {
        trailing_half_replaced.push(ChildSpec {
            key: 300 + i as u64,
            weight,
            height: 50.0 + i as f32,
        });
    }
    items.set(trailing_half_replaced.clone());
    assert_row_matches(
        &mut composition,
        &trailing_half_replaced,
        "replace trailing half",
    );

    let prepended = vec![
        ChildSpec {
            key: 500,
            weight: 3.0,
            height: 60.0,
        },
        ChildSpec {
            key: 501,
            weight: 2.0,
            height: 61.0,
        },
        trailing_half_replaced[0],
        trailing_half_replaced[2],
    ];
    items.set(prepended.clone());
    assert_row_matches(&mut composition, &prepended, "prepend new ahead of kept");
}

#[test]
fn movable_child_returning_to_same_parent_preserves_order_parent_data_and_placement() {
    // Phase 0: P has [A(w=1,h=10), M(w=3,h=25)], Q has [Q0(w=1,h=15)]
    // Phase 1: M moves to Q while P keeps A; Q lays out (rebinds M to Q)
    // Phase 2: M returns to P ahead of new B(w=1,h=30) while A leaves P
    let phase_slot: Rc<Cell<Option<MutableState<u8>>>> = Rc::default();
    let phase_handle = Rc::clone(&phase_slot);

    let mut composition = cranpose_ui::run_test_composition(move || {
        let phase = remember(|| cranpose_core::mutableStateOf(0u8)).with(|s| *s);
        phase_handle.set(Some(phase));
        let movable = rememberMovableContentOf(|| {
            Box(
                Modifier::empty().weight(3.0).height(25.0),
                BoxSpec::default(),
                || {},
            );
        });
        let current = phase.value();
        Column(
            Modifier::empty().width(400.0),
            ColumnSpec::default(),
            move || {
                let p_movable = movable.clone();
                Row(
                    Modifier::empty().width(400.0).height(50.0),
                    RowSpec::default(),
                    move || match current {
                        0 => {
                            with_key(&"a", || {
                                Box(
                                    Modifier::empty().weight(1.0).height(10.0),
                                    BoxSpec::default(),
                                    || {},
                                );
                            });
                            p_movable.show();
                        }
                        1 => {
                            with_key(&"a", || {
                                Box(
                                    Modifier::empty().weight(1.0).height(10.0),
                                    BoxSpec::default(),
                                    || {},
                                );
                            });
                        }
                        _ => {
                            p_movable.show();
                            with_key(&"b", || {
                                Box(
                                    Modifier::empty().weight(1.0).height(30.0),
                                    BoxSpec::default(),
                                    || {},
                                );
                            });
                        }
                    },
                );
                let q_movable = movable.clone();
                Row(
                    Modifier::empty().width(400.0).height(50.0),
                    RowSpec::default(),
                    move || {
                        with_key(&"q0", || {
                            Box(
                                Modifier::empty().weight(1.0).height(15.0),
                                BoxSpec::default(),
                                || {},
                            );
                        });
                        if current == 1 {
                            q_movable.show();
                        }
                    },
                );
            },
        );
    });

    let layout0 = layout_composition(&mut composition, Size::new(400.0, 200.0));
    let p0 = &layout0.root().children[0];
    assert_eq!(p0.children.len(), 2);
    assert_eq!(p0.children[0].rect.width, 100.0);
    assert_eq!(p0.children[1].rect.width, 300.0);
    assert_eq!(p0.children[1].rect.x, 100.0);

    let phase = phase_slot.get().expect("phase state");
    phase.set(1);
    while composition.process_invalid_scopes().expect("recompose") {}
    let layout1 = layout_composition(&mut composition, Size::new(400.0, 200.0));
    let q1 = &layout1.root().children[1];
    assert_eq!(q1.children.len(), 2);
    assert_eq!(q1.children[0].rect.width, 100.0);
    assert_eq!(q1.children[1].rect.width, 300.0);

    phase.set(2);
    while composition.process_invalid_scopes().expect("recompose") {}
    let layout2 = layout_composition(&mut composition, Size::new(400.0, 200.0));
    let p2 = &layout2.root().children[0];
    assert_eq!(p2.children.len(), 2);
    assert_eq!(p2.children[0].rect.height, 25.0);
    assert_eq!(p2.children[0].rect.width, 300.0);
    assert_eq!(p2.children[0].rect.x, 0.0);
    assert_eq!(p2.children[1].rect.height, 30.0);
    assert_eq!(p2.children[1].rect.width, 100.0);
    assert_eq!(p2.children[1].rect.x, 300.0);
}

#[test]
fn replacing_many_z_indexed_children_clears_z_index_usage() {
    #[derive(Clone, PartialEq)]
    struct UniformZPolicy(f32);

    impl MeasurePolicy for UniformZPolicy {
        fn measure(
            &self,
            _scope: &dyn MeasureScope,
            measurables: Measurables<'_>,
            constraints: Constraints,
        ) -> MeasureResult {
            let mut placements = Vec::with_capacity(measurables.len());
            for (index, measurable) in measurables.iter().enumerate() {
                let placeable = measurable.measure(constraints);
                placements.push(Placement::new(
                    placeable.node_id(),
                    index as f32,
                    0.0,
                    self.0,
                ));
            }
            MeasureResult::new(Size::new(300.0, 20.0), placements)
        }

        fn min_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
            300.0
        }

        fn max_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
            300.0
        }

        fn min_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
            20.0
        }

        fn max_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
            20.0
        }
    }

    const COUNT: usize = 300;
    let phase_slot: Rc<Cell<Option<MutableState<usize>>>> = Rc::default();
    let phase_handle = Rc::clone(&phase_slot);

    let mut composition = cranpose_ui::run_test_composition(move || {
        let phase = remember(|| cranpose_core::mutableStateOf(0usize)).with(|s| *s);
        phase_handle.set(Some(phase));
        let epoch = phase.value();
        let z = if epoch == 0 { 2.0 } else { 0.0 };
        Layout(Modifier::empty(), UniformZPolicy(z), move || {
            let base = epoch * COUNT;
            for index in 0..COUNT {
                with_key(&(base + index), || {
                    Box(
                        Modifier::empty()
                            .weight((index % 4 + 1) as f32)
                            .size_points(1.0, 10.0),
                        BoxSpec::default(),
                        || {},
                    );
                });
            }
        });
    });

    assert!(!cranpose_ui::z_index_in_use());
    let layout0 = layout_composition(&mut composition, Size::new(300.0, 20.0));
    assert_eq!(layout0.root().children.len(), COUNT);
    assert!(cranpose_ui::z_index_in_use());

    let phase = phase_slot.get().expect("phase state");
    phase.set(1);
    while composition.process_invalid_scopes().expect("recompose") {}
    let layout1 = layout_composition(&mut composition, Size::new(300.0, 20.0));
    assert_eq!(layout1.root().children.len(), COUNT);
    assert!(
        !cranpose_ui::z_index_in_use(),
        "replacing all z-indexed children with z=0 children must release their z-index counts"
    );
}
