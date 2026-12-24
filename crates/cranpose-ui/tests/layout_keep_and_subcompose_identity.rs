use std::{cell::Cell, rc::Rc};

use cranpose_core::{Applier, Composition, Key, MemoryApplier, NodeId, SlotId, location_key};
use cranpose_ui::{
    AppContext, Box, BoxSpec, Column, ColumnSpec, LayoutEngine, MeasureResult, Modifier, Placement,
    Row, RowSpec, Size, SubcomposeLayout, SubcomposeMeasureScope,
};

pub(crate) fn test_key() -> Key {
    location_key(file!(), line!(), column!())
}

pub(crate) fn measure_tree(
    context: &Rc<AppContext>,
    composition: &mut Composition<MemoryApplier>,
    size: Size,
) -> cranpose_ui::LayoutTree {
    let root = composition.root().expect("composed root");
    let handle = composition.runtime_handle();
    context.enter(|| {
        let applier = composition.applier_handle();
        applier.borrow().set_runtime_handle(handle);
        let result = applier.compute_layout(root, size);
        applier.borrow().clear_runtime_handle();
        result.expect("layout succeeds")
    })
}

pub(crate) fn find_box(
    root: &cranpose_ui::LayoutBox,
    id: NodeId,
) -> Option<&cranpose_ui::LayoutBox> {
    if root.node_id == id {
        return Some(root);
    }
    for child in &root.children {
        if let Some(found) = find_box(child, id) {
            return Some(found);
        }
    }
    None
}

// A sibling removed after subcompose measurement and replaced by a new node
// reusing its preferred NodeId must not inherit the prior node's recorded
// measurement during placement.
#[test]
fn subcompose_measure_removing_measured_sibling_and_refilling_same_id() {
    let context = AppContext::new();
    let mut composition = Composition::new(MemoryApplier::new());
    let same_id_reused = Rc::new(Cell::new(false));
    let b_id = Rc::new(Cell::new(None::<NodeId>));

    let same_id_ref = Rc::clone(&same_id_reused);
    let b_id_ref = Rc::clone(&b_id);

    context
        .enter(|| {
            composition.render(test_key(), move || {
                let same_id_ref = Rc::clone(&same_id_ref);
                let b_id_ref = Rc::clone(&b_id_ref);
                SubcomposeLayout(Modifier::empty(), move |scope, constraints| {
                    let first = scope.subcompose(SlotId::new(0), 1u32, || {
                        Box(
                            Modifier::empty().size_points(40.0, 20.0),
                            BoxSpec::default(),
                            || {},
                        );
                    });
                    let measured_a = scope.measure(first[0], constraints);
                    let id_a = measured_a.node_id();

                    drop(scope.subcompose(SlotId::new(0), 2u32, || {}));

                    let second = scope.subcompose(SlotId::new(1), 1u32, || {
                        Box(
                            Modifier::empty().size_points(80.0, 50.0),
                            BoxSpec::default(),
                            || {},
                        );
                    });
                    let id_b = second[0].node_id();
                    same_id_ref.set(id_a == id_b);
                    b_id_ref.set(Some(id_b));

                    MeasureResult::new(
                        Size::new(100.0, 100.0),
                        vec![Placement::new(id_a, 10.0, 15.0, 0.0)],
                    )
                });
            })
        })
        .expect("render");

    let tree = measure_tree(&context, &mut composition, Size::new(200.0, 200.0));
    assert!(
        same_id_reused.get(),
        "test requires B to take A's recycled preferred NodeId"
    );
    let id_b = b_id.get().expect("B node id");
    let box_b = find_box(tree.root(), id_b).expect("B placed in tree");
    assert_eq!(
        box_b.rect.size(),
        Size::new(80.0, 50.0),
        "B must have its own 80x50 size, never A's 40x20 or unmeasured 0x0"
    );
}

#[derive(Default)]
struct MoveState {
    p_id: Cell<Option<NodeId>>,
    q_id: Cell<Option<NodeId>>,
    c_id: Cell<Option<NodeId>>,
    trigger_id: Cell<Option<NodeId>>,
    do_move: Cell<bool>,
    moved: Cell<bool>,
}

