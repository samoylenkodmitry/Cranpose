use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{Applier, Composition, MemoryApplier, NodeId, SlotId};
use cranpose_ui::{
    AppContext, Box, BoxSpec, Column, ColumnSpec, Layout, LayoutNode, MeasureResult, Modifier,
    ModifierNodeSlices, Placement, Rect, Size, SubcomposeLayout, SubcomposeMeasureScope,
    TestComposition, run_test_composition,
};
use cranpose_ui_layout::{Constraints, Measurables, MeasurePolicy, MeasureScope};

use crate::{
    directional_layout::tagged,
    layout_keep_and_subcompose_identity::{find_box, measure_tree, test_key},
    text_measured_layout_integration::layout_composition,
};

// 1a. Subcompose measure that removes an enclosing LayoutNode currently being measured.
#[test]
fn subcompose_measure_removing_enclosing_layout_node_does_not_panic() {
    let context = AppContext::new();
    let mut composition = Composition::new(MemoryApplier::new());
    let applier = composition.applier_handle();
    let enclosing_id = Rc::new(Cell::new(None::<NodeId>));
    let sub_id_cell = Rc::new(Cell::new(None::<NodeId>));
    let trigger = Rc::new(Cell::new(false));
    let removed = Rc::new(Cell::new(false));

    let enclosing_ref = Rc::clone(&enclosing_id);
    let sub_ref = Rc::clone(&sub_id_cell);
    let trigger_ref = Rc::clone(&trigger);
    let removed_ref = Rc::clone(&removed);
    let applier_for_measure = applier.clone();

    context
        .enter(|| {
            composition.render(test_key(), move || {
                let enclosing_ref = Rc::clone(&enclosing_ref);
                let sub_ref = Rc::clone(&sub_ref);
                let trigger_ref = Rc::clone(&trigger_ref);
                let removed_ref = Rc::clone(&removed_ref);
                let applier_for_measure = applier_for_measure.clone();
                Column(Modifier::empty(), ColumnSpec::default(), move || {
                    let enclosing_inner = Rc::clone(&enclosing_ref);
                    let sub_inner = Rc::clone(&sub_ref);
                    let trigger_inner = Rc::clone(&trigger_ref);
                    let removed_inner = Rc::clone(&removed_ref);
                    let applier_inner = applier_for_measure.clone();
                    let col_id = Column(Modifier::empty(), ColumnSpec::default(), move || {
                        let enclosing_m = Rc::clone(&enclosing_inner);
                        let trigger_m = Rc::clone(&trigger_inner);
                        let removed_m = Rc::clone(&removed_inner);
                        let applier_m = applier_inner.clone();
                        let sub_id =
                            SubcomposeLayout(Modifier::empty(), move |scope, constraints| {
                                let step = u32::from(trigger_m.get());
                                drop(scope.subcompose(SlotId::new(0), step, || {}));
                                if trigger_m.get()
                                    && !removed_m.get()
                                    && let Some(target) = enclosing_m.get()
                                {
                                    removed_m.set(true);
                                    applier_m
                                        .borrow()
                                        .remove(target)
                                        .expect("remove enclosing node");
                                }
                                let (w, h) = constraints.constrain(20.0, 20.0);
                                MeasureResult::new(Size::new(w, h), Vec::new())
                            });
                        sub_inner.set(Some(sub_id));
                    });
                    enclosing_ref.set(Some(col_id));
                });
            })
        })
        .expect("render 1");

    drop(measure_tree(
        &context,
        &mut composition,
        Size::new(200.0, 200.0),
    ));
    let target = enclosing_id.get().expect("enclosing column id");
    let sub_id = sub_id_cell.get().expect("subcompose id");
    trigger.set(true);
    {
        let mut applier_mut = applier.borrow();
        cranpose_core::bubble_measure_dirty(&mut *applier_mut as &mut dyn Applier, target);
        cranpose_core::bubble_measure_dirty(&mut *applier_mut as &mut dyn Applier, sub_id);
    }
    drop(measure_tree(
        &context,
        &mut composition,
        Size::new(200.0, 200.0),
    ));
    assert!(removed.get(), "policy must have removed enclosing node");
}

