use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{
    Applier, ApplierHandle, ApplierHost, CapturedCompositionContext, Composer, Composition,
    ConcreteApplierHost, DefaultScheduler, Key, MemoryApplier, Node, NodeError, NodeId, Runtime,
    SlotId, SlotTable, SlotsHandle, SlotsHost, SubcomposeState, location_key, schedule_node_update,
    scheduler_ref, with_current_composer,
};

use super::{
    applier_disposal::{RetryApplier, RetryGate},
    ordered_parent::OrderedParent,
};

#[derive(Default)]
struct LifecycleLog {
    unmounts: Cell<usize>,
    node_drops: Cell<usize>,
    payload_drops: Cell<usize>,
    payload_saw_unmounted: Cell<bool>,
}

impl LifecycleLog {
    fn new() -> Rc<Self> {
        Rc::new(Self::default())
    }

    fn assert_clean_disposal(&self, label: &str) {
        assert_eq!(self.unmounts.get(), 1, "{label}: unmount once");
        assert_eq!(self.node_drops.get(), 1, "{label}: node drop once");
        assert_eq!(self.payload_drops.get(), 1, "{label}: payload drop once");
        assert!(
            self.payload_saw_unmounted.get(),
            "{label}: payload drops after unmount"
        );
    }

    fn assert_untouched(&self, label: &str) {
        assert_eq!(self.unmounts.get(), 0, "{label}: not unmounted");
        assert_eq!(self.node_drops.get(), 0, "{label}: node not dropped");
        assert_eq!(self.payload_drops.get(), 0, "{label}: payload not dropped");
    }
}

struct ProbeNode(Rc<LifecycleLog>);

impl Node for ProbeNode {
    fn unmount(&mut self) {
        self.0.unmounts.set(self.0.unmounts.get() + 1);
    }
}

impl Drop for ProbeNode {
    fn drop(&mut self) {
        self.0.node_drops.set(self.0.node_drops.get() + 1);
    }
}

struct ProbePayload(Rc<LifecycleLog>);

impl Drop for ProbePayload {
    fn drop(&mut self) {
        self.0.payload_drops.set(self.0.payload_drops.get() + 1);
        self.0.payload_saw_unmounted.set(self.0.unmounts.get() > 0);
    }
}

struct EmptyNode;
impl Node for EmptyNode {}

fn emit_keyed_probe(composer: &Composer, key: u64, log: &Rc<LifecycleLog>) -> NodeId {
    composer.with_key(&key, |c| {
        let payload_log = Rc::clone(log);
        let _payload = c.remember(move || ProbePayload(payload_log));
        let node_log = Rc::clone(log);
        c.emit_node(move || ProbeNode(node_log))
    })
}

fn emit_ambient_keyed_probe(key: u64, log: &Rc<LifecycleLog>) -> NodeId {
    with_current_composer(|c| emit_keyed_probe(c, key, log))
}

#[test]
fn subcompose_measure_slot_rejects_foreign_live_applier_before_touching_slots() {
    let applier_a = ApplierHandle::new(MemoryApplier::new());
    let applier_b = ApplierHandle::new(MemoryApplier::new());
    let runtime_a = Runtime::new(scheduler_ref(DefaultScheduler));
    let runtime_b = Runtime::new(scheduler_ref(DefaultScheduler));
    let root_a = applier_a.borrow().create(Box::new(EmptyNode));
    let root_b = applier_b.borrow().create(Box::new(EmptyNode));

    let slots = SlotsHandle::default();
    let log_a = LifecycleLog::new();
    let log_b = LifecycleLog::new();
    let ctx = CapturedCompositionContext::default();

    let (probe_a, _) = Composer::subcompose_measure_slot(
        &applier_a,
        &runtime_a.handle(),
        &slots,
        root_a,
        &ctx,
        |c| emit_keyed_probe(c, 1, &log_a),
    )
    .expect("initial measure subcompose on A");
    let probe_b = applier_b
        .borrow()
        .create(Box::new(ProbeNode(Rc::clone(&log_b))));
    assert_eq!(probe_a, probe_b, "both appliers hold matching node ids");

    let Err(err) = Composer::subcompose_measure_slot(
        &applier_b,
        &runtime_b.handle(),
        &slots,
        root_b,
        &ctx,
        |_c| {},
    ) else {
        panic!("foreign live applier must be rejected before touching slots");
    };
    assert!(
        matches!(err, NodeError::SlotHostUnavailable { .. }),
        "expected SlotHostUnavailable, got {err:?}"
    );
    log_a.assert_untouched("A after rejected B call");
    log_b.assert_untouched("B after rejected B call");
    assert!(applier_a.borrow().get_ref(probe_a).is_ok());
    assert!(applier_b.borrow().get_ref(probe_b).is_ok());

    Composer::subcompose_measure_slot(
        &applier_a,
        &runtime_a.handle(),
        &slots,
        root_a,
        &ctx,
        |_c| {},
    )
    .expect("original owner A still owns intact slots and disposes probe_a");
    log_a.assert_clean_disposal("A after omitting probe on A");
    log_b.assert_untouched("B remains untouched");
    assert!(applier_a.borrow().get_ref(probe_a).is_err());
    assert!(applier_b.borrow().get_ref(probe_b).is_ok());
}