impl MoveState {
    fn move_c_from_p_to_q(&self, applier: &cranpose_core::ApplierHandle<MemoryApplier>) {
        if !self.do_move.get() || self.moved.get() {
            return;
        }
        self.moved.set(true);
        let p = self.p_id.get().expect("p");
        let q = self.q_id.get().expect("q");
        let c = self.c_id.get().expect("c");
        let mut applier = applier.borrow();
        assert!(
            applier.get_mut(p).expect("p").remove_child(c),
            "C must be removed from P"
        );
        applier.get_mut(c).expect("c").on_removed_from_parent();
        assert!(
            applier.get_mut(q).expect("q").insert_child(c),
            "C must be inserted into Q"
        );
        applier.get_mut(c).expect("c").on_attached_to_parent(q);
        cranpose_core::bubble_measure_dirty(&mut *applier as &mut dyn Applier, q);
    }
}

// Moving child C from parent P to parent Q while P is running its kept
// measurement walk invalidates P's cache revision; P must refuse the keep
// and remeasure without C instead of storing the stale measurement.
fn run_move_child_from_p_to_q(fixed_row_constraints: bool) {
    let context = AppContext::new();
    let mut composition = Composition::new(MemoryApplier::new());
    let applier = composition.applier_handle();
    let state = Rc::new(MoveState::default());

    let state_render = Rc::clone(&state);
    let applier_render = applier.clone();
    context
        .enter(|| {
            composition.render(test_key(), move || {
                let state = Rc::clone(&state_render);
                let applier_row = applier_render.clone();
                let row_mod = if fixed_row_constraints {
                    Modifier::empty().size_points(200.0, 200.0)
                } else {
                    Modifier::empty()
                };
                Column(Modifier::empty(), ColumnSpec::default(), move || {
                    let state = Rc::clone(&state);
                    let applier_col = applier_row.clone();
                    Row(row_mod.clone(), RowSpec::default(), move || {
                        let state_p = Rc::clone(&state);
                        let applier_p = applier_col.clone();
                        let p = Column(Modifier::empty(), ColumnSpec::default(), move || {
                            let state_m = Rc::clone(&state_p);
                            let applier_m = applier_p.clone();
                            let trig =
                                SubcomposeLayout(Modifier::empty(), move |scope, constraints| {
                                    let step = u32::from(state_m.do_move.get());
                                    drop(scope.subcompose(SlotId::new(0), step, || {}));
                                    state_m.move_c_from_p_to_q(&applier_m);
                                    let (w, h) = constraints.constrain(40.0, 10.0);
                                    MeasureResult::new(Size::new(w, h), Vec::new())
                                });
                            state_p.trigger_id.set(Some(trig));
                            let c = Box(
                                Modifier::empty().size_points(40.0, 30.0),
                                BoxSpec::default(),
                                || {},
                            );
                            state_p.c_id.set(Some(c));
                        });
                        state.p_id.set(Some(p));
                        let q = Column(Modifier::empty(), ColumnSpec::default(), || {});
                        state.q_id.set(Some(q));
                    });
                });
            })
        })
        .expect("render");

    let tree1 = measure_tree(&context, &mut composition, Size::new(200.0, 200.0));
    let p = state.p_id.get().expect("p");
    let q = state.q_id.get().expect("q");
    assert_eq!(
        find_box(tree1.root(), p).expect("p1").rect.size(),
        Size::new(40.0, 40.0),
        "P initially holds trigger(10) + C(30)"
    );
    assert_eq!(
        find_box(tree1.root(), q).expect("q1").rect.size(),
        Size::new(0.0, 0.0),
        "Q starts empty"
    );

    state.do_move.set(true);
    let trig = state.trigger_id.get().expect("trigger");
    {
        let mut applier_mut = applier.borrow();
        cranpose_core::bubble_measure_dirty(&mut *applier_mut as &mut dyn Applier, trig);
    }

    let tree2 = measure_tree(&context, &mut composition, Size::new(220.0, 200.0));
    assert!(
        state.moved.get(),
        "C must have moved from P to Q during P's pass"
    );
    assert_eq!(
        find_box(tree2.root(), p).expect("p2").rect.size(),
        Size::new(40.0, 10.0),
        "P must NOT keep its stale 40x40 measurement after C moved to Q"
    );
    assert_eq!(
        find_box(tree2.root(), q).expect("q2").rect.size(),
        Size::new(40.0, 30.0),
        "Q must contain C"
    );
}