// 1b. Subcompose measure that removes the SubcomposeLayout node itself during
// its own measure pass.
#[test]
fn subcompose_measure_removing_self_does_not_panic_or_place_stale() {
    let context = AppContext::new();
    let mut composition = Composition::new(MemoryApplier::new());
    let applier = composition.applier_handle();
    let self_id = Rc::new(Cell::new(None::<NodeId>));
    let trigger = Rc::new(Cell::new(false));
    let removed = Rc::new(Cell::new(false));

    let self_ref = Rc::clone(&self_id);
    let trigger_ref = Rc::clone(&trigger);
    let removed_ref = Rc::clone(&removed);
    let applier_for_measure = applier.clone();

    context
        .enter(|| {
            composition.render(test_key(), move || {
                let self_ref = Rc::clone(&self_ref);
                let trigger_ref = Rc::clone(&trigger_ref);
                let removed_ref = Rc::clone(&removed_ref);
                let applier_for_measure = applier_for_measure.clone();
                Column(Modifier::empty(), ColumnSpec::default(), move || {
                    let self_m = Rc::clone(&self_ref);
                    let trigger_m = Rc::clone(&trigger_ref);
                    let removed_m = Rc::clone(&removed_ref);
                    let applier_m = applier_for_measure.clone();
                    let sub_id = SubcomposeLayout(Modifier::empty(), move |scope, constraints| {
                        let step = u32::from(trigger_m.get());
                        let children = scope.subcompose(SlotId::new(0), step, || {
                            Box(
                                Modifier::empty().size_points(30.0, 15.0),
                                BoxSpec::default(),
                                || {},
                            );
                        });
                        let placeables: Vec<_> = children
                            .into_iter()
                            .map(|child| scope.measure(child, constraints))
                            .collect();
                        if trigger_m.get()
                            && !removed_m.get()
                            && let Some(target) = self_m.get()
                        {
                            removed_m.set(true);
                            applier_m.borrow().remove(target).expect("remove self");
                        }
                        let placements: Vec<_> = placeables
                            .iter()
                            .map(|p| Placement::new(p.node_id(), 0.0, 0.0, 0.0))
                            .collect();
                        let (w, h) = constraints.constrain(30.0, 15.0);
                        MeasureResult::new(Size::new(w, h), placements)
                    });
                    self_ref.set(Some(sub_id));
                });
            })
        })
        .expect("render 1");

    drop(measure_tree(
        &context,
        &mut composition,
        Size::new(200.0, 200.0),
    ));
    let target = self_id.get().expect("subcompose id");
    trigger.set(true);
    {
        let mut applier_mut = applier.borrow();
        cranpose_core::bubble_measure_dirty(&mut *applier_mut as &mut dyn Applier, target);
    }
    drop(measure_tree(
        &context,
        &mut composition,
        Size::new(200.0, 200.0),
    ));
    assert!(removed.get(), "policy must have removed itself");
}

fn render_padded_screen(
    context: &Rc<AppContext>,
    composition: &mut Composition<MemoryApplier>,
    mode: u32,
    target_id: &Rc<Cell<Option<NodeId>>>,
) {
    let target_c = Rc::clone(target_id);
    context
        .enter(|| {
            composition.render(test_key(), move || {
                let target_inner = Rc::clone(&target_c);
                Column(Modifier::empty(), ColumnSpec::default(), move || {
                    if mode == 0 {
                        for i in 0..600u32 {
                            let id = Box(
                                Modifier::empty()
                                    .size_points(60.0, 40.0)
                                    .padding(12.0)
                                    .clip_to_bounds()
                                    .background(cranpose_ui::Color::RED),
                                BoxSpec::default(),
                                || {},
                            );
                            if i == 400 {
                                target_inner.set(Some(id));
                            }
                        }
                    } else if mode == 2 {
                        for _ in 0..600u32 {
                            Box(
                                Modifier::empty()
                                    .size_points(60.0, 40.0)
                                    .padding(2.0)
                                    .clip_to_bounds()
                                    .background(cranpose_ui::Color::BLUE),
                                BoxSpec::default(),
                                || {},
                            );
                        }
                    }
                });
            })
        })
        .expect("render");
}