#[test]
fn subcompose_measure_slot_rejects_foreign_owner_scope_before_touching_fresh_slots() {
    let mut comp_a = Composition::new(MemoryApplier::new());
    let captured_ctx = Rc::new(RefCell::new(None));
    let ctx_slot = Rc::clone(&captured_ctx);
    comp_a
        .render(location_key!(), move || {
            let ctx = with_current_composer(Composer::capture_composition_context);
            *ctx_slot.borrow_mut() = Some(ctx);
            with_current_composer(|c| c.emit_node(|| EmptyNode));
        })
        .expect("render composition A");
    let ctx_from_a = captured_ctx.borrow().clone().expect("captured context");

    let applier_b = ApplierHandle::new(MemoryApplier::new());
    let runtime_b = Runtime::new(scheduler_ref(DefaultScheduler));
    let root_b = applier_b.borrow().create(Box::new(EmptyNode));
    let fresh_slots = SlotsHandle::default();
    let probe_b = applier_b.borrow().create(Box::new(EmptyNode));

    let Err(err) = Composer::subcompose_measure_slot(
        &applier_b,
        &runtime_b.handle(),
        &fresh_slots,
        root_b,
        &ctx_from_a,
        |_c| {},
    ) else {
        panic!("foreign owner_scope context must be rejected on B");
    };
    assert!(matches!(err, NodeError::SlotHostUnavailable { .. }));
    assert!(applier_b.borrow().get_ref(probe_b).is_ok());

    let log_b = LifecycleLog::new();
    let (created_b, _) = Composer::subcompose_measure_slot(
        &applier_b,
        &runtime_b.handle(),
        &fresh_slots,
        root_b,
        &CapturedCompositionContext::default(),
        |c| emit_keyed_probe(c, 7, &log_b),
    )
    .expect("fresh slots remain unbound after rejection and work on B");
    assert!(applier_b.borrow().get_ref(created_b).is_ok());
}

#[test]
fn subcompose_in_isolates_scheduled_node_update_from_outer_batch() {
    let mut comp = Composition::new(MemoryApplier::new());
    let nested_slots = Rc::new(SlotsHost::new(SlotTable::default()));
    let outer_ran = Rc::new(Cell::new(0usize));
    let nested_ran = Rc::new(Cell::new(0usize));
    let outer_seen_after_nested = Rc::new(Cell::new(usize::MAX));
    let nested_seen_after_nested = Rc::new(Cell::new(usize::MAX));

    let outer_ran_c = Rc::clone(&outer_ran);
    let nested_ran_c = Rc::clone(&nested_ran);
    let outer_seen_c = Rc::clone(&outer_seen_after_nested);
    let nested_seen_c = Rc::clone(&nested_seen_after_nested);
    let slots_c = Rc::clone(&nested_slots);
    comp.render(location_key!(), move || {
        let outer_inc = Rc::clone(&outer_ran_c);
        schedule_node_update(move |_applier| {
            outer_inc.set(outer_inc.get() + 1);
            Ok(())
        });
        let nested_inc = Rc::clone(&nested_ran_c);
        with_current_composer(|c| {
            c.subcompose_in(&slots_c, None, |nested| {
                schedule_node_update(move |_applier| {
                    nested_inc.set(nested_inc.get() + 1);
                    Ok(())
                });
                nested
                    .apply_pending_commands()
                    .expect("nested apply_pending_commands");
            })
            .expect("nested subcompose_in");
        });
        nested_seen_c.set(nested_ran_c.get());
        outer_seen_c.set(outer_ran_c.get());
    })
    .expect("outer render");

    assert_eq!(
        nested_seen_after_nested.get(),
        1,
        "nested update must run during subcompose_in before outer render finishes"
    );
    assert_eq!(
        outer_seen_after_nested.get(),
        0,
        "nested subcompose_in/apply_pending_commands must not steal outer scheduled node update"
    );
    assert_eq!(outer_ran.get(), 1, "outer update ran on outer commit");
}

fn compose_toggled_probe(
    composer: &Composer,
    show: cranpose_core::MutableState<bool>,
    log: &Rc<LifecycleLog>,
    emitted: &Rc<Cell<Option<NodeId>>>,
) {
    composer.with_group(Key(404), |c| {
        let log_cb = Rc::clone(log);
        let emitted_cb = Rc::clone(emitted);
        c.set_recompose_callback(move |c| {
            compose_toggled_probe(c, show, &log_cb, &emitted_cb);
        });
        if show.value() {
            emitted.set(Some(emit_keyed_probe(c, 10, log)));
        }
    });
}

