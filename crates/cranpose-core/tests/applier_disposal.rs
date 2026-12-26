use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use cranpose_core::{
    Applier, ApplierHandle, ApplierHost, CapturedCompositionContext, Composer, ConcreteApplierHost,
    DefaultScheduler, Key, MemoryApplier, Node, NodeDisposal, NodeError, NodeId, Phase,
    RecomposeOptions, Runtime, SlotTable, SlotsHandle, SlotsHost, remember, scheduler_ref,
    with_key,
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

#[derive(Default)]
pub(super) struct RetryGate {
    fail_all: Cell<bool>,
    fail_get_mut: RefCell<Vec<NodeId>>,
    fail_remove: RefCell<Vec<NodeId>>,
}

impl RetryGate {
    fn close_all(&self) {
        self.fail_all.set(true);
    }

    pub(super) fn fail_get_mut_id(&self, id: NodeId) {
        self.fail_get_mut.borrow_mut().push(id);
    }

    pub(super) fn fail_remove_id(&self, id: NodeId) {
        self.fail_remove.borrow_mut().push(id);
    }

    pub(super) fn open_all(&self) {
        self.fail_all.set(false);
        self.fail_get_mut.borrow_mut().clear();
        self.fail_remove.borrow_mut().clear();
    }
}

pub(super) struct RetryApplier {
    pub(super) inner: MemoryApplier,
    gate: Rc<RetryGate>,
}

impl RetryApplier {
    pub(super) fn new(gate: Rc<RetryGate>) -> Self {
        Self {
            inner: MemoryApplier::new(),
            gate,
        }
    }
}

impl Applier for RetryApplier {
    fn create(&mut self, node: Box<dyn Node>) -> NodeId {
        self.inner.create(node)
    }

    fn get_mut(&mut self, id: NodeId) -> Result<&mut dyn Node, NodeError> {
        if self.gate.fail_all.get() || self.gate.fail_get_mut.borrow().contains(&id) {
            return Err(NodeError::TypeMismatch {
                id,
                expected: "retry gate is closed",
            });
        }
        self.inner.get_mut(id)
    }

    fn remove(&mut self, id: NodeId) -> Result<(), NodeError> {
        if self.gate.fail_all.get() || self.gate.fail_remove.borrow().contains(&id) {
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

struct TrackedTreeNode {
    parent: Option<NodeId>,
    children: Vec<NodeId>,
    unmounts: Rc<Cell<usize>>,
    drops: Rc<Cell<usize>>,
}

impl TrackedTreeNode {
    fn new(unmounts: Rc<Cell<usize>>, drops: Rc<Cell<usize>>) -> Self {
        Self {
            parent: None,
            children: Vec::new(),
            unmounts,
            drops,
        }
    }
}

impl Drop for TrackedTreeNode {
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
    }
}

impl Node for TrackedTreeNode {
    fn insert_child(&mut self, child: NodeId) -> bool {
        if self.children.contains(&child) {
            return false;
        }
        self.children.push(child);
        true
    }

    fn remove_child(&mut self, child: NodeId) -> bool {
        let before = self.children.len();
        self.children.retain(|&id| id != child);
        self.children.len() != before
    }

    fn parent(&self) -> Option<NodeId> {
        self.parent
    }

    fn on_attached_to_parent(&mut self, parent: NodeId) {
        self.parent = Some(parent);
    }

    fn on_removed_from_parent(&mut self) {
        self.parent = None;
    }

    fn unmount(&mut self) {
        self.unmounts.set(self.unmounts.get() + 1);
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
    gate: Rc<RetryGate>,
    resource_drops: Rc<Cell<usize>>,
    unmounts: Rc<Cell<usize>>,
    retained_node: NodeId,
}

fn retained_host_fixture() -> RetainedHostFixture {
    const BRANCH_KEY: u64 = 0x5ec0;

    let gate = Rc::new(RetryGate::default());
    let host = Rc::new(ConcreteApplierHost::new(RetryApplier::new(Rc::clone(
        &gate,
    ))));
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
        gate,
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
        gate,
        resource_drops,
        unmounts,
        retained_node,
    } = fixture;

    assert_eq!(resource_drops.get(), 0);
    assert_eq!(unmounts.get(), 0);

    gate.close_all();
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

    gate.open_all();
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
        gate,
        resource_drops,
        unmounts,
        retained_node,
    } = retained_host_fixture();
    gate.close_all();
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

    gate.open_all();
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
    gate: Rc<RetryGate>,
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
    let gate = Rc::new(RetryGate::default());
    let host = Rc::new(ConcreteApplierHost::new(RetryApplier::new(Rc::clone(
        &gate,
    ))));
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
        gate,
        host,
        secondary_slots,
        composer,
        drops,
        unmounts,
        nodes: node_ids,
    }
}

fn run_failed_detach_pass(fx: &RetryDetachFixture, body: impl Fn()) {
    fx.gate.close_all();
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
    fx.gate.open_all();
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
    fx.gate.open_all();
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

struct ReplacementNodeState {
    unmounts: Rc<Cell<usize>>,
    drops: Rc<Cell<usize>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExistingNode {
    Present,
    AlreadyRemoved,
}

fn replace_recycled_node(
    host: &ConcreteApplierHost<RetryApplier>,
    target_id: NodeId,
    existing: ExistingNode,
) -> ReplacementNodeState {
    let unmounts = Rc::new(Cell::new(0usize));
    let drops = Rc::new(Cell::new(0usize));
    let mut applier = host.borrow_typed();
    if existing == ExistingNode::Present {
        applier.inner.remove(target_id).expect("remove old node");
    }
    let reused = applier
        .inner
        .insert_recycled_node_or_create(
            target_id,
            Box::new(TrackedTreeNode::new(
                Rc::clone(&unmounts),
                Rc::clone(&drops),
            )),
        )
        .id;
    assert_eq!(
        reused, target_id,
        "replacement must reuse the freed node id"
    );
    ReplacementNodeState { unmounts, drops }
}

fn assert_secondary_host_clean(secondary_slots: Rc<SlotsHost>) {
    let table = secondary_slots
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
fn partial_batch_detach_failure_retains_earlier_sibling_disposal_for_retry() {
    let fx = setup_retry_detach_fixture(DetachDepth::TopLevel);
    // Only fail get_mut on the SECOND sibling so the FIRST sibling succeeds in
    // `dispose_detached_subtree_with_attempt` before `?` unwinds `ComposerCore`.
    fx.gate.fail_get_mut_id(fx.nodes[1]);
    let err = fx
        .composer
        .subcompose_in(&fx.secondary_slots, None, |_| {
            emit_wide_values("wide-replacement");
        })
        .expect_err("second sibling failure must abort detach pass");
    assert!(
        matches!(err, NodeError::TypeMismatch { id, .. } if id == fx.nodes[1]),
        "unexpected error: {err:?}"
    );
    for idx in 0..2 {
        assert_eq!(
            fx.unmounts[idx].get(),
            0,
            "partial batch failure must not unmount sibling {idx}"
        );
        assert_eq!(
            fx.drops[idx].get(),
            0,
            "partial batch failure must keep resource alive for sibling {idx}"
        );
        assert!(
            fx.host.borrow_typed().inner.get_mut(fx.nodes[idx]).is_ok(),
            "partial batch failure must leave sibling {idx} in applier until retry"
        );
    }

    fx.gate.open_all();
    assert_retry_disposes_both(fx, || emit_wide_values("wide-replacement"));
}

#[test]
fn reused_node_id_survives_pending_detach_retry() {
    let fx = setup_retry_detach_fixture(DetachDepth::TopLevel);
    run_failed_detach_pass(&fx, || emit_wide_values("wide-replacement"));
    fx.gate.open_all();

    let replacement = replace_recycled_node(&fx.host, fx.nodes[0], ExistingNode::Present);

    fx.composer
        .subcompose_in(&fx.secondary_slots, None, |_| {
            emit_wide_values("wide-replacement");
        })
        .expect("retry pass succeeds with replacement node present");

    assert_eq!(
        replacement.unmounts.get(),
        0,
        "replacement node at reused id must not be unmounted"
    );
    assert_eq!(
        replacement.drops.get(),
        0,
        "replacement node at reused id must not be dropped"
    );
    assert!(
        fx.host.borrow_typed().inner.get_mut(fx.nodes[0]).is_ok(),
        "replacement node must remain live in applier"
    );
    assert_eq!(
        fx.drops[0].get(),
        1,
        "first detached resource still drops once"
    );
    assert_eq!(
        fx.unmounts[1].get(),
        1,
        "second detached node unmounts once"
    );
    assert_eq!(fx.drops[1].get(), 1, "second detached resource drops once");
    assert!(
        fx.host.borrow_typed().inner.get_mut(fx.nodes[1]).is_err(),
        "second detached node must be removed"
    );
    assert_secondary_host_clean(fx.secondary_slots);
}

#[test]
fn reused_node_id_survives_retained_route_detach_retry() {
    const RETAINED_KEY: u64 = 0x5ec1;

    let gate = Rc::new(RetryGate::default());
    let host = Rc::new(ConcreteApplierHost::new(RetryApplier::new(Rc::clone(
        &gate,
    ))));
    let root_slots = Rc::new(SlotsHost::new(SlotTable::default()));
    let secondary_slots = Rc::new(SlotsHost::new(SlotTable::default()));
    let applier: Rc<dyn ApplierHost> = Rc::<ConcreteApplierHost<RetryApplier>>::clone(&host);
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let composer = Composer::new(root_slots, applier, runtime.handle(), None);

    let parent_id = Rc::new(Cell::new(None::<NodeId>));
    let child_id = Rc::new(Cell::new(None::<NodeId>));
    let parent_unmounts = Rc::new(Cell::new(0usize));
    let parent_drops = Rc::new(Cell::new(0usize));
    let child_unmounts = Rc::new(Cell::new(0usize));
    let child_drops = Rc::new(Cell::new(0usize));

    let subcompose = |show_child: bool| {
        let parent_id = Rc::clone(&parent_id);
        let child_id = Rc::clone(&child_id);
        let parent_unmounts = Rc::clone(&parent_unmounts);
        let parent_drops = Rc::clone(&parent_drops);
        let child_unmounts = Rc::clone(&child_unmounts);
        let child_drops = Rc::clone(&child_drops);
        composer.subcompose_in(&secondary_slots, None, move |composer| {
            let pid =
                composer.emit_node(move || TrackedTreeNode::new(parent_unmounts, parent_drops));
            parent_id.set(Some(pid));
            composer.push_parent(pid);
            if show_child {
                composer.cranpose_with_reuse(
                    Key(RETAINED_KEY),
                    RecomposeOptions::default(),
                    |composer| {
                        let cid = composer
                            .emit_node(move || TrackedTreeNode::new(child_unmounts, child_drops));
                        child_id.set(Some(cid));
                    },
                );
            }
            composer.pop_parent();
        })
    };

    subcompose(true).expect("initial retained render");
    let pid = parent_id.get().expect("parent node");
    let cid = child_id.get().expect("retained child node");
    assert_eq!(
        host.borrow_typed()
            .inner
            .get_mut(cid)
            .expect("child live")
            .parent(),
        Some(pid),
        "retained child starts attached to parent"
    );

    // Fail get_mut on the retained child during detach so the retained route is queued for retry.
    gate.fail_get_mut_id(cid);
    let err = subcompose(false).expect_err("failing get_mut must fail retained detach");
    assert!(matches!(err, NodeError::TypeMismatch { id, .. } if id == cid));
    gate.open_all();

    // Remove the old child externally and reuse its exact ID for a new live child attached to parent.
    let repl_unmounts = Rc::new(Cell::new(0usize));
    let repl_drops = Rc::new(Cell::new(0usize));
    {
        let mut applier = host.borrow_typed();
        assert!(
            applier
                .inner
                .get_mut(pid)
                .expect("parent live")
                .remove_child(cid)
        );
        applier.inner.remove(cid).expect("remove old child");
        let mut replacement =
            TrackedTreeNode::new(Rc::clone(&repl_unmounts), Rc::clone(&repl_drops));
        replacement.on_attached_to_parent(pid);
        let reused = applier
            .inner
            .insert_recycled_node_or_create(cid, Box::new(replacement))
            .id;
        assert_eq!(reused, cid, "replacement child must reuse old child id");
        applier
            .inner
            .get_mut(pid)
            .expect("parent live")
            .insert_child(reused);
    }

    subcompose(false).expect("retained route retry succeeds");
    assert_eq!(repl_unmounts.get(), 0, "replacement child must not unmount");
    assert_eq!(repl_drops.get(), 0, "replacement child must not drop");
    let mut applier = host.borrow_typed();
    assert_eq!(
        applier
            .inner
            .get_mut(cid)
            .expect("replacement live")
            .parent(),
        Some(pid),
        "replacement child at reused id must stay attached to its parent"
    );
}

#[test]
fn remove_failure_after_unmount_preserves_per_root_progress_and_skips_reunmount() {
    let gate = Rc::new(RetryGate::default());
    let host = Rc::new(ConcreteApplierHost::new(RetryApplier::new(Rc::clone(
        &gate,
    ))));
    let root_slots = Rc::new(SlotsHost::new(SlotTable::default()));
    let secondary_slots = Rc::new(SlotsHost::new(SlotTable::default()));
    let applier: Rc<dyn ApplierHost> = Rc::<ConcreteApplierHost<RetryApplier>>::clone(&host);
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let composer = Composer::new(root_slots, applier, runtime.handle(), None);

    let res_drops = Rc::new(Cell::new(0usize));
    let unmounts = [Rc::new(Cell::new(0usize)), Rc::new(Cell::new(0usize))];
    let nodes = [Rc::new(Cell::new(None)), Rc::new(Cell::new(None))];

    let res_c = Rc::clone(&res_drops);
    let unmounts_c = [Rc::clone(&unmounts[0]), Rc::clone(&unmounts[1])];
    let nodes_c = [Rc::clone(&nodes[0]), Rc::clone(&nodes[1])];
    composer
        .subcompose_in(&secondary_slots, None, move |composer| {
            // One detached subtree containing TWO root nodes + one remembered resource.
            with_key(&"two-root-subtree", || {
                let _res = remember(|| RememberedResource(Rc::clone(&res_c)));
                nodes_c[0].set(Some(
                    composer.emit_node(|| UnmountCount(Rc::clone(&unmounts_c[0]))),
                ));
                nodes_c[1].set(Some(
                    composer.emit_node(|| UnmountCount(Rc::clone(&unmounts_c[1]))),
                ));
            });
        })
        .expect("initial two-root pass");

    let n0 = nodes[0].get().expect("first root node");
    let n1 = nodes[1].get().expect("second root node");

    // Allow n0 unmount+remove and n1 unmount, then fail ONLY remove(n1).
    gate.fail_remove_id(n1);
    let err = composer
        .subcompose_in(&secondary_slots, None, |_| emit_wide_values("replacement"))
        .expect_err("failing remove(n1) must report error");
    assert!(matches!(err, NodeError::TypeMismatch { id, .. } if id == n1));
    assert_eq!(unmounts[0].get(), 1, "first root unmounted once");
    assert!(
        host.borrow_typed().inner.get_mut(n0).is_err(),
        "first root removed before second root failed"
    );
    assert_eq!(
        unmounts[1].get(),
        1,
        "second root unmounted once before remove failed"
    );
    assert!(
        host.borrow_typed().inner.get_mut(n1).is_ok(),
        "second root still in applier until remove retry"
    );
    assert_eq!(
        res_drops.get(),
        0,
        "subtree resource stays alive while second root remove is pending"
    );

    // Install a replacement node at the freed ID of n0 before retrying.
    let replacement = replace_recycled_node(&host, n0, ExistingNode::AlreadyRemoved);

    gate.open_all();
    composer
        .subcompose_in(&secondary_slots, None, |_| emit_wide_values("replacement"))
        .expect("retry removes remaining second root cleanly");

    assert_eq!(
        replacement.unmounts.get(),
        0,
        "replacement at already-removed root id must not be unmounted"
    );
    assert_eq!(
        replacement.drops.get(),
        0,
        "replacement at already-removed root id must not be removed"
    );
    assert!(
        host.borrow_typed().inner.get_mut(n0).is_ok(),
        "replacement at n0 must stay live"
    );
    assert_eq!(
        unmounts[1].get(),
        1,
        "retry in RemoveOnly stage must not unmount second root a second time"
    );
    assert!(
        host.borrow_typed().inner.get_mut(n1).is_err(),
        "second root must be removed on retry"
    );
    assert_eq!(
        res_drops.get(),
        1,
        "subtree resource drops once after all roots finish"
    );
    assert_secondary_host_clean(secondary_slots);
}

struct OpenGroupFixture {
    gate: Rc<RetryGate>,
    host: Rc<ConcreteApplierHost<RetryApplier>>,
    subcompose: cranpose_core::SubcomposeState,
    slot_id: cranpose_core::SlotId,
    secondary_slots: Rc<SlotsHost>,
    composer: Composer,
    child_drops: Rc<Cell<usize>>,
    child_unmounts: Rc<Cell<usize>>,
    cid: NodeId,
}

fn setup_open_group_finalize_fixture(outer_key: Key, inner_key: Key) -> OpenGroupFixture {
    let gate = Rc::new(RetryGate::default());
    let host = Rc::new(ConcreteApplierHost::new(RetryApplier::new(Rc::clone(
        &gate,
    ))));
    let root_slots = Rc::new(SlotsHost::new(SlotTable::default()));
    let mut subcompose = cranpose_core::SubcomposeState::default();
    let slot_id = cranpose_core::SlotId::new(1);
    let secondary_slots = subcompose.get_or_create_slots(slot_id);
    let applier: Rc<dyn ApplierHost> = Rc::<ConcreteApplierHost<RetryApplier>>::clone(&host);
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let composer = Composer::new(root_slots, applier, runtime.handle(), None);

    let child_drops = Rc::new(Cell::new(0usize));
    let child_unmounts = Rc::new(Cell::new(0usize));
    let child_node = Rc::new(Cell::new(None));

    let drops_c = Rc::clone(&child_drops);
    let unmounts_c = Rc::clone(&child_unmounts);
    let node_c = Rc::clone(&child_node);
    composer
        .subcompose_in(&secondary_slots, None, move |composer| {
            composer.with_group(outer_key, |composer| {
                composer.with_group(inner_key, |composer| {
                    with_key(&"open-child", || {
                        let _res = remember(|| RememberedResource(Rc::clone(&drops_c)));
                        node_c.set(Some(
                            composer.emit_node(|| UnmountCount(Rc::clone(&unmounts_c))),
                        ));
                    });
                });
            });
        })
        .expect("initial pass");
    let cid = child_node.get().expect("child node");
    OpenGroupFixture {
        gate,
        host,
        subcompose,
        slot_id,
        secondary_slots,
        composer,
        child_drops,
        child_unmounts,
        cid,
    }
}

#[test]
fn abandoned_open_group_finalize_failure_auto_abandons_via_pass_guard_and_retries_cleanly() {
    const OUTER_KEY: Key = Key(0xAB00);
    const INNER_KEY: Key = Key(0xAB01);

    let fx = setup_open_group_finalize_fixture(OUTER_KEY, INNER_KEY);

    // Leave BOTH OUTER_KEY and INNER_KEY open so `finish_pass` fails on remove(cid)
    // inside INNER_KEY while OUTER_KEY is still on `group_stack`. `SlotHostPassGuard::drop`
    // must automatically abandon the active pass and clear the stale OUTER_KEY frame.
    fx.gate.fail_remove_id(fx.cid);
    let err = fx
        .composer
        .subcompose_in(&fx.secondary_slots, None, |composer| {
            let outer = composer.__open_composable_group(OUTER_KEY);
            let inner = composer.__open_composable_group(INNER_KEY);
            std::mem::forget(inner);
            std::mem::forget(outer);
        })
        .expect_err("finalize remove failure must bubble out of subcompose_in");
    assert!(matches!(err, NodeError::TypeMismatch { id, .. } if id == fx.cid));
    assert_eq!(
        fx.child_unmounts.get(),
        1,
        "child unmounted once before remove failed"
    );
    assert_eq!(
        fx.child_drops.get(),
        0,
        "child resource kept alive while remove pending"
    );
    assert!(fx.host.borrow_typed().inner.get_mut(fx.cid).is_ok());

    fx.gate.open_all();
    let fresh_node = Rc::new(Cell::new(None));
    let fresh_c = Rc::clone(&fresh_node);
    fx.composer
        .subcompose_in(&fx.secondary_slots, None, move |composer| {
            composer.with_group(OUTER_KEY, |composer| {
                fresh_c.set(Some(
                    composer.emit_node(|| UnmountCount(Rc::new(Cell::new(0)))),
                ));
            });
        })
        .expect("next pass runs cleanly after SlotHostPassGuard auto-abandon");

    let groups = fx
        .subcompose
        .debug_slot_table_groups_for_slot(fx.slot_id)
        .expect("secondary slot groups");
    assert_eq!(
        groups.len(),
        1,
        "auto-abandon must clear the stale outer frame so next pass writes a single root group"
    );
    assert_eq!(
        groups[0].1, OUTER_KEY,
        "single root group must be OUTER_KEY"
    );
    let fresh_id = fresh_node.get().expect("fresh node emitted on retry pass");
    assert!(fx.host.borrow_typed().inner.get_mut(fresh_id).is_ok());
    assert_eq!(
        fx.child_unmounts.get(),
        1,
        "retry must remove without re-unmounting child"
    );
    assert_eq!(
        fx.child_drops.get(),
        1,
        "child resource drops once after removal"
    );
    assert!(fx.host.borrow_typed().inner.get_mut(fx.cid).is_err());
    fx.secondary_slots
        .reset()
        .expect("reset succeeds cleanly after auto-abandoned finalize retry");
}
#[test]
fn open_frame_direct_node_finalize_failure_preserves_stage_and_skips_reused_id() {
    const DIRECT_PARENT_KEY: Key = Key(0xAB02);

    let gate = Rc::new(RetryGate::default());
    let host = Rc::new(ConcreteApplierHost::new(RetryApplier::new(Rc::clone(
        &gate,
    ))));
    let root_slots = Rc::new(SlotsHost::new(SlotTable::default()));
    let secondary_slots = Rc::new(SlotsHost::new(SlotTable::default()));
    let applier: Rc<dyn ApplierHost> = Rc::<ConcreteApplierHost<RetryApplier>>::clone(&host);
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let composer = Composer::new(root_slots, applier, runtime.handle(), None);

    let unmounts = [Rc::new(Cell::new(0usize)), Rc::new(Cell::new(0usize))];
    let nodes = [Rc::new(Cell::new(None)), Rc::new(Cell::new(None))];

    let unmounts_c = [Rc::clone(&unmounts[0]), Rc::clone(&unmounts[1])];
    let nodes_c = [Rc::clone(&nodes[0]), Rc::clone(&nodes[1])];
    composer
        .subcompose_in(&secondary_slots, None, move |composer| {
            composer.with_group(DIRECT_PARENT_KEY, |composer| {
                nodes_c[0].set(Some(
                    composer.emit_node(|| UnmountCount(Rc::clone(&unmounts_c[0]))),
                ));
                nodes_c[1].set(Some(
                    composer.emit_node(|| UnmountCount(Rc::clone(&unmounts_c[1]))),
                ));
            });
        })
        .expect("initial pass with two direct nodes");
    let d0 = nodes[0].get().expect("first direct node");
    let d1 = nodes[1].get().expect("second direct node");

    // Leave DIRECT_PARENT_KEY open with zero emitted direct nodes so finalize drains
    // `result.direct_nodes` = [d0, d1]: d0 removes cleanly, d1 unmounts then fails remove.
    gate.fail_remove_id(d1);
    let err = composer
        .subcompose_in(&secondary_slots, None, |composer| {
            let open = composer.__open_composable_group(DIRECT_PARENT_KEY);
            std::mem::forget(open);
        })
        .expect_err("failing remove on open-frame direct node must return error");
    assert!(matches!(err, NodeError::TypeMismatch { id, .. } if id == d1));
    assert_eq!(unmounts[0].get(), 1, "first direct node unmounted once");
    assert!(
        host.borrow_typed().inner.get_mut(d0).is_err(),
        "first direct node removed"
    );
    assert_eq!(unmounts[1].get(), 1, "second direct node unmounted once");
    assert!(
        host.borrow_typed().inner.get_mut(d1).is_ok(),
        "second direct node still in applier until retry"
    );

    // Reuse the freed ID d0 with a new live node before retrying.
    let replacement = replace_recycled_node(&host, d0, ExistingNode::AlreadyRemoved);

    gate.open_all();
    composer
        .subcompose_in(&secondary_slots, None, |composer| {
            composer.with_group(DIRECT_PARENT_KEY, |_| {});
        })
        .expect("next pass finishes pending open-frame direct node cleanly");

    assert_eq!(
        replacement.unmounts.get(),
        0,
        "replacement at reused direct node id must not unmount"
    );
    assert_eq!(
        replacement.drops.get(),
        0,
        "replacement at reused direct node id must not drop"
    );
    assert!(
        host.borrow_typed().inner.get_mut(d0).is_ok(),
        "replacement at d0 stays live"
    );
    assert_eq!(
        unmounts[1].get(),
        1,
        "retry must remove second direct node without repeating unmount"
    );
    assert!(
        host.borrow_typed().inner.get_mut(d1).is_err(),
        "second direct node removed on retry"
    );
    secondary_slots
        .reset()
        .expect("reset succeeds cleanly after direct-node finalize retry");
}

struct FailedHandleFixture {
    applier: ApplierHandle<RetryApplier>,
    runtime: Runtime,
    slots: SlotsHandle,
    root: NodeId,
    gate: Rc<RetryGate>,
    resource_drops: Rc<Cell<usize>>,
    unmounts: Rc<Cell<usize>>,
    retained_node: NodeId,
}

fn compose_retained_branch(
    composer: &Composer,
    branch_key: u64,
    resource_drops: &Rc<Cell<usize>>,
    unmounts: &Rc<Cell<usize>>,
) -> NodeId {
    composer.cranpose_with_reuse(Key(branch_key), RecomposeOptions::default(), |c| {
        let drops = Rc::clone(resource_drops);
        let _resource = c.remember(move || RememberedResource(drops));
        let unmount_count = Rc::clone(unmounts);
        c.emit_node(move || UnmountCount(unmount_count))
    })
}

fn setup_failed_handle_retained_fixture() -> FailedHandleFixture {
    const BRANCH_KEY: u64 = 0x5ec1;

    let gate = Rc::new(RetryGate::default());
    let applier = ApplierHandle::new(RetryApplier::new(Rc::clone(&gate)));
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let slots = SlotsHandle::default();
    let root = applier.borrow().create(Box::new(TrackedTreeNode::new(
        Rc::new(Cell::new(0)),
        Rc::new(Cell::new(0)),
    )));
    let ctx = CapturedCompositionContext::default();

    let resource_drops = Rc::new(Cell::new(0));
    let unmounts = Rc::new(Cell::new(0));
    let retained_node =
        Composer::subcompose_measure_slot(&applier, &runtime.handle(), &slots, root, &ctx, |c| {
            compose_retained_branch(c, BRANCH_KEY, &resource_drops, &unmounts)
        })
        .expect("initial measure subcompose populates retained branch")
        .0;

    Composer::subcompose_measure_slot(&applier, &runtime.handle(), &slots, root, &ctx, |_c| {})
        .expect("omitting branch retains subtree");

    let failing_node = applier
        .borrow()
        .create(Box::new(DropCount(Rc::new(Cell::new(0)))));
    let failing_gen = applier.borrow().node_generation(failing_node);
    gate.close_all();
    assert!(
        applier
            .dispose_nodes(NodeDisposal::new(vec![(failing_node, failing_gen)]))
            .is_err(),
        "closed gate queues pending node disposal"
    );

    FailedHandleFixture {
        applier,
        runtime,
        slots,
        root,
        gate,
        resource_drops,
        unmounts,
        retained_node,
    }
}

#[test]
fn applier_handle_failed_try_into_inner_preserves_weak_bindings_and_retained_nodes() {
    let FailedHandleFixture {
        applier,
        runtime: _runtime,
        slots,
        root: _root,
        gate,
        resource_drops,
        unmounts,
        retained_node,
    } = setup_failed_handle_retained_fixture();

    let Err((applier, err)) = applier.try_into_inner() else {
        panic!("try_into_inner must fail while pending disposal is blocked");
    };
    assert!(matches!(err, NodeError::TypeMismatch { .. }));
    assert_eq!(
        resource_drops.get(),
        0,
        "failed try_into_inner must not drop retained payloads"
    );
    assert_eq!(
        unmounts.get(),
        0,
        "failed try_into_inner must not unmount retained nodes"
    );
    assert!(
        applier.borrow().get_ref(retained_node).is_ok(),
        "retained node stays live in applier after failed try_into_inner"
    );

    gate.open_all();
    slots
        .reset()
        .expect("slots host must keep its live applier weak binding after failed try_into_inner");
    assert_eq!(
        unmounts.get(),
        1,
        "retained node must unmount through the surviving applier binding"
    );
    assert_eq!(
        resource_drops.get(),
        1,
        "remembered payload drops once after unmount"
    );
    assert!(
        applier.borrow().get_ref(retained_node).is_err(),
        "retained node must be removed from the applier"
    );

    let _inner = applier
        .try_into_inner()
        .unwrap_or_else(|(_, error)| panic!("retry try_into_inner failed: {error}"));
}

#[test]
fn applier_handle_failed_try_into_inner_allows_subcompose_restore_and_retry() {
    const BRANCH_KEY: u64 = 0x5ec1;

    let FailedHandleFixture {
        applier,
        runtime,
        slots,
        root,
        gate,
        resource_drops,
        unmounts,
        retained_node,
    } = setup_failed_handle_retained_fixture();

    let Err((applier, _err)) = applier.try_into_inner() else {
        panic!("try_into_inner must fail while pending disposal is blocked");
    };

    gate.open_all();
    let ctx = CapturedCompositionContext::default();
    let (restored_node, _) =
        Composer::subcompose_measure_slot(&applier, &runtime.handle(), &slots, root, &ctx, |c| {
            compose_retained_branch(c, BRANCH_KEY, &resource_drops, &unmounts)
        })
        .expect("subcompose_measure_slot restores retained branch without abandoning live state");

    assert_eq!(
        restored_node, retained_node,
        "retained node must be reused rather than abandoned as orphaned"
    );
    assert_eq!(
        resource_drops.get(),
        0,
        "restored branch preserves remembered payload"
    );
    assert_eq!(unmounts.get(), 0, "restored branch does not unmount");

    Composer::subcompose_measure_slot(&applier, &runtime.handle(), &slots, root, &ctx, |_c| {})
        .expect("omitting restored branch retains subtree for reset");
    slots.reset().expect("reset cleans up restored branch");
    assert_eq!(unmounts.get(), 1, "restored node unmounts once on reset");
    assert_eq!(
        resource_drops.get(),
        1,
        "restored payload drops once on reset"
    );
    assert!(
        applier.borrow().get_ref(retained_node).is_err(),
        "restored node must be removed on reset"
    );
    let _inner = applier
        .try_into_inner()
        .unwrap_or_else(|(_, error)| panic!("retry try_into_inner failed: {error}"));
}