// 3. Stale CoordinatorRect and modifier_slices_snapshot kept past chunk reclaim,
// then a new node at the same index with another inset.
#[test]
fn stale_modifier_slices_snapshot_past_chunk_reclaim_keeps_fallback_inset() {
    let context = AppContext::new();
    let mut composition = Composition::new(MemoryApplier::new());
    let target_id = Rc::new(Cell::new(None::<NodeId>));

    render_padded_screen(&context, &mut composition, 0, &target_id);
    drop(measure_tree(
        &context,
        &mut composition,
        Size::new(200.0, 30_000.0),
    ));
    let old_id = target_id.get().expect("node 400");
    let held_slices: Rc<ModifierNodeSlices> = composition
        .applier_mut()
        .with_node::<LayoutNode, _>(old_id, |node| {
            node.update_modifier_slices();
            node.modifier_slices_snapshot()
        })
        .expect("old layout node");

    let expected = Rect {
        x: 12.0,
        y: 12.0,
        width: 36.0,
        height: 16.0,
    };
    assert_eq!(
        held_slices.layer_bounds(Size::new(60.0, 40.0)),
        expected,
        "initial layer bounds must match padding 12"
    );
    let draw_rect = |slices: &ModifierNodeSlices| match slices.draw_commands().first() {
        Some(cranpose_ui::DrawCommand::Background(bg)) => bg.shape_in(Size::new(60.0, 40.0)).0,
        _ => panic!("expected background draw command"),
    };
    assert_eq!(
        draw_rect(&held_slices),
        expected,
        "initial background draw rect must match padding 12"
    );

    render_padded_screen(&context, &mut composition, 1, &target_id);
    drop(measure_tree(
        &context,
        &mut composition,
        Size::new(200.0, 30_000.0),
    ));

    render_padded_screen(&context, &mut composition, 2, &target_id);
    drop(measure_tree(
        &context,
        &mut composition,
        Size::new(200.0, 30_000.0),
    ));

    assert_eq!(
        held_slices.layer_bounds(Size::new(60.0, 40.0)),
        expected,
        "retained snapshot must use fallback inset (12.0), never the new node's (2.0)"
    );
    assert_eq!(
        draw_rect(&held_slices),
        expected,
        "retained BackgroundDraw must use fallback inset (12.0), never the new node's (2.0)"
    );
}

// 4. Two compositions on one thread; drop one, the other still lays out.
#[test]
fn two_compositions_on_one_thread_drop_one_other_still_lays_out() {
    let width_b = Rc::new(Cell::new(50.0f32));
    let mut comp_a = Some(run_test_composition(|| {
        Column(Modifier::empty(), ColumnSpec::default(), || {
            for _ in 0..40 {
                Box(
                    Modifier::empty().size_points(20.0, 10.0),
                    BoxSpec::default(),
                    || {},
                );
            }
        });
    }));
    let width_b_c = Rc::clone(&width_b);
    let mut comp_b = run_test_composition(move || {
        let w = width_b_c.get();
        Box(
            Modifier::empty()
                .size_points(w, 30.0)
                .content_description("b"),
            BoxSpec::default(),
            || {},
        );
    });

    drop(layout_composition(
        comp_a.as_mut().expect("composition A"),
        Size::new(200.0, 200.0),
    ));
    let b1 = layout_composition(&mut comp_b, Size::new(200.0, 200.0));
    assert_eq!(
        tagged(b1.root(), "b").rect.size(),
        Size::new(50.0, 30.0),
        "composition B lays out before A drops"
    );

    drop(comp_a.take());

    let b2 = layout_composition(&mut comp_b, Size::new(300.0, 300.0));
    assert_eq!(
        tagged(b2.root(), "b").rect.size(),
        Size::new(50.0, 30.0),
        "composition B still lays out after A drops"
    );
}