#[test]
fn keyed_removal_disposes_through_composition_render_and_recompose() {
    let mut comp = Composition::new(MemoryApplier::new());
    let show = cranpose_core::mutableStateOf(true);
    let log = LifecycleLog::new();
    let emitted = Rc::new(Cell::new(None));

    let log_c = Rc::clone(&log);
    let emitted_c = Rc::clone(&emitted);
    comp.render(location_key!(), move || {
        with_current_composer(|c| compose_toggled_probe(c, show, &log_c, &emitted_c));
    })
    .expect("initial render");
    let node_id = emitted.get().expect("emitted node");
    assert!(comp.applier_mut().get_ref(node_id).is_ok());

    show.set(false);
    let recomposed = comp.process_invalid_scopes().expect("recompose removal");
    assert!(recomposed);
    log.assert_clean_disposal("process_invalid_scopes");
    assert!(comp.applier_mut().get_ref(node_id).is_err());

    let log_render = LifecycleLog::new();
    let key = location_key!();
    let lr = Rc::clone(&log_render);
    comp.render(key, move || {
        emit_ambient_keyed_probe(20, &lr);
    })
    .expect("render add");
    comp.render(key, || {}).expect("render remove");
    log_render.assert_clean_disposal("Composition::render");
}

#[test]
fn keyed_removal_disposes_through_subcompose_and_standalone_apply() {
    let host = Rc::new(ConcreteApplierHost::new(MemoryApplier::new()));
    let root_slots = Rc::new(SlotsHost::new(SlotTable::default()));
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let applier_dyn: Rc<dyn ApplierHost> = Rc::<ConcreteApplierHost<MemoryApplier>>::clone(&host);
    let composer = Composer::new(root_slots, applier_dyn, runtime.handle(), None);

    let log_standalone = LifecycleLog::new();
    let standalone_id = composer.with_group(Key(100), |c| emit_keyed_probe(c, 1, &log_standalone));
    composer.apply_pending_commands().expect("apply add");
    assert!(host.borrow_typed().get_ref(standalone_id).is_ok());

    composer.with_group(Key(100), |_c| {});
    composer
        .apply_pending_commands()
        .expect("disposal-only apply_pending_commands");
    log_standalone.assert_clean_disposal("standalone disposal-only apply");
    assert!(host.borrow_typed().get_ref(standalone_id).is_err());

    let ctx_slots = Rc::new(SlotsHost::new(SlotTable::default()));
    let ctx = CapturedCompositionContext::default();
    let log_ctx = LifecycleLog::new();
    let (ctx_id, _) = composer
        .subcompose_slot_with_context(&ctx_slots, None, &ctx, |c| emit_keyed_probe(c, 2, &log_ctx))
        .expect("subcompose_slot_with_context add");
    assert!(host.borrow_typed().get_ref(ctx_id).is_ok());
    composer
        .subcompose_slot_with_context(&ctx_slots, None, &ctx, |_c| {})
        .expect("subcompose_slot_with_context remove");
    log_ctx.assert_clean_disposal("subcompose_slot_with_context");
    assert!(host.borrow_typed().get_ref(ctx_id).is_err());
}

#[test]
fn second_sibling_lookup_failure_rejects_batch_before_unmount_and_recovers() {
    let gate = Rc::new(RetryGate::default());
    let mut comp = Composition::new(RetryApplier::new(Rc::clone(&gate)));
    let log1 = LifecycleLog::new();
    let log2 = LifecycleLog::new();
    let ids = Rc::new(RefCell::new(None));
    let key = location_key!();

    let (l1, l2, ids_c) = (Rc::clone(&log1), Rc::clone(&log2), Rc::clone(&ids));
    comp.render(key, move || {
        let id1 = emit_ambient_keyed_probe(1, &l1);
        let id2 = emit_ambient_keyed_probe(2, &l2);
        *ids_c.borrow_mut() = Some((id1, id2));
    })
    .expect("initial render");
    let (id1, id2) = ids.borrow().expect("emitted ids");

    gate.fail_get_mut_id(id2);
    let err = comp
        .render(key, || {})
        .expect_err("preflight must fail on id2");
    assert!(matches!(err, NodeError::TypeMismatch { id, .. } if id == id2));
    log1.assert_untouched("sibling 1 not unmounted when sibling 2 fails preflight");
    log2.assert_untouched("sibling 2 not unmounted on preflight failure");

    gate.open_all();
    comp.render(key, || {})
        .expect("retry succeeds and drains parked batch");
    log1.assert_clean_disposal("sibling 1 after retry");
    log2.assert_clean_disposal("sibling 2 after retry");
    assert!(comp.applier_mut().get_ref(id1).is_err());
    assert!(comp.applier_mut().get_ref(id2).is_err());
}

