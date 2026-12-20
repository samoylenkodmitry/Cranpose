use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{
    Applier, ApplierHost, Composer, Composition, ConcreteApplierHost, DefaultScheduler,
    MemoryApplier, Node, NodeId, Phase, Runtime, SlotId, SlotTable, SlotsHost, SubcomposeState,
    location_key, scheduler_ref, with_current_composer,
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
