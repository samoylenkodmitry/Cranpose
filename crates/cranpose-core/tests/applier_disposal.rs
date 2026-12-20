use std::{
    cell::Cell,
    rc::{Rc, Weak},
};

use cranpose_core::{
    Applier, ApplierHost, Composer, ConcreteApplierHost, DefaultScheduler, Key, MemoryApplier,
    Node, NodeDisposal, NodeError, NodeId, Phase, RecomposeOptions, Runtime, SlotTable, SlotsHost,
    remember, scheduler_ref, with_key,
};

struct DropCount(Rc<Cell<usize>>);

impl Node for DropCount {}

impl Drop for DropCount {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

struct CascadeOnDrop {
    host: Weak<ConcreteApplierHost<MemoryApplier>>,
    child: (NodeId, u32),
    drops: Rc<Cell<usize>>,
}

impl Node for CascadeOnDrop {}

impl Drop for CascadeOnDrop {
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
        if let Some(host) = self.host.upgrade() {
            let _ = host.dispose_nodes(NodeDisposal::new(vec![self.child]));
        }
    }
}

struct CascadingNodes {
    trigger: (NodeId, u32),
    trigger_drops: Rc<Cell<usize>>,
    child_drops: Rc<Cell<usize>>,
}

fn cascading_nodes(host: &Rc<ConcreteApplierHost<MemoryApplier>>) -> CascadingNodes {
    let child_drops = Rc::new(Cell::new(0));
    let trigger_drops = Rc::new(Cell::new(0));
    let mut applier = host.borrow_typed();
    let child = applier.create(Box::new(DropCount(Rc::clone(&child_drops))));
    let child_generation = applier.node_generation(child);
    let trigger = applier.create(Box::new(CascadeOnDrop {
        host: Rc::downgrade(host),
        child: (child, child_generation),
        drops: Rc::clone(&trigger_drops),
    }));
    CascadingNodes {
        trigger: (trigger, applier.node_generation(trigger)),
        trigger_drops,
        child_drops,
    }
}

fn assert_cascade_released(nodes: &CascadingNodes) {
    assert_eq!(nodes.trigger_drops.get(), 1, "trigger resource drops once");
    assert_eq!(nodes.child_drops.get(), 1, "cascaded resource drops once");
}

fn assert_deferred_disposal<G>(
    host: &ConcreteApplierHost<MemoryApplier>,
    nodes: &CascadingNodes,
    guard: G,
) {
    host.dispose_nodes(NodeDisposal::new(vec![nodes.trigger]))
        .expect("queue trigger disposal");
    assert_eq!(nodes.trigger_drops.get(), 0);
    assert_eq!(nodes.child_drops.get(), 0);
    drop(guard);
    assert_cascade_released(nodes);
}

#[test]
fn nested_disposal_waits_for_dynamic_applier_borrow_to_end() {
    let host = Rc::new(ConcreteApplierHost::new(MemoryApplier::new()));
    let nodes = cascading_nodes(&host);

    assert_deferred_disposal(&host, &nodes, host.borrow_dyn());
}

#[test]
fn nested_disposal_waits_for_typed_applier_borrow_to_end() {
    let host = Rc::new(ConcreteApplierHost::new(MemoryApplier::new()));
    let nodes = cascading_nodes(&host);

    assert_deferred_disposal(&host, &nodes, host.borrow_typed());
}

#[test]
fn nested_disposal_waits_for_try_borrowed_applier_to_end() {
    let host = Rc::new(ConcreteApplierHost::new(MemoryApplier::new()));
    let nodes = cascading_nodes(&host);

    assert_deferred_disposal(
        &host,
        &nodes,
        host.try_borrow_typed()
            .expect("acquire typed applier borrow"),
    );
}

#[test]
fn direct_disposal_without_an_outstanding_borrow_releases_resources() {
    let host = Rc::new(ConcreteApplierHost::new(MemoryApplier::new()));
    let nodes = cascading_nodes(&host);

    host.dispose_nodes(NodeDisposal::new(vec![nodes.trigger]))
        .expect("dispose node without an outstanding borrow");

    assert_cascade_released(&nodes);
}

#[test]
fn deferred_disposal_preserves_a_new_node_that_reuses_the_same_id() {
    let host = ConcreteApplierHost::new(MemoryApplier::new());
    let first_drops = Rc::new(Cell::new(0));
    let replacement_drops = Rc::new(Cell::new(0));
    let mut applier = host.borrow_typed();
    let first = applier.create(Box::new(DropCount(Rc::clone(&first_drops))));
    let generation = applier.node_generation(first);
    host.dispose_nodes(NodeDisposal::new(vec![(first, generation)]))
        .expect("defer first node disposal");
    applier.remove(first).expect("remove the old node");
    let replacement = applier
        .insert_recycled_node_or_create(first, Box::new(DropCount(Rc::clone(&replacement_drops))))
        .id;
    assert_eq!(first, replacement, "fixture reuses the freed ID");
    drop(applier);

    assert_eq!(first_drops.get(), 1);
    assert_eq!(replacement_drops.get(), 0);
    assert!(host.borrow_typed().get_mut(replacement).is_ok());
}