#[test]
fn second_root_remove_failure_preserves_progress_without_double_unmount() {
    let gate = Rc::new(RetryGate::default());
    let mut comp = Composition::new(RetryApplier::new(Rc::clone(&gate)));
    let log1 = LifecycleLog::new();
    let log2 = LifecycleLog::new();
    let payload_log = LifecycleLog::new();
    let ids = Rc::new(RefCell::new(None));
    let key = location_key!();

    let (l1, l2, pl, ids_c) = (
        Rc::clone(&log1),
        Rc::clone(&log2),
        Rc::clone(&payload_log),
        Rc::clone(&ids),
    );
    comp.render(key, move || {
        with_current_composer(|c| {
            c.with_key(&1u64, |c| {
                let _payload = c.remember(|| ProbePayload(Rc::clone(&pl)));
                let id1 = c.emit_node(|| ProbeNode(Rc::clone(&l1)));
                let id2 = c.emit_node(|| ProbeNode(Rc::clone(&l2)));
                *ids_c.borrow_mut() = Some((id1, id2));
            });
        });
    })
    .expect("initial render");
    let (id1, id2) = ids.borrow().expect("emitted ids");

    gate.fail_remove_id(id2);
    let err = comp
        .render(key, || {})
        .expect_err("remove of id2 must fail");
    assert!(matches!(err, NodeError::TypeMismatch { id, .. } if id == id2));
    assert_eq!(log1.unmounts.get(), 1, "id1 unmounted once");
    assert_eq!(log1.node_drops.get(), 1, "id1 removed before id2 failed");
    assert_eq!(
        log2.unmounts.get(),
        1,
        "id2 unmounted once before remove failed"
    );
    assert_eq!(
        log2.node_drops.get(),
        0,
        "id2 node still alive after remove error"
    );
    assert_eq!(
        payload_log.payload_drops.get(),
        0,
        "shared subtree payload waits until all roots finish"
    );

    gate.open_all();
    comp.render(key, || {}).expect("retry finishes id2 removal");
    assert_eq!(log1.unmounts.get(), 1, "id1 not unmounted twice");
    assert_eq!(log2.unmounts.get(), 1, "id2 not unmounted twice");
    assert_eq!(log2.node_drops.get(), 1, "id2 removed on retry");
    assert_eq!(
        payload_log.payload_drops.get(),
        1,
        "shared subtree payload dropped once after all roots finished"
    );
    assert!(comp.applier_mut().get_ref(id1).is_err());
    assert!(comp.applier_mut().get_ref(id2).is_err());
}

#[test]
fn failing_scheduled_node_update_cancels_remaining_updates_and_parks_disposal() {
    let mut comp = Composition::new(MemoryApplier::new());
    let log = LifecycleLog::new();
    let key = location_key!();

    let log_c = Rc::clone(&log);
    comp.render(key, move || {
        emit_ambient_keyed_probe(1, &log_c);
    })
    .expect("initial render");

    let ran = Rc::new([Cell::new(0usize), Cell::new(0usize), Cell::new(0usize)]);
    let ran_c = Rc::clone(&ran);
    let missing_id = NodeId(999_999);
    let err = comp
        .render(key, move || {
            let r0 = Rc::clone(&ran_c);
            schedule_node_update(move |_| {
                r0[0].set(r0[0].get() + 1);
                Ok(())
            });
            let r1 = Rc::clone(&ran_c);
            schedule_node_update(move |_| {
                r1[1].set(r1[1].get() + 1);
                Err(NodeError::Missing { id: missing_id })
            });
            let r2 = Rc::clone(&ran_c);
            schedule_node_update(move |_| {
                r2[2].set(r2[2].get() + 1);
                Ok(())
            });
        })
        .expect_err("second scheduled update fails");
    assert!(matches!(err, NodeError::Missing { id } if id == missing_id));
    assert_eq!((ran[0].get(), ran[1].get(), ran[2].get()), (1, 1, 0));
    log.assert_untouched("disposal parked when update fails");

    comp.render(key, || {})
        .expect("next render drains parked disposal");
    assert_eq!(
        (ran[0].get(), ran[1].get(), ran[2].get()),
        (1, 1, 0),
        "failed batch updates are never replayed"
    );
    log.assert_clean_disposal("parked disposal completed on retry");
}