// 5. Thread exits with live nodes while another thread composes.
#[test]
fn thread_exits_with_live_nodes_while_another_thread_composes() {
    let handle = std::thread::spawn(|| {
        let mut comp = run_test_composition(|| {
            Column(Modifier::empty(), ColumnSpec::default(), || {
                for _ in 0..300 {
                    Box(
                        Modifier::empty()
                            .size_points(10.0, 10.0)
                            .padding(1.0)
                            .background(cranpose_ui::Color::WHITE),
                        BoxSpec::default(),
                        || {},
                    );
                }
            });
        });
        drop(layout_composition(&mut comp, Size::new(200.0, 500.0)));
        thread_local! {
            static LIVE_AT_EXIT: RefCell<Option<TestComposition>> = const { RefCell::new(None) };
        }
        LIVE_AT_EXIT.with(|slot| *slot.borrow_mut() = Some(comp));
    });

    let mut other = run_test_composition(|| {
        Column(Modifier::empty(), ColumnSpec::default(), || {
            for _ in 0..64 {
                Box(
                    Modifier::empty()
                        .size_points(16.0, 12.0)
                        .content_description("item"),
                    BoxSpec::default(),
                    || {},
                );
            }
        });
    });
    let layout = layout_composition(&mut other, Size::new(200.0, 1000.0));
    assert_eq!(
        layout.root().rect.size(),
        Size::new(16.0, 64.0 * 12.0),
        "other thread layout before exit"
    );
    handle.join().expect("exiting thread must not panic");
    let layout2 = layout_composition(&mut other, Size::new(200.0, 1000.0));
    assert_eq!(
        layout2.root().rect.size(),
        Size::new(16.0, 64.0 * 12.0),
        "other thread layout after exit"
    );
}

#[derive(Default)]
struct SwapState {
    parent_id: Cell<Option<NodeId>>,
    first_id: Cell<Option<NodeId>>,
    third_id: Cell<Option<NodeId>>,
    trigger_id: Cell<Option<NodeId>>,
    swap_now: Cell<bool>,
    swapped: Cell<bool>,
}

impl SwapState {
    fn swap_first_child(&self, applier: &cranpose_core::ApplierHandle<MemoryApplier>) {
        if !self.swap_now.get() || self.swapped.get() {
            return;
        }
        self.swapped.set(true);
        let p = self.parent_id.get().expect("parent");
        let a = self.first_id.get().expect("first");
        let mut applier = applier.borrow();
        assert!(
            applier.get_mut(p).expect("p").remove_child(a),
            "A must be removed from P"
        );
        applier.remove(a).expect("remove A");
        let replacement = LayoutNode::new(
            Modifier::empty().size_points(40.0, 80.0),
            Rc::new(cranpose_ui::layout::policies::EmptyMeasurePolicy),
        );
        let b = applier.create(Box::new(replacement));
        assert!(
            applier.get_mut(p).expect("p").insert_child(b),
            "B must be inserted into P"
        );
        let p_node = applier.get_mut(p).expect("p");
        let last = p_node.owned_child_index(b).unwrap_or(0);
        p_node.move_child(last, 0);
        applier.get_mut(b).expect("b").on_attached_to_parent(p);
        self.first_id.set(Some(b));
    }
}