struct RetryApplier {
    inner: MemoryApplier,
    fail_disposal: Rc<Cell<bool>>,
}

impl Applier for RetryApplier {
    fn create(&mut self, node: Box<dyn Node>) -> NodeId {
        self.inner.create(node)
    }

    fn get_mut(&mut self, id: NodeId) -> Result<&mut dyn Node, NodeError> {
        if self.fail_disposal.get() {
            return Err(NodeError::TypeMismatch {
                id,
                expected: "retry gate is closed",
            });
        }
        self.inner.get_mut(id)
    }

    fn remove(&mut self, id: NodeId) -> Result<(), NodeError> {
        if self.fail_disposal.get() {
            return Err(NodeError::TypeMismatch {
                id,
                expected: "retry gate is closed",
            });
        }
        self.inner.remove(id)
    }

    fn node_generation(&self, id: NodeId) -> u32 {
        self.inner.node_generation(id)
    }

    fn get_ref(&self, id: NodeId) -> Result<&dyn Node, NodeError> {
        self.inner.get_ref(id)
    }
}

struct RememberedResource(Rc<Cell<usize>>);

impl Drop for RememberedResource {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

struct UnmountCount(Rc<Cell<usize>>);

impl Node for UnmountCount {
    fn unmount(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

struct RetainedHostFixture {
    composer: Composer,
    secondary_slots: Rc<SlotsHost>,
    host: Rc<ConcreteApplierHost<RetryApplier>>,
    runtime: Runtime,
    fail_disposal: Rc<Cell<bool>>,
    resource_drops: Rc<Cell<usize>>,
    unmounts: Rc<Cell<usize>>,
    retained_node: NodeId,
}

fn retained_host_fixture() -> RetainedHostFixture {
    const BRANCH_KEY: u64 = 0x5ec0;

    let fail_disposal = Rc::new(Cell::new(false));
    let host = Rc::new(ConcreteApplierHost::new(RetryApplier {
        inner: MemoryApplier::new(),
        fail_disposal: Rc::clone(&fail_disposal),
    }));
    let root_slots = Rc::new(SlotsHost::new(SlotTable::default()));
    let secondary_slots = Rc::new(SlotsHost::new(SlotTable::default()));
    let applier: Rc<dyn ApplierHost> = Rc::<ConcreteApplierHost<RetryApplier>>::clone(&host);
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let composer = Composer::new(root_slots, applier, runtime.handle(), None);
    composer.enter_phase(Phase::Measure);

    let resource_drops = Rc::new(Cell::new(0));
    let unmounts = Rc::new(Cell::new(0));
    let emitted_node = Rc::new(Cell::new(None));
    let subcompose = |show_branch: bool| {
        let resource_drops = Rc::clone(&resource_drops);
        let unmounts = Rc::clone(&unmounts);
        let emitted_node = Rc::clone(&emitted_node);
        composer
            .subcompose_slot(&secondary_slots, None, |composer| {
                if show_branch {
                    composer.cranpose_with_reuse(
                        Key(BRANCH_KEY),
                        RecomposeOptions::default(),
                        |composer| {
                            let _resource = composer
                                .remember(|| RememberedResource(Rc::clone(&resource_drops)));
                            emitted_node.set(Some(
                                composer.emit_node(|| UnmountCount(Rc::clone(&unmounts))),
                            ));
                        },
                    );
                }
            })
            .expect("subcompose retained branch");
    };

    subcompose(true);
    let retained_node = emitted_node.get().expect("branch emits a node");
    subcompose(false);

    RetainedHostFixture {
        composer,
        secondary_slots,
        host,
        runtime,
        fail_disposal,
        resource_drops,
        unmounts,
        retained_node,
    }
}

#[test]
fn failed_retained_host_reset_keeps_owned_disposal_for_retry() {
    let fixture = retained_host_fixture();
    let RetainedHostFixture {
        composer: _composer,
        secondary_slots,
        host,
        runtime: _runtime,
        fail_disposal,
        resource_drops,
        unmounts,
        retained_node,
    } = fixture;

    assert_eq!(resource_drops.get(), 0);
    assert_eq!(unmounts.get(), 0);

    fail_disposal.set(true);
    assert!(secondary_slots.reset().is_err());
    assert_eq!(
        resource_drops.get(),
        0,
        "failed disposal keeps remembered state"
    );
    assert_eq!(
        unmounts.get(),
        0,
        "failed disposal has not unmounted the node"
    );
    assert!(host.borrow_typed().inner.get_mut(retained_node).is_ok());

    assert!(
        secondary_slots.reset().is_err(),
        "a retry must still report failure"
    );
    assert_eq!(
        resource_drops.get(),
        0,
        "repeated failure keeps state alive"
    );
    assert_eq!(unmounts.get(), 0, "repeated failure does not unmount");

    fail_disposal.set(false);
    secondary_slots
        .reset()
        .expect("reset retries queued disposal");
    assert_eq!(resource_drops.get(), 1, "remembered state releases once");
    assert_eq!(unmounts.get(), 1, "retained node unmounts once");
    assert!(host.borrow_typed().inner.get_mut(retained_node).is_err());
}

#[test]
fn failed_host_extraction_preserves_disposal_ownership_for_retry() {
    let RetainedHostFixture {
        composer,
        secondary_slots,
        host,
        runtime: _runtime,
        fail_disposal,
        resource_drops,
        unmounts,
        retained_node,
    } = retained_host_fixture();
    fail_disposal.set(true);
    assert!(secondary_slots.reset().is_err());
    drop(composer);
    drop(secondary_slots);

    let host = Rc::try_unwrap(host)
        .unwrap_or_else(|_| panic!("fixture left outstanding applier references"));
    let Err((host, error)) = host.try_into_inner() else {
        panic!("extraction must report the queued disposal failure");
    };
    assert!(matches!(error, NodeError::TypeMismatch { .. }));
    assert_eq!(
        resource_drops.get(),
        0,
        "failed extraction keeps remembered state"
    );
    assert_eq!(
        unmounts.get(),
        0,
        "failed extraction leaves the node mounted"
    );
    assert!(host.borrow_typed().inner.get_mut(retained_node).is_ok());

    fail_disposal.set(false);
    let mut applier = match host.try_into_inner() {
        Ok(applier) => applier,
        Err((_, error)) => panic!("disposal retry failed: {error}"),
    };
    assert_eq!(
        resource_drops.get(),
        1,
        "successful extraction releases state once"
    );
    assert_eq!(unmounts.get(), 1, "successful extraction unmounts once");
    assert!(applier.inner.get_mut(retained_node).is_err());
}

#[derive(Clone, Copy)]
enum DetachDepth {
    TopLevel,
    Nested,
}

struct RetryDetachFixture {
    fail_disposal: Rc<Cell<bool>>,
    host: Rc<ConcreteApplierHost<RetryApplier>>,
    secondary_slots: Rc<SlotsHost>,
    composer: Composer,
    drops: [Rc<Cell<usize>>; 2],
    unmounts: [Rc<Cell<usize>>; 2],
    nodes: [NodeId; 2],
}

fn emit_tracked_pair(
    composer: &Composer,
    keys: [&str; 2],
    drops: &[Rc<Cell<usize>>; 2],
    unmounts: &[Rc<Cell<usize>>; 2],
    nodes: &[Rc<Cell<Option<NodeId>>>; 2],
) {
    for idx in 0..2 {
        with_key(&keys[idx], || {
            let _res = remember(|| RememberedResource(Rc::clone(&drops[idx])));
            nodes[idx].set(Some(
                composer.emit_node(|| UnmountCount(Rc::clone(&unmounts[idx]))),
            ));
        });
    }
}

fn emit_wide_values(key: &str) {
    with_key(&key, || {
        for i in 0..24usize {
            with_key(&i, || {
                remember(|| i);
            });
        }
    });
}

fn setup_retry_detach_fixture(depth: DetachDepth) -> RetryDetachFixture {
    let fail_disposal = Rc::new(Cell::new(false));
    let host = Rc::new(ConcreteApplierHost::new(RetryApplier {
        inner: MemoryApplier::new(),
        fail_disposal: Rc::clone(&fail_disposal),
    }));
    let root_slots = Rc::new(SlotsHost::new(SlotTable::default()));
    let secondary_slots = Rc::new(SlotsHost::new(SlotTable::default()));
    let applier: Rc<dyn ApplierHost> = Rc::<ConcreteApplierHost<RetryApplier>>::clone(&host);
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let composer = Composer::new(root_slots, applier, runtime.handle(), None);

    let drops = [Rc::new(Cell::new(0usize)), Rc::new(Cell::new(0usize))];
    let unmounts = [Rc::new(Cell::new(0usize)), Rc::new(Cell::new(0usize))];
    let nodes = [Rc::new(Cell::new(None)), Rc::new(Cell::new(None))];

    let drops_c = [Rc::clone(&drops[0]), Rc::clone(&drops[1])];
    let unmounts_c = [Rc::clone(&unmounts[0]), Rc::clone(&unmounts[1])];
    let nodes_c = [Rc::clone(&nodes[0]), Rc::clone(&nodes[1])];
    composer
        .subcompose_in(&secondary_slots, None, move |composer| match depth {
            DetachDepth::Nested => {
                with_key(&"container", || {
                    emit_tracked_pair(
                        composer,
                        ["child-1", "child-2"],
                        &drops_c,
                        &unmounts_c,
                        &nodes_c,
                    );
                });
            }
            DetachDepth::TopLevel => {
                emit_tracked_pair(
                    composer,
                    ["old-1", "old-2"],
                    &drops_c,
                    &unmounts_c,
                    &nodes_c,
                );
            }
        })
        .expect("initial subcompose_in");

    let node_ids = [
        nodes[0].get().expect("first node"),
        nodes[1].get().expect("second node"),
    ];
    for idx in 0..2 {
        assert_eq!(unmounts[idx].get(), 0, "node stays mounted initially");
        assert_eq!(drops[idx].get(), 0, "resource stays alive initially");
    }
    RetryDetachFixture {
        fail_disposal,
        host,
        secondary_slots,
        composer,
        drops,
        unmounts,
        nodes: node_ids,
    }
}

fn run_failed_detach_pass(fx: &RetryDetachFixture, body: impl Fn()) {
    fx.fail_disposal.set(true);
    let err = fx
        .composer
        .subcompose_in(&fx.secondary_slots, None, |_| body())
        .expect_err("failed applier get_mut must report detach failure");
    assert!(
        matches!(err, NodeError::TypeMismatch { .. }),
        "unexpected error: {err:?}"
    );
    for idx in 0..2 {
        assert_eq!(fx.unmounts[idx].get(), 0, "failed detach must not unmount");
        assert_eq!(fx.drops[idx].get(), 0, "failed detach must keep resource");
        assert!(
            fx.host.borrow_typed().inner.get_mut(fx.nodes[idx]).is_ok(),
            "old node remains in applier until retry"
        );
    }
}

fn assert_retry_disposes_both(fx: RetryDetachFixture, body: impl Fn()) {
    fx.fail_disposal.set(false);
    fx.composer
        .subcompose_in(&fx.secondary_slots, None, |_| body())
        .expect("retry subcompose_in succeeds");
    for idx in 0..2 {
        assert_eq!(fx.unmounts[idx].get(), 1, "old node must unmount once");
        assert_eq!(fx.drops[idx].get(), 1, "old resource must drop once");
        assert!(
            fx.host.borrow_typed().inner.get_mut(fx.nodes[idx]).is_err(),
            "old node id must disappear after disposal"
        );
    }
    let table = fx
        .secondary_slots
        .into_table()
        .expect("extract secondary table");
    let stats = table.debug_stats();
    assert_eq!(
        stats.detached_anchor_count, 0,
        "detached anchor count must return to baseline"
    );
    assert_eq!(
        stats.detached_payload_anchor_count, 0,
        "detached payload anchor count must return to baseline"
    );
}

#[test]
fn failed_top_level_detach_keeps_disposal_ownership_for_retry() {
    let fx = setup_retry_detach_fixture(DetachDepth::TopLevel);
    run_failed_detach_pass(&fx, || emit_wide_values("wide-replacement"));
    assert_retry_disposes_both(fx, || emit_wide_values("wide-replacement"));
}

#[test]
fn failed_nested_group_detach_keeps_disposal_ownership_for_retry() {
    let fx = setup_retry_detach_fixture(DetachDepth::Nested);
    let body = || with_key(&"container", || emit_wide_values("nested-replacement"));
    run_failed_detach_pass(&fx, body);
    assert_retry_disposes_both(fx, body);
}

#[test]
fn dropping_host_after_failed_detach_disposes_pending_subtrees() {
    let fx = setup_retry_detach_fixture(DetachDepth::TopLevel);
    run_failed_detach_pass(&fx, || emit_wide_values("wide-replacement"));
    fx.fail_disposal.set(false);
    let RetryDetachFixture {
        host,
        secondary_slots,
        drops,
        unmounts,
        nodes,
        ..
    } = fx;
    drop(secondary_slots);
    for idx in 0..2 {
        assert_eq!(
            drops[idx].get(),
            1,
            "host drop must drop pending resource once"
        );
        assert_eq!(
            unmounts[idx].get(),
            1,
            "host drop must unmount pending node once"
        );
        assert!(
            host.borrow_typed().inner.get_mut(nodes[idx]).is_err(),
            "old node must disappear when host drops"
        );
    }
}