#[test]
fn dispose_subcomposed_nodes_stages_into_batch_before_failing_update() {
    let host = Rc::new(ConcreteApplierHost::new(MemoryApplier::new()));
    let slots = Rc::new(SlotsHost::new(SlotTable::default()));
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let applier_dyn: Rc<dyn ApplierHost> = Rc::<ConcreteApplierHost<MemoryApplier>>::clone(&host);
    let composer = Composer::new(Rc::clone(&slots), applier_dyn, runtime.handle(), None);

    let log = LifecycleLog::new();
    let evicted_id = host
        .borrow_typed()
        .create(Box::new(ProbeNode(Rc::clone(&log))));
    let mut sub_state = SubcomposeState::default();
    sub_state.set_reusable_pool_limits(0, 0);
    sub_state.begin_pass();
    sub_state.register_active(SlotId::new(1), &[evicted_id], &[]);
    assert!(sub_state.finish_pass().nodes().is_empty());
    sub_state.begin_pass();
    let evicted = sub_state.finish_pass();
    assert_eq!(evicted.nodes(), &[evicted_id]);

    let missing_id = NodeId(888_888);
    composer.with_group(Key(55), |_c| {
        schedule_node_update(move |_| Err(NodeError::Missing { id: missing_id }));
    });
    let err = composer
        .dispose_subcomposed_nodes(evicted)
        .expect_err("queued failing update aborts batch");
    assert!(matches!(err, NodeError::Missing { id } if id == missing_id));
    assert_eq!(log.unmounts.get(), 0, "evicted node waits until recovery");
    assert!(host.borrow_typed().get_ref(evicted_id).is_ok());

    slots
        .reset()
        .expect("host reset drains parked subcompose disposal");
    assert_eq!(
        log.unmounts.get(),
        1,
        "evicted node unmounted once on recovery"
    );
    assert_eq!(
        log.node_drops.get(),
        1,
        "evicted node dropped once on recovery"
    );
    assert!(host.borrow_typed().get_ref(evicted_id).is_err());
}

fn queue_threshold_attach_commands(composer: &Composer, parent: NodeId, base_key: u64) {
    composer.push_parent(parent);
    for i in 0u64..4150 {
        composer.with_group(Key(base_key + i), |c| {
            c.emit_node(|| EmptyNode);
        });
    }
    composer.pop_parent();
}

#[test]
fn threshold_flush_keeps_disposal_until_pass_commit() {
    let mut comp = Composition::new(MemoryApplier::new());
    let log = LifecycleLog::new();
    let holder_cell = Rc::new(Cell::new(None));
    let unmounts_mid_pass = Rc::new(Cell::new(usize::MAX));
    let attached_mid_pass = Rc::new(Cell::new(0usize));
    let key = location_key!();

    let (log_c, hc) = (Rc::clone(&log), Rc::clone(&holder_cell));
    comp.render(key, move || {
        with_current_composer(|c| {
            hc.set(Some(c.emit_node(OrderedParent::default)));
            emit_keyed_probe(c, 1, &log_c);
        });
    })
    .expect("initial render");
    let holder = holder_cell.get().expect("holder node");

    let (log_check, mid_cell, att_cell) = (
        Rc::clone(&log),
        Rc::clone(&unmounts_mid_pass),
        Rc::clone(&attached_mid_pass),
    );
    comp.render(key, move || {
        with_current_composer(|c| {
            c.emit_node(OrderedParent::default);
            queue_threshold_attach_commands(c, holder, 2000);
            let mut count = 0usize;
            c.with_node_mut::<OrderedParent, _>(holder, |parent| {
                count = parent.children.len();
            })
            .expect("read holder children");
            att_cell.set(count);
        });
        mid_cell.set(log_check.unmounts.get());
    })
    .expect("threshold pass commits");
    assert!(
        attached_mid_pass.get() >= 4096,
        "threshold flush must actually apply the >=4096 command prefix mid-pass, saw {}",
        attached_mid_pass.get()
    );
    assert_eq!(
        unmounts_mid_pass.get(),
        0,
        "threshold flush applies command prefix only, keeping disposals until pass commit"
    );
    log.assert_clean_disposal("disposal runs on pass commit");
}