// 6. Node removed during a pass and another refilled under the same parent
// with other dimensions: later sibling and next kept pass have right places.
#[test]
fn node_removed_and_refilled_under_same_parent_gives_right_places() {
    let context = AppContext::new();
    let mut composition = Composition::new(MemoryApplier::new());
    let applier = composition.applier_handle();
    let state = Rc::new(SwapState::default());

    let state_render = Rc::clone(&state);
    let applier_render = applier.clone();
    context
        .enter(|| {
            composition.render(test_key(), move || {
                let state = Rc::clone(&state_render);
                let state_inner = Rc::clone(&state_render);
                let applier_inner = applier_render.clone();
                let p = Column(Modifier::empty(), ColumnSpec::default(), move || {
                    let a = Box(
                        Modifier::empty().size_points(40.0, 20.0),
                        BoxSpec::default(),
                        || {},
                    );
                    state_inner.first_id.set(Some(a));

                    let state_m = Rc::clone(&state_inner);
                    let applier_m = applier_inner.clone();
                    let trig = SubcomposeLayout(Modifier::empty(), move |scope, constraints| {
                        let step = u32::from(state_m.swap_now.get());
                        drop(scope.subcompose(SlotId::new(0), step, || {}));
                        state_m.swap_first_child(&applier_m);
                        let (w, h) = constraints.constrain(40.0, 10.0);
                        MeasureResult::new(Size::new(w, h), Vec::new())
                    });
                    state_inner.trigger_id.set(Some(trig));

                    let c = Box(
                        Modifier::empty().size_points(30.0, 15.0),
                        BoxSpec::default(),
                        || {},
                    );
                    state_inner.third_id.set(Some(c));
                });
                state.parent_id.set(Some(p));
            })
        })
        .expect("render");

    let tree1 = measure_tree(&context, &mut composition, Size::new(200.0, 300.0));
    let c = state.third_id.get().expect("third");
    assert_eq!(
        find_box(tree1.root(), c).expect("c1").rect.y,
        30.0,
        "C initially sits below A(20) + trigger(10)"
    );

    state.swap_now.set(true);
    let trig = state.trigger_id.get().expect("trigger");
    {
        let mut applier_mut = applier.borrow();
        cranpose_core::bubble_measure_dirty(&mut *applier_mut as &mut dyn Applier, trig);
    }
    let tree2 = measure_tree(&context, &mut composition, Size::new(200.0, 300.0));
    assert!(state.swapped.get(), "A must have been swapped for B");
    assert_eq!(
        find_box(tree2.root(), c).expect("c2").rect.y,
        90.0,
        "C must sit below replacement B(80) + trigger(10)"
    );

    {
        let mut applier_mut = applier.borrow();
        cranpose_core::bubble_measure_dirty(&mut *applier_mut as &mut dyn Applier, trig);
    }
    let tree3 = measure_tree(&context, &mut composition, Size::new(200.0, 300.0));
    assert_eq!(
        find_box(tree3.root(), c).expect("c3").rect.y,
        90.0,
        "next kept pass must preserve C at y=90"
    );
}

// 7. Movable-content move and intrinsics query in the same pass as a removal.
#[derive(Clone)]
struct IntrinsicQueryPolicy {
    on_intrinsic: Rc<dyn Fn()>,
}

impl PartialEq for IntrinsicQueryPolicy {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.on_intrinsic, &other.on_intrinsic)
    }
}

impl MeasurePolicy for IntrinsicQueryPolicy {
    fn measure(
        &self,
        _scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
    ) -> MeasureResult {
        if !measurables.is_empty() {
            let intrinsic_h = measurables
                .at(0)
                .min_intrinsic_height(constraints.max_width);
            assert!(intrinsic_h >= 0.0, "intrinsic height must be non-negative");
        }
        (self.on_intrinsic)();
        let mut y = 0.0f32;
        let mut placements = Vec::new();
        for i in 0..measurables.len() {
            let p = measurables.at(i).measure(constraints);
            placements.push(Placement::new(p.node_id(), 0.0, y, 0.0));
            y += p.height();
        }
        MeasureResult::new(Size::new(constraints.max_width.min(100.0), y), placements)
    }

    fn min_intrinsic_width(&self, measurables: Measurables<'_>, height: f32) -> f32 {
        (0..measurables.len())
            .map(|i| measurables.at(i).min_intrinsic_width(height))
            .fold(0.0, f32::max)
    }

