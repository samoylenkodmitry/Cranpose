use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{
    Applier, ApplierHost, Composer, Composition, ConcreteApplierHost, ContentTypeReusePolicy,
    DefaultScheduler, MemoryApplier, Node, NodeId, Phase, Runtime, SlotId, SlotTable, SlotsHost,
    SubcomposeState, location_key, scheduler_ref, with_current_composer,
};

use super::applier_disposal::{RetryApplier, RetryGate};

struct UnmountCount(Rc<Cell<usize>>);

impl Node for UnmountCount {
    fn unmount(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

struct RememberedResource(Rc<Cell<usize>>);

impl Drop for RememberedResource {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

fn compose_optional_keyed_child(
    composer: &Composer,
    child_key: Option<u64>,
    unmounts: &Rc<Cell<usize>>,
    drops: &Rc<Cell<usize>>,
) -> Option<NodeId> {
    let key = child_key?;
    Some(composer.with_key(&key, |composer| {
        let drops = Rc::clone(drops);
        let _res = composer.remember(move || RememberedResource(drops));
        let unmounts = Rc::clone(unmounts);
        composer.emit_node(move || UnmountCount(unmounts))
    }))
}

fn run_measure_subcompose_step(
    composer: &Composer,
    state: &RefCell<SubcomposeState>,
    slot_id: SlotId,
    child_key: Option<u64>,
    unmounts: &Rc<Cell<usize>>,
    drops: &Rc<Cell<usize>>,
) -> Option<NodeId> {
    let prev = composer.phase();
    composer.enter_phase(Phase::Measure);
    let mut st = state.borrow_mut();
    st.begin_pass();
    let (id, _) = composer.subcompose_measurement(&mut st, slot_id, |c| {
        compose_optional_keyed_child(c, child_key, unmounts, drops)
    });
    assert!(st.finish_pass().nodes().is_empty(), "slot stays active");
    composer.enter_phase(prev);
    id
}

#[test]
fn measure_time_subcompose_disposes_removed_keyed_child_on_apply_pending_commands() {
    let host = Rc::new(ConcreteApplierHost::new(MemoryApplier::new()));
    let root_slots = Rc::new(SlotsHost::new(SlotTable::default()));
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let applier: Rc<dyn ApplierHost> = Rc::<ConcreteApplierHost<MemoryApplier>>::clone(&host);
    let composer = Composer::new(root_slots, applier, runtime.handle(), None);
    composer.enter_phase(Phase::Measure);

    let mut state = SubcomposeState::default();
    let slot_id = SlotId::new(1);

    for round in 0u64..16 {
        let unmounts = Rc::new(Cell::new(0usize));
        let drops = Rc::new(Cell::new(0usize));

        state.begin_pass();
        let (node_id, roots) = composer.subcompose_measurement(&mut state, slot_id, |composer| {
            compose_optional_keyed_child(composer, Some(round), &unmounts, &drops)
        });
        let node_id = node_id.expect("keyed child emitted node");
        assert_eq!(roots, vec![node_id]);
        composer
            .apply_pending_commands()
            .expect("apply_pending_commands after child insert");
        assert!(state.finish_pass().nodes().is_empty(), "slot stays active");
        assert!(
            host.borrow_typed().get_mut(node_id).is_ok(),
            "inserted node must exist"
        );

        state.begin_pass();
        let (removed, roots) = composer.subcompose_measurement(&mut state, slot_id, |composer| {
            compose_optional_keyed_child(composer, None, &unmounts, &drops)
        });
        assert!(removed.is_none(), "omitted child produces no node");
        assert!(roots.is_empty(), "omitted child produces no roots");
        composer
            .apply_pending_commands()
            .expect("apply_pending_commands after child removal");
        assert!(state.finish_pass().nodes().is_empty(), "slot stays active");

        assert_eq!(
            unmounts.get(),
            1,
            "round {round}: removed keyed child must unmount on apply_pending_commands"
        );
        assert_eq!(
            drops.get(),
            1,
            "round {round}: remembered resource must drop on apply_pending_commands"
        );
        assert!(
            host.borrow_typed().get_mut(node_id).is_err(),
            "round {round}: removed node id {node_id} must be removed from applier"
        );
        assert_eq!(
            state.active_slot_for_node(node_id),
            None,
            "round {round}: SubcomposeState must clear removed node id {node_id} from node_to_slot"
        );
        assert_eq!(
            host.borrow_typed().len(),
            0,
            "round {round}: applier must retain no leaked nodes while slot stays active"
        );
    }
}

#[test]
fn measure_time_subcompose_flushes_pending_disposals_when_outer_composition_applies() {
    let mut composition = Composition::new(MemoryApplier::new());
    let state = Rc::new(RefCell::new(SubcomposeState::default()));
    let slot_id = SlotId::new(1);

    for round in 0u64..8 {
        let unmounts = Rc::new(Cell::new(0usize));
        let drops = Rc::new(Cell::new(0usize));
        let emitted = Rc::new(Cell::new(None));

        let state_c = Rc::clone(&state);
        let unmounts_c = Rc::clone(&unmounts);
        let drops_c = Rc::clone(&drops);
        let emitted_c = Rc::clone(&emitted);
        composition
            .render(location_key!(), move || {
                with_current_composer(|composer| {
                    emitted_c.set(run_measure_subcompose_step(
                        composer,
                        &state_c,
                        slot_id,
                        Some(round),
                        &unmounts_c,
                        &drops_c,
                    ));
                });
            })
            .expect("outer render inserting child");
        let node_id = emitted.get().expect("emitted child id");
        assert!(
            composition.applier_mut().get_mut(node_id).is_ok(),
            "inserted node must exist"
        );

        let state_c = Rc::clone(&state);
        let unmounts_c = Rc::clone(&unmounts);
        let drops_c = Rc::clone(&drops);
        composition
            .render(location_key!(), move || {
                with_current_composer(|composer| {
                    assert!(
                        run_measure_subcompose_step(
                            composer,
                            &state_c,
                            slot_id,
                            None,
                            &unmounts_c,
                            &drops_c,
                        )
                        .is_none(),
                        "omitted child produces no node"
                    );
                });
            })
            .expect("outer render removing child");

        assert_eq!(
            unmounts.get(),
            1,
            "round {round}: outer composition apply must flush measure-subcomposed unmount"
        );
        assert_eq!(
            drops.get(),
            1,
            "round {round}: outer composition apply must flush remembered resource drop"
        );
        assert!(
            composition.applier_mut().get_mut(node_id).is_err(),
            "round {round}: outer composition apply must remove old node id {node_id}"
        );
    }
}

#[test]
fn measure_time_subcompose_flushes_pending_disposals_when_outer_subcompose_in_applies() {
    let host = Rc::new(ConcreteApplierHost::new(MemoryApplier::new()));
    let root_slots = Rc::new(SlotsHost::new(SlotTable::default()));
    let outer_slots = Rc::new(SlotsHost::new(SlotTable::default()));
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let applier: Rc<dyn ApplierHost> = Rc::<ConcreteApplierHost<MemoryApplier>>::clone(&host);
    let composer = Composer::new(root_slots, applier, runtime.handle(), None);

    let state = Rc::new(RefCell::new(SubcomposeState::default()));
    let slot_id = SlotId::new(1);

    for round in 0u64..8 {
        let unmounts = Rc::new(Cell::new(0usize));
        let drops = Rc::new(Cell::new(0usize));

        let node_id = composer
            .subcompose_in(&outer_slots, None, |inner| {
                run_measure_subcompose_step(inner, &state, slot_id, Some(round), &unmounts, &drops)
            })
            .expect("outer subcompose_in inserting child")
            .expect("emitted child id");
        assert!(
            host.borrow_typed().get_mut(node_id).is_ok(),
            "inserted node must exist"
        );

        composer
            .subcompose_in(&outer_slots, None, |inner| {
                assert!(
                    run_measure_subcompose_step(inner, &state, slot_id, None, &unmounts, &drops)
                        .is_none(),
                    "omitted child produces no node"
                );
            })
            .expect("outer subcompose_in removing child");

        assert_eq!(
            unmounts.get(),
            1,
            "round {round}: outer subcompose_in flush must unmount measure-subcomposed child"
        );
        assert_eq!(
            drops.get(),
            1,
            "round {round}: outer subcompose_in flush must drop remembered resource"
        );
        assert!(
            host.borrow_typed().get_mut(node_id).is_err(),
            "round {round}: outer subcompose_in flush must remove old node id {node_id}"
        );
    }
}

#[test]
fn measure_time_subcompose_registers_earlier_pending_disposal_when_pass_finish_fails() {
    let gate = Rc::new(RetryGate::default());
    let host = Rc::new(ConcreteApplierHost::new(RetryApplier::new(Rc::clone(
        &gate,
    ))));
    let root_slots = Rc::new(SlotsHost::new(SlotTable::default()));
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let applier: Rc<dyn ApplierHost> = Rc::<ConcreteApplierHost<RetryApplier>>::clone(&host);
    let composer = Composer::new(root_slots, applier, runtime.handle(), None);
    composer.enter_phase(Phase::Measure);

    let mut state = SubcomposeState::default();
    let slot_id = SlotId::new(1);

    let unmounts0 = Rc::new(Cell::new(0usize));
    let drops0 = Rc::new(Cell::new(0usize));
    let unmounts1 = Rc::new(Cell::new(0usize));
    let drops1 = Rc::new(Cell::new(0usize));

    state.begin_pass();
    let ((n0, n1), _) = composer.subcompose_measurement(&mut state, slot_id, |composer| {
        let a = compose_optional_keyed_child(composer, Some(10), &unmounts0, &drops0)
            .expect("first child");
        let b = compose_optional_keyed_child(composer, Some(11), &unmounts1, &drops1)
            .expect("second child");
        (a, b)
    });
    composer
        .apply_pending_commands()
        .expect("initial apply succeeds");
    assert!(state.finish_pass().nodes().is_empty(), "slot stays active");

    // Fail get_mut only on the second detached sibling so finish_slot_host_pass
    // queues n0 into pending_disposals and then returns Err on n1.
    gate.fail_get_mut_id(n1);
    state.begin_pass();
    let ((), roots) = composer.subcompose_measurement(&mut state, slot_id, |_| {});
    assert!(roots.is_empty(), "empty pass produces no roots");
    composer
        .apply_pending_commands()
        .expect("apply flushes earlier pending disposal registered from Err fallback");
    assert!(state.finish_pass().nodes().is_empty(), "slot stays active");

    assert_eq!(unmounts0.get(), 1, "first sibling must unmount immediately");
    assert_eq!(
        drops0.get(),
        1,
        "first sibling resource must drop immediately"
    );
    assert!(
        host.borrow_typed().inner.get_mut(n0).is_err(),
        "first sibling must be removed from applier"
    );
    assert_eq!(unmounts1.get(), 0, "second sibling awaits retry");
    assert_eq!(drops1.get(), 0, "second sibling resource awaits retry");

    // Reopen get_mut and compose empty again to retry n1.
    gate.open_all();
    state.begin_pass();
    let ((), roots) = composer.subcompose_measurement(&mut state, slot_id, |_| {});
    assert!(roots.is_empty(), "empty pass produces no roots");
    composer
        .apply_pending_commands()
        .expect("retry apply flushes second sibling");
    assert!(state.finish_pass().nodes().is_empty(), "slot stays active");

    assert_eq!(unmounts1.get(), 1, "second sibling must unmount on retry");
    assert_eq!(
        drops1.get(),
        1,
        "second sibling resource must drop on retry"
    );
    assert!(
        host.borrow_typed().inner.get_mut(n1).is_err(),
        "second sibling must be removed on retry"
    );
}

#[test]
fn subcompose_state_transfer_to_another_slot_does_not_dispose_live_node() {
    let mut state = SubcomposeState::default();
    state.set_reusable_pool_limits(0, 0);
    let slot_a = SlotId::new(1);
    let slot_b = SlotId::new(2);
    let node = NodeId(42);

    state.begin_pass();
    state.register_active(slot_a, &[node], &[]);
    assert!(
        state.finish_pass().nodes().is_empty(),
        "initial active slot disposes nothing"
    );

    // Transfer `node` to `slot_b` while `slot_a` is absent from this pass.
    state.begin_pass();
    state.register_active(slot_b, &[node], &[]);
    let disposed = state.finish_pass();

    assert!(
        disposed.nodes().is_empty(),
        "evicting old slot A must not return live node transferred to slot B: {:?}",
        disposed.nodes()
    );
    assert_eq!(
        state.active_slot_for_node(node),
        Some(slot_b),
        "live node transferred to slot B must remain owned by slot B"
    );
}

#[test]
fn subcompose_state_transfer_back_after_other_slot_clears_preserves_owner() {
    for register_a_first in [true, false] {
        let mut state = SubcomposeState::default();
        let slot_a = SlotId::new(1);
        let slot_b = SlotId::new(2);
        let node = NodeId(77);

        state.begin_pass();
        state.register_active(slot_a, &[node], &[]);
        assert!(
            state.finish_pass().nodes().is_empty(),
            "pass 1 disposes nothing (register_a_first={register_a_first})"
        );

        state.begin_pass();
        state.register_active(slot_b, &[node], &[]);
        assert!(
            state.finish_pass().nodes().is_empty(),
            "pass 2 disposes nothing (register_a_first={register_a_first})"
        );

        state.begin_pass();
        if register_a_first {
            state.register_active(slot_a, &[node], &[]);
            state.register_active(slot_b, &[], &[]);
        } else {
            state.register_active(slot_b, &[], &[]);
            state.register_active(slot_a, &[node], &[]);
        }
        let disposed = state.finish_pass();

        assert!(
            disposed.nodes().is_empty(),
            "pass 3 disposes nothing when node returns to slot A (register_a_first={register_a_first})"
        );
        assert_eq!(
            state.active_slot_for_node(node),
            Some(slot_a),
            "slot A must own node after reclaiming it from slot B (register_a_first={register_a_first})"
        );
    }
}

#[test]
fn subcompose_state_transfer_clears_precomposed_entry_before_eviction() {
    let mut state = SubcomposeState::default();
    let slot_a = SlotId::new(1);
    let slot_b = SlotId::new(2);
    let slot_c = SlotId::new(3);
    let direct_node = NodeId(155);
    let reused_node = NodeId(156);

    state.register_precomposed(slot_a, direct_node);
    assert!(
        state.has_pending_precompositions(slot_a),
        "slot A holds precomposed node"
    );

    state.begin_pass();
    state.register_active(slot_b, &[direct_node], &[]);
    let precomposed_evicted = state.drain_inactive_precomposed();
    let pass_evicted = state.finish_pass();

    assert!(
        precomposed_evicted.nodes().is_empty(),
        "draining inactive precomposed slot A must not dispose node claimed by slot B: {:?}",
        precomposed_evicted.nodes()
    );
    assert!(
        pass_evicted.nodes().is_empty(),
        "finishing pass must not dispose node claimed by slot B"
    );
    assert!(
        state.precomposed().is_empty(),
        "precomposed map must drop transferred node"
    );
    assert_eq!(
        state.active_slot_for_node(direct_node),
        Some(slot_b),
        "slot B must own node claimed from slot A precomposition"
    );

    let mut reused_state = SubcomposeState::new(Box::new(ContentTypeReusePolicy));
    reused_state.register_content_type(slot_a, 7);
    reused_state.register_content_type(slot_b, 7);
    reused_state.begin_pass();
    reused_state.register_active(slot_a, &[reused_node], &[]);
    assert!(
        reused_state.finish_pass().nodes().is_empty(),
        "pass keeps slot A active"
    );

    reused_state.begin_pass();
    assert!(
        reused_state.finish_pass().nodes().is_empty(),
        "slot A moves into default reuse pool"
    );

    reused_state.register_precomposed(slot_c, reused_node);
    reused_state.begin_pass();
    assert_eq!(
        reused_state.take_node_from_reusables(slot_a),
        None,
        "precomposed node must leave slot A reuse pool so exact reuse cannot hand it out"
    );
    assert_eq!(
        reused_state.take_node_from_reusables(slot_b),
        None,
        "precomposed node must leave reuse pool so compatible reuse cannot hand it out"
    );
    assert!(
        reused_state.reusable().is_empty(),
        "transitioning pooled node to precomposed clears reuse pool"
    );
    reused_state.register_active(slot_b, &[reused_node], &[]);
    let reuse_precomposed_evicted = reused_state.drain_inactive_precomposed();
    let reuse_pass_evicted = reused_state.finish_pass();

    assert!(
        reuse_precomposed_evicted.nodes().is_empty(),
        "draining inactive precomposed slot C must not dispose node claimed by slot B: {:?}",
        reuse_precomposed_evicted.nodes()
    );
    assert!(
        reuse_pass_evicted.nodes().is_empty(),
        "finishing pass must not dispose node claimed by slot B"
    );
    assert!(
        reused_state.precomposed().is_empty(),
        "precomposed map must drop claimed node from slot C"
    );
    assert_eq!(
        reused_state.active_slot_for_node(reused_node),
        Some(slot_b),
        "slot B must own node claimed from slot C precomposition"
    );
}

#[test]
fn subcompose_state_register_active_from_reuse_pool_clears_pool_entry() {
    let mut state = SubcomposeState::default();
    state.set_reusable_pool_limits(4, 4);
    let slot_a = SlotId::new(1);
    let slot_b = SlotId::new(2);
    let node_transfer = NodeId(101);
    let node_same_slot = NodeId(102);

    // Pass 1: activate both slots.
    state.begin_pass();
    state.register_active(slot_a, &[node_transfer], &[]);
    state.register_active(slot_b, &[node_same_slot], &[]);
    assert!(
        state.finish_pass().nodes().is_empty(),
        "initial pass disposes nothing"
    );

    // Pass 2: omit both so both nodes enter the reuse pool.
    state.begin_pass();
    assert!(
        state.finish_pass().nodes().is_empty(),
        "pool retains both nodes"
    );
    assert_eq!(
        state.reusable().len(),
        2,
        "both nodes wait in the reuse pool"
    );

    // Pass 3: transfer node_transfer to slot_b and re-register node_same_slot on slot_a?
    // Test both cross-slot transfer from pool (node_transfer -> slot_c) and same-slot
    // direct re-registration from pool (node_same_slot -> slot_b).
    let slot_c = SlotId::new(3);
    state.set_reusable_pool_limits(0, 0);
    state.begin_pass();
    state.register_active(slot_c, &[node_transfer], &[]);
    state.register_active(slot_b, &[node_same_slot], &[]);
    let disposed = state.finish_pass();

    assert!(
        disposed.nodes().is_empty(),
        "nodes reclaimed from reuse pool must not be disposed: {:?}",
        disposed.nodes()
    );
    assert!(
        state.reusable().is_empty(),
        "reclaimed nodes must be removed from reuse pool: {:?}",
        state.reusable()
    );
    assert_eq!(
        state.active_slot_for_node(node_transfer),
        Some(slot_c),
        "transferred pooled node must belong to slot C"
    );
    assert_eq!(
        state.active_slot_for_node(node_same_slot),
        Some(slot_b),
        "same-slot reclaimed pooled node must belong to slot B"
    );
}