#[test]
fn threshold_flush_latches_mid_pass_error_and_parks_disposal() {
    let gate = Rc::new(RetryGate::default());
    let mut failing_comp = Composition::new(RetryApplier::new(Rc::clone(&gate)));
    let fail_key = location_key!();
    let fail_log = LifecycleLog::new();
    let bad_parent = Rc::new(Cell::new(None));
    let bad_child = Rc::new(Cell::new(None));
    let fail_holder = Rc::new(Cell::new(None));
    let (fl, pid, cid, fhc) = (
        Rc::clone(&fail_log),
        Rc::clone(&bad_parent),
        Rc::clone(&bad_child),
        Rc::clone(&fail_holder),
    );
    failing_comp
        .render(fail_key, move || {
            with_current_composer(|c| {
                c.with_group(Key(101), |c| {
                    let p = c.emit_node(OrderedParent::default);
                    pid.set(Some(p));
                    c.push_parent(p);
                    cid.set(Some(c.emit_node(|| EmptyNode)));
                    c.pop_parent();
                });
                c.with_group(Key(102), |c| {
                    fhc.set(Some(c.emit_node(OrderedParent::default)));
                });
                emit_keyed_probe(c, 1, &fl);
            });
        })
        .expect("seed parent, child, holder, and probe before failing threshold pass");
    let bad_parent_id = bad_parent.get().expect("parent id");
    let bad_child_id = bad_child.get().expect("child id");
    let fail_holder_id = fail_holder.get().expect("holder id");

    gate.fail_get_mut_id(bad_child_id);
    let err = failing_comp
        .render(fail_key, move || {
            with_current_composer(|c| {
                c.with_group(Key(101), |c| {
                    c.emit_node(OrderedParent::default);
                    c.push_parent(bad_parent_id);
                    c.pop_parent();
                });
                c.with_group(Key(102), |c| {
                    c.emit_node(OrderedParent::default);
                    queue_threshold_attach_commands(c, fail_holder_id, 10_000);
                });
            });
        })
        .expect_err("mid-pass threshold flush error must latch to render boundary");
    assert!(matches!(err, NodeError::TypeMismatch { id, .. } if id == bad_child_id));
    fail_log.assert_untouched("failed threshold pass parks disposal without unmounting");

    gate.open_all();
    failing_comp
        .render(fail_key, || {})
        .expect("subsequent render drains parked disposal");
    fail_log.assert_clean_disposal("parked disposal drains after latched threshold failure");
}

#[test]
fn infallible_composer_new_with_foreign_live_applier_isolates_without_overwriting_binding() {
    let mut comp_a = Composition::new(MemoryApplier::new());
    let slots_a_ref = Rc::new(RefCell::new(None));
    let log_a = LifecycleLog::new();
    let key = location_key!();

    let (slots_cell, la) = (Rc::clone(&slots_a_ref), Rc::clone(&log_a));
    comp_a
        .render(key, move || {
            *slots_cell.borrow_mut() = Some(with_current_composer(Composer::active_slots_host));
            emit_ambient_keyed_probe(1, &la);
        })
        .expect("render composition A");
    let slots_a = slots_a_ref.borrow().clone().expect("slots_a");

    let host_b = Rc::new(ConcreteApplierHost::new(MemoryApplier::new()));
    let runtime_b = Runtime::new(scheduler_ref(DefaultScheduler));
    let log_b = LifecycleLog::new();
    let probe_b = host_b
        .borrow_typed()
        .create(Box::new(ProbeNode(Rc::clone(&log_b))));

    let applier_b: Rc<dyn ApplierHost> = Rc::<ConcreteApplierHost<MemoryApplier>>::clone(&host_b);
    let foreign_composer = Composer::new(Rc::clone(&slots_a), applier_b, runtime_b.handle(), None);
    foreign_composer.with_group(Key(1), |_c| {});
    foreign_composer
        .apply_pending_commands()
        .expect("isolated composer operates on its own fresh slots");

    log_a.assert_untouched("A untouched by isolated foreign composer");
    log_b.assert_untouched("B untouched by isolated foreign composer");
    assert!(host_b.borrow_typed().get_ref(probe_b).is_ok());

    comp_a
        .render(key, || {})
        .expect("A retains its original binding and disposes probe_a cleanly");
    log_a.assert_clean_disposal("A still owns its binding");
    log_b.assert_untouched("B still untouched");
}

#[test]
fn equal_node_ids_on_two_appliers_and_host_drop_under_live_borrow_dispose_cleanly() {
    let mut comp_a = Composition::new(MemoryApplier::new());
    let mut comp_b = Composition::new(MemoryApplier::new());
    let (log_a, log_b) = (LifecycleLog::new(), LifecycleLog::new());
    let (id_a, id_b) = (Rc::new(Cell::new(None)), Rc::new(Cell::new(None)));
    let key = location_key!();

    let (la, ia) = (Rc::clone(&log_a), Rc::clone(&id_a));
    comp_a
        .render(key, move || ia.set(Some(emit_ambient_keyed_probe(1, &la))))
        .expect("render A");
    let (lb, ib) = (Rc::clone(&log_b), Rc::clone(&id_b));
    comp_b
        .render(key, move || ib.set(Some(emit_ambient_keyed_probe(1, &lb))))
        .expect("render B");
    let (node_a, node_b) = (id_a.get().expect("id A"), id_b.get().expect("id B"));
    assert_eq!(node_a, node_b, "matching NodeIds on A and B");

    comp_a.render(key, || {}).expect("remove A");
    log_a.assert_clean_disposal("A removed");
    log_b.assert_untouched("B unaffected by A removal");
    assert!(comp_b.applier_mut().get_ref(node_b).is_ok());

    let gate = Rc::new(RetryGate::default());
    let host = Rc::new(ConcreteApplierHost::new(RetryApplier::new(Rc::clone(
        &gate,
    ))));
    let slots = Rc::new(SlotsHost::new(SlotTable::default()));
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let applier_dyn: Rc<dyn ApplierHost> = Rc::<ConcreteApplierHost<RetryApplier>>::clone(&host);
    let composer = Composer::new(Rc::clone(&slots), applier_dyn, runtime.handle(), None);

    let log_drop = LifecycleLog::new();
    let drop_id = composer.with_group(Key(99), |c| emit_keyed_probe(c, 1, &log_drop));
    composer.apply_pending_commands().expect("create probe");

    gate.fail_get_mut_id(drop_id);
    composer.with_group(Key(99), |_c| {});
    assert!(composer.apply_pending_commands().is_err());
    log_drop.assert_untouched("parked before host drop");

    gate.open_all();
    drop(composer);
    let live_borrow = host.borrow_typed();
    drop(slots);
    log_drop.assert_untouched("deferred while applier borrow is live");
    drop(live_borrow);
    log_drop.assert_clean_disposal("flushed when live borrow drops");
}