    fn max_intrinsic_width(&self, measurables: Measurables<'_>, height: f32) -> f32 {
        (0..measurables.len())
            .map(|i| measurables.at(i).max_intrinsic_width(height))
            .fold(0.0, f32::max)
    }

    fn min_intrinsic_height(&self, measurables: Measurables<'_>, width: f32) -> f32 {
        (0..measurables.len())
            .map(|i| measurables.at(i).min_intrinsic_height(width))
            .sum()
    }

    fn max_intrinsic_height(&self, measurables: Measurables<'_>, width: f32) -> f32 {
        (0..measurables.len())
            .map(|i| measurables.at(i).max_intrinsic_height(width))
            .sum()
    }
}

#[test]
fn movable_content_move_and_intrinsics_in_same_pass_as_removal() {
    let context = AppContext::new();
    let mut composition = Composition::new(MemoryApplier::new());
    let applier = composition.applier_handle();
    let victim_id = Rc::new(Cell::new(None::<NodeId>));
    let remove_in_intrinsic = Rc::new(Cell::new(false));
    let removed = Rc::new(Cell::new(false));
    let side_flag = Rc::new(Cell::new(false));

    let render_pass = |composition: &mut Composition<MemoryApplier>| {
        let victim_ref = Rc::clone(&victim_id);
        let remove_ref = Rc::clone(&remove_in_intrinsic);
        let removed_ref = Rc::clone(&removed);
        let side_ref = Rc::clone(&side_flag);
        let applier_for_policy = applier.clone();
        context
            .enter(|| {
                composition.render(test_key(), move || {
                    let movable_box = cranpose_core::movableContentOf("movable_box", || {
                        Box(
                            Modifier::empty()
                                .size_points(25.0, 25.0)
                                .content_description("movable"),
                            BoxSpec::default(),
                            || {},
                        );
                    });
                    let victim_c = Rc::clone(&victim_ref);
                    let remove_c = Rc::clone(&remove_ref);
                    let removed_c = Rc::clone(&removed_ref);
                    let applier_c = applier_for_policy.clone();
                    let policy = IntrinsicQueryPolicy {
                        on_intrinsic: Rc::new(move || {
                            if remove_c.get()
                                && !removed_c.get()
                                && let Some(v) = victim_c.get()
                            {
                                removed_c.set(true);
                                applier_c.borrow().remove(v).expect("remove victim");
                            }
                        }),
                    };
                    let victim_set = Rc::clone(&victim_ref);
                    let on_right = side_ref.get();
                    Column(Modifier::empty(), ColumnSpec::default(), move || {
                        let v = Box(
                            Modifier::empty().size_points(10.0, 10.0),
                            BoxSpec::default(),
                            || {},
                        );
                        victim_set.set(Some(v));
                        let m1 = movable_box.clone();
                        Layout(Modifier::empty(), policy.clone(), move || {
                            if !on_right {
                                m1.show();
                            }
                            Box(
                                Modifier::empty().size_points(30.0, 15.0),
                                BoxSpec::default(),
                                || {},
                            );
                        });
                        let m2 = movable_box.clone();
                        Column(Modifier::empty(), ColumnSpec::default(), move || {
                            if on_right {
                                m2.show();
                            }
                        });
                    });
                })
            })
            .expect("render");
    };

    render_pass(&mut composition);
    let tree1 = measure_tree(&context, &mut composition, Size::new(200.0, 200.0));
    assert_eq!(
        tagged(tree1.root(), "movable").rect.size(),
        Size::new(25.0, 25.0),
        "movable box initially measures 25x25"
    );

    remove_in_intrinsic.set(true);
    side_flag.set(true);
    render_pass(&mut composition);
    let tree2 = measure_tree(&context, &mut composition, Size::new(200.0, 200.0));
    assert!(removed.get(), "victim must be removed during pass");
    assert_eq!(
        tagged(tree2.root(), "movable").rect.size(),
        Size::new(25.0, 25.0),
        "movable box keeps 25x25 after move and concurrent removal"
    );
}