#[test]
fn child_moved_from_p_to_q_while_p_keeps_measurement() {
    run_move_child_from_p_to_q(true);
}

#[test]
fn child_moved_from_p_to_q_during_p_remeasure() {
    run_move_child_from_p_to_q(false);
}

#[test]
fn subcompose_wide_children_out_of_order_and_unplaced_across_passes() {
    const COUNT: usize = 96;
    let context = AppContext::new();
    let mut composition = Composition::new(MemoryApplier::new());
    let pass = Rc::new(Cell::new(0usize));
    let pass_render = Rc::clone(&pass);
    let ids = Rc::new(std::cell::RefCell::new(Vec::<NodeId>::new()));
    let ids_render = Rc::clone(&ids);

    context
        .enter(|| {
            composition.render(test_key(), move || {
                let pass = Rc::clone(&pass_render);
                let ids = Rc::clone(&ids_render);
                SubcomposeLayout(Modifier::empty(), move |scope, constraints| {
                    let step = pass.get();
                    let row = scope.subcompose(SlotId::new(0), step, move || {
                        for index in 0..COUNT {
                            let width = 10.0 + (index + step) as f32;
                            Box(
                                Modifier::empty().size_points(width, 12.0),
                                BoxSpec::default(),
                                || {},
                            );
                        }
                    });
                    let mut measured_ids = Vec::with_capacity(row.len());
                    let mut placements = Vec::with_capacity(row.len());
                    for (index, child) in row.into_iter().enumerate() {
                        let placeable = scope.measure(child, constraints);
                        measured_ids.push(placeable.node_id());
                        if step == 0 && index % 2 == 1 {
                            continue;
                        }
                        placements.push(Placement::new(
                            placeable.node_id(),
                            index as f32 * 4.0,
                            0.0,
                            0.0,
                        ));
                    }
                    placements.reverse();
                    *ids.borrow_mut() = measured_ids;
                    MeasureResult::new(Size::new(600.0, 24.0), placements)
                });
            })
        })
        .expect("render");

    let tree0 = measure_tree(&context, &mut composition, Size::new(600.0, 100.0));
    let recorded0 = ids.borrow().clone();
    assert_eq!(recorded0.len(), COUNT, "pass 0 measures all 96 children");
    for (index, &id) in recorded0.iter().enumerate() {
        let found = find_box(tree0.root(), id);
        if index % 2 == 0 {
            let child = found.expect("even child placed in pass 0");
            assert_eq!(
                child.rect.size(),
                Size::new(10.0 + index as f32, 12.0),
                "pass 0 child {index} size"
            );
            assert_eq!(child.rect.x, index as f32 * 4.0, "pass 0 child {index} x");
        } else {
            assert!(
                found.is_none(),
                "odd child {index} stayed unplaced in pass 0"
            );
        }
    }

    pass.set(1);
    let root = composition.root().expect("root");
    {
        let applier = composition.applier_handle();
        let mut applier = applier.borrow();
        cranpose_core::bubble_measure_dirty(&mut *applier as &mut dyn Applier, root);
    }
    let tree1 = measure_tree(&context, &mut composition, Size::new(600.0, 100.0));
    let recorded1 = ids.borrow().clone();
    assert_eq!(recorded1.len(), COUNT, "pass 1 measures all 96 children");
    for (index, &id) in recorded1.iter().enumerate() {
        let child = find_box(tree1.root(), id).expect("every child placed in pass 1");
        assert_eq!(
            child.rect.size(),
            Size::new(11.0 + index as f32, 12.0),
            "pass 1 child {index} updated size"
        );
        assert_eq!(child.rect.x, index as f32 * 4.0, "pass 1 child {index} x");
    }
}