struct ReenterHostOnDrop {
    host: Rc<SlotsHost>,
    reentered: Rc<Cell<usize>>,
}

impl Drop for ReenterHostOnDrop {
    fn drop(&mut self) {
        self.reentered.set(self.reentered.get() + 1);
        drop(self.host.reset());
    }
}

fn park_reentrant_subcompose_slot_host(
    host: &Rc<ConcreteApplierHost<MemoryApplier>>,
    slots: &Rc<SlotsHost>,
    reentered: &Rc<Cell<usize>>,
) {
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let applier_dyn: Rc<dyn ApplierHost> = Rc::clone(host) as Rc<dyn ApplierHost>;
    let composer = Composer::new(
        Rc::clone(slots),
        Rc::clone(&applier_dyn),
        runtime.handle(),
        None,
    );

    let mut sub_state = SubcomposeState::default();
    sub_state.set_reusable_pool_limits(0, 0);
    sub_state.begin_pass();
    let nested_slots = sub_state.get_or_create_slots(SlotId::new(1));
    let outer_for_drop = Rc::clone(slots);
    let reentered_for_drop = Rc::clone(reentered);
    composer
        .subcompose_in(&nested_slots, None, |nested| {
            let _payload = nested.remember(move || ReenterHostOnDrop {
                host: outer_for_drop,
                reentered: reentered_for_drop,
            });
        })
        .expect("seed nested slot host with re-entrant drop payload");
    drop(nested_slots);
    let evicted_id = host.borrow_typed().create(Box::new(EmptyNode));
    sub_state.register_active(SlotId::new(1), &[evicted_id], &[]);
    assert!(
        sub_state.finish_pass().nodes().is_empty(),
        "active slot stays live on first pass"
    );
    sub_state.begin_pass();
    let evicted = sub_state.finish_pass();

    let missing_id = NodeId(777_777);
    composer.with_group(Key(88), |_c| {
        schedule_node_update(move |_| Err(NodeError::Missing { id: missing_id }));
    });
    let err = composer
        .dispose_subcomposed_nodes(evicted)
        .expect_err("failing update parks subcompose slot host disposal");
    assert!(
        matches!(err, NodeError::Missing { id } if id == missing_id),
        "expected queued Missing error, got {err:?}"
    );
}

#[test]
fn reset_with_dead_applier_and_parked_reentrant_slot_host_does_not_reenter_borrow() {
    let host = Rc::new(ConcreteApplierHost::new(MemoryApplier::new()));
    let slots = Rc::new(SlotsHost::new(SlotTable::default()));
    let reentered = Rc::new(Cell::new(0usize));

    park_reentrant_subcompose_slot_host(&host, &slots, &reentered);
    drop(host);

    slots
        .reset()
        .expect("reset with dead applier must not hold SlotsHost borrow across parked drops");
    assert_eq!(
        reentered.get(),
        1,
        "parked nested drop ran and re-entered host cleanly"
    );
}

#[test]
fn rebind_with_dead_applier_and_parked_reentrant_slot_host_does_not_reenter_borrow() {
    let host = Rc::new(ConcreteApplierHost::new(MemoryApplier::new()));
    let slots = Rc::new(SlotsHost::new(SlotTable::default()));
    let reentered = Rc::new(Cell::new(0usize));

    park_reentrant_subcompose_slot_host(&host, &slots, &reentered);
    // Re-attach the host to the original live applier while parked disposals remain,
    // then drop that applier so the next Composer::new triggers rebind_orphaned_runtime_state.
    {
        let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
        let applier_dyn: Rc<dyn ApplierHost> = Rc::clone(&host) as Rc<dyn ApplierHost>;
        let _reattach = Composer::new(Rc::clone(&slots), applier_dyn, runtime.handle(), None);
    }
    drop(host);
    assert_eq!(
        reentered.get(),
        0,
        "parked drop still pending before rebind"
    );

    let new_host = Rc::new(ConcreteApplierHost::new(MemoryApplier::new()));
    let new_runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let new_applier: Rc<dyn ApplierHost> = Rc::clone(&new_host) as Rc<dyn ApplierHost>;
    let new_composer = Composer::new(Rc::clone(&slots), new_applier, new_runtime.handle(), None);
    assert_eq!(
        reentered.get(),
        1,
        "rebind_orphaned_runtime_state must drop abandoned parked slot hosts outside borrow"
    );
    new_composer.with_group(Key(1), |_c| {});
    new_composer
        .apply_pending_commands()
        .expect("rebound composer works cleanly");
}