// 8. Dropping a custom MeasurePolicy that allocates and drops another
// LayoutNode must not re-borrow `PartsSlab`.
#[test]
fn custom_measure_policy_drop_mutating_nodes_does_not_reborrow_slab() {
    struct DropMutatingPolicy {
        dropped: Rc<Cell<bool>>,
    }

    impl Drop for DropMutatingPolicy {
        fn drop(&mut self) {
            self.dropped.set(true);
            let nested = LayoutNode::new(
                Modifier::empty().size_points(12.0, 12.0),
                Rc::new(cranpose_ui::layout::policies::EmptyMeasurePolicy),
            );
            drop(nested);
        }
    }

    impl MeasurePolicy for DropMutatingPolicy {
        fn measure(
            &self,
            _scope: &dyn MeasureScope,
            _measurables: Measurables<'_>,
            constraints: Constraints,
        ) -> MeasureResult {
            let (w, h) = constraints.constrain(10.0, 10.0);
            MeasureResult::new(Size::new(w, h), Vec::new())
        }
        fn min_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
            10.0
        }
        fn max_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
            10.0
        }
        fn min_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
            10.0
        }
        fn max_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
            10.0
        }
    }

    let dropped_replace = Rc::new(Cell::new(false));
    let mut node = LayoutNode::new(
        Modifier::empty(),
        Rc::new(DropMutatingPolicy {
            dropped: Rc::clone(&dropped_replace),
        }),
    );
    node.set_measure_policy(Rc::new(cranpose_ui::layout::policies::EmptyMeasurePolicy));
    assert!(
        dropped_replace.get(),
        "replacing measure policy drops previous policy cleanly outside slab borrow"
    );

    let dropped_retire = Rc::new(Cell::new(false));
    let retiring = LayoutNode::new(
        Modifier::empty(),
        Rc::new(DropMutatingPolicy {
            dropped: Rc::clone(&dropped_retire),
        }),
    );
    drop(retiring);
    assert!(
        dropped_retire.get(),
        "dropping LayoutNode drops custom policy cleanly outside slab borrow"
    );
}

// 9. Panic unwind inside a MeasurePolicy exits `LayoutReadGuard` cleanly so
// subsequent layouts and slot reclamation work normally.
#[test]
fn panic_during_measure_restores_layout_read_guard_and_reclaims_parts() {
    #[derive(Clone, PartialEq)]
    struct PanickingPolicy {
        should_panic: Rc<Cell<bool>>,
    }

    impl MeasurePolicy for PanickingPolicy {
        fn measure(
            &self,
            _scope: &dyn MeasureScope,
            _measurables: Measurables<'_>,
            constraints: Constraints,
        ) -> MeasureResult {
            assert!(
                !self.should_panic.get(),
                "intentional test panic during measure"
            );
            let (w, h) = constraints.constrain(24.0, 16.0);
            MeasureResult::new(Size::new(w, h), Vec::new())
        }
        fn min_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
            24.0
        }
        fn max_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
            24.0
        }
        fn min_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
            16.0
        }
        fn max_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
            16.0
        }
    }

    let should_panic = Rc::new(Cell::new(true));
    let policy = PanickingPolicy {
        should_panic: Rc::clone(&should_panic),
    };
    let mut comp = run_test_composition(move || {
        Layout(Modifier::empty(), policy.clone(), || {
            Box(
                Modifier::empty().size_points(10.0, 10.0),
                BoxSpec::default(),
                || {},
            );
        });
    });

    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        drop(layout_composition(&mut comp, Size::new(100.0, 100.0)));
    }));
    assert!(unwound.is_err(), "first layout must panic");

    should_panic.set(false);
    let tree = layout_composition(&mut comp, Size::new(100.0, 100.0));
    assert_eq!(
        tree.root().rect.size(),
        Size::new(24.0, 16.0),
        "layout recovers cleanly after unwind"
    );
}