#[test]
fn reset_with_live_applier_and_reentrant_scope_drop_does_not_reenter_borrow() {
    let mut comp = Composition::new(MemoryApplier::new());
    let slots_cell = Rc::new(RefCell::new(None));
    let reentered = Rc::new(Cell::new(0usize));
    let key = location_key!();

    let (sc, rc) = (Rc::clone(&slots_cell), Rc::clone(&reentered));
    comp.render(key, move || {
        let host = with_current_composer(Composer::active_slots_host);
        *sc.borrow_mut() = Some(Rc::clone(&host));
        let drop_guard = ReenterHostOnDrop {
            host,
            reentered: Rc::clone(&rc),
        };
        with_current_composer(|c| {
            c.with_group(Key(505), |c| {
                c.set_recompose_callback(move |_c| {
                    let _keep = &drop_guard;
                });
            });
        });
    })
    .expect("render with re-entrant scope capture");

    let slots = slots_cell.borrow().clone().expect("captured slots");
    slots
        .reset()
        .expect("reset with live applier must not hold SlotsHost borrow across scope drops");
    assert_eq!(
        reentered.get(),
        1,
        "scope closure drop ran and re-entered host cleanly"
    );
}

#[test]
fn subcompose_measure_slot_uses_handle_api_end_to_end() {
    fn compose_noop(_c: &Composer) {}

    type MeasureSlotResult = Result<((), Vec<cranpose_core::RecomposeScope>), NodeError>;
    type MeasureSlotFn = fn(
        &ApplierHandle<MemoryApplier>,
        &cranpose_core::RuntimeHandle,
        &SlotsHandle,
        NodeId,
        &CapturedCompositionContext,
        fn(&Composer),
    ) -> MeasureSlotResult;

    let measure_slot_fn: MeasureSlotFn = Composer::subcompose_measure_slot;

    let local = cranpose_core::compositionLocalOf(|| 7_i32);
    let provided_local = local.clone();
    let mut comp = Composition::new(MemoryApplier::new());
    let captured_ctx = Rc::new(RefCell::new(None));
    let captured_root = Rc::new(Cell::new(None));
    let ctx_slot = Rc::clone(&captured_ctx);
    let root_slot = Rc::clone(&captured_root);
    comp.render(location_key!(), move || {
        let ctx_slot = Rc::clone(&ctx_slot);
        let root_slot = Rc::clone(&root_slot);
        cranpose_core::CompositionLocalProvider(vec![provided_local.provides(42)], move || {
            let ctx = with_current_composer(Composer::capture_composition_context);
            *ctx_slot.borrow_mut() = Some(ctx);
            root_slot.set(Some(with_current_composer(|c| {
                c.emit_node(OrderedParent::default)
            })));
        });
    })
    .expect("render host composition with CompositionLocalProvider");
    let ctx = captured_ctx.borrow().clone().expect("captured context");
    let root = captured_root.get().expect("captured root node");

    let applier = comp.applier_handle();
    let runtime = comp.runtime_handle();
    let slots = SlotsHandle::default();

    let log = LifecycleLog::new();
    let ((observed_local, child_id), scopes) =
        Composer::subcompose_measure_slot(&applier, &runtime, &slots, root, &ctx, |composer| {
            let value = composer.read_composition_local(&local);
            let child = emit_keyed_probe(composer, 99, &log);
            (value, child)
        })
        .expect("subcompose_measure_slot composes using handle API");
    assert_eq!(
        observed_local, 42,
        "captured composition local must resolve"
    );
    assert!(!scopes.is_empty(), "measure slot must return child scopes");
    assert!(
        applier.borrow().get_ref(child_id).is_ok(),
        "emitted child node must exist in applier"
    );
    log.assert_untouched("child alive after first measure subcompose");

    measure_slot_fn(&applier, &runtime, &slots, root, &ctx, compose_noop)
        .expect("subcompose_measure_slot disposes omitted child cleanly");
    log.assert_clean_disposal("child disposed after omitting in second pass");
    assert!(
        applier.borrow().get_ref(child_id).is_err(),
        "omitted child node must be removed from applier"
    );

    slots.reset().expect("reset measure slots handle");
    drop(comp);
    let _inner = applier
        .try_into_inner()
        .unwrap_or_else(|(_, error)| panic!("extract applier handle: {error}"));
}
