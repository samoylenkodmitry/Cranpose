// Integration tests verifying single-owner node transitions in `SubcomposeState`.
//
// Each test drives only public entry points (`SubcomposeState`, `Composer`,
// `MemoryApplier`) and observes node unmounts and remembered/callback drops.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{
    Applier, ApplierHost, Composer, ConcreteApplierHost, DefaultScheduler, MemoryApplier, Node,
    NodeId, Phase, Runtime, SlotId, SlotTable, SlotsHost, SubcomposeState, scheduler_ref,
};

struct UnmountProbe(Rc<Cell<usize>>);

impl Node for UnmountProbe {
    fn unmount(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

struct DropProbe(Rc<Cell<usize>>);

impl Drop for DropProbe {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

struct OwnershipHarness {
    host: Rc<ConcreteApplierHost<MemoryApplier>>,
    _runtime: Runtime,
    composer: Composer,
    state: SubcomposeState,
}

impl OwnershipHarness {
    fn new() -> Self {
        let host = Rc::new(ConcreteApplierHost::new(MemoryApplier::new()));
        let root_slots = Rc::new(SlotsHost::new(SlotTable::default()));
        let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
        let applier: Rc<dyn ApplierHost> = Rc::<ConcreteApplierHost<MemoryApplier>>::clone(&host);
        let composer = Composer::new(root_slots, applier, runtime.handle(), None);
        composer.enter_phase(Phase::Measure);
        Self {
            host,
            _runtime: runtime,
            composer,
            state: SubcomposeState::default(),
        }
    }

    fn alloc_node(&self) -> (NodeId, Rc<Cell<usize>>) {
        let unmounts = Rc::new(Cell::new(0usize));
        let id = self
            .host
            .borrow_typed()
            .create(Box::new(UnmountProbe(Rc::clone(&unmounts))));
        (id, unmounts)
    }

    fn seed_slot_composition(&mut self, slot: SlotId) -> Rc<Cell<usize>> {
        let drops = Rc::new(Cell::new(0usize));
        let slot_host = self.state.get_or_create_slots(slot);
        let drops_clone = Rc::clone(&drops);
        self.composer
            .subcompose_in(&slot_host, None, move |composer| {
                let _held = composer.remember(move || DropProbe(drops_clone));
            })
            .expect("seed slot composition");
        drops
    }

    fn seed_slot_callback(&mut self, slot: SlotId) -> Rc<Cell<usize>> {
        let drops = Rc::new(Cell::new(0usize));
        let holder = self.state.callback_holder(slot);
        let guard = DropProbe(Rc::clone(&drops));
        holder.update(move || {
            std::hint::black_box(&guard);
        });
        drops
    }
}

#[test]
fn exact_reuse_cannot_hand_out_node_that_precomposition_drain_disposes() {
    let mut harness = OwnershipHarness::new();
    let slot_a = SlotId::new(1);
    let slot_c = SlotId::new(3);
    let (node, unmounts) = harness.alloc_node();

    // Pass 1: activate node in slot A.
    harness.state.begin_pass();
    harness.state.register_active(slot_a, &[node], &[]);
    assert!(harness.state.finish_pass().nodes().is_empty());

    // Pass 2: omit slot A so node moves into the reuse pool.
    harness.state.begin_pass();
    assert!(harness.state.finish_pass().nodes().is_empty());
    assert_eq!(harness.state.reusable(), vec![node]);

    // Transition node into precomposed ownership under slot C.
    harness.state.register_precomposed(slot_c, node);

    // Pass 3: exact reuse for slot A must not hand out a node owned by slot C precomposition.
    harness.state.begin_pass();
    let exact = harness.state.take_node_from_reusables(slot_a);
    let drained = harness.state.drain_inactive_precomposed();
    assert_eq!(
        exact, None,
        "exact reuse must not hand out a node owned as precomposed"
    );
    assert_eq!(
        drained.nodes(),
        &[node],
        "precomposition drain disposes the node once"
    );
    harness
        .composer
        .dispose_subcomposed_nodes(drained)
        .expect("dispose drained precomposed node");
    assert_eq!(unmounts.get(), 1);
    assert!(harness.state.finish_pass().nodes().is_empty());
    assert!(harness.state.reusable().is_empty());
    assert!(harness.state.precomposed().is_empty());

    // Companion check: activating a precomposed node on slot A cancels precomposition drain.
    let (node2, unmounts2) = harness.alloc_node();
    harness.state.begin_pass();
    harness.state.register_active(slot_a, &[node2], &[]);
    assert!(harness.state.finish_pass().nodes().is_empty());
    harness.state.begin_pass();
    assert!(harness.state.finish_pass().nodes().is_empty());
    harness.state.register_precomposed(slot_c, node2);

    harness.state.begin_pass();
    harness.state.register_active(slot_a, &[node2], &[]);
    let drained2 = harness.state.drain_inactive_precomposed();
    assert!(drained2.nodes().is_empty());
    assert!(harness.state.finish_pass().nodes().is_empty());
    assert_eq!(unmounts2.get(), 0);
    assert_eq!(harness.state.active_slot_for_node(node2), Some(slot_a));
}

#[test]
fn pool_eviction_keeps_different_precomposed_node_for_same_slot() {
    let mut harness = OwnershipHarness::new();
    harness.state.set_reusable_pool_limits(1, 1);
    let slot_a = SlotId::new(10);
    let slot_b = SlotId::new(20);
    let (node_pooled, unmounts_pooled) = harness.alloc_node();
    let (node_precomposed, unmounts_precomposed) = harness.alloc_node();
    let (node_evictor, _) = harness.alloc_node();

    let host_drops = harness.seed_slot_composition(slot_a);

    // Pass 1: slot A owns node_pooled.
    harness.state.begin_pass();
    harness.state.register_active(slot_a, &[node_pooled], &[]);
    assert!(harness.state.finish_pass().nodes().is_empty());

    // Pass 2: omit slot A so node_pooled enters the 1-entry pool.
    harness.state.begin_pass();
    assert!(harness.state.finish_pass().nodes().is_empty());
    assert_eq!(harness.state.reusable(), vec![node_pooled]);

    // Precompose a DIFFERENT node for the same slot A.
    harness.state.register_precomposed(slot_a, node_precomposed);
    assert!(harness.state.has_pending_precompositions(slot_a));

    // Pass 3 + 4: slot B enters the 1-entry pool, evicting node_pooled for slot A.
    harness.state.begin_pass();
    harness.state.register_active(slot_b, &[node_evictor], &[]);
    assert!(harness.state.finish_pass().nodes().is_empty());
    harness.state.begin_pass();
    let evicted = harness.state.finish_pass();
    assert_eq!(
        evicted.nodes(),
        &[node_pooled],
        "pool eviction disposes only the pooled node"
    );
    harness
        .composer
        .dispose_subcomposed_nodes(evicted)
        .expect("dispose evicted pooled node");
    assert_eq!(unmounts_pooled.get(), 1);
    assert_eq!(unmounts_precomposed.get(), 0);

    // The different precomposed node for slot A must still be owned and drainable.
    assert!(
        harness.state.has_pending_precompositions(slot_a),
        "evicting slot A's pooled node must not orphan its different precomposed node"
    );
    harness.state.begin_pass();
    let drained = harness.state.drain_inactive_precomposed();
    assert_eq!(
        drained.nodes(),
        &[node_precomposed],
        "precomposition drain must still dispose the precomposed node"
    );
    harness
        .composer
        .dispose_subcomposed_nodes(drained)
        .expect("dispose drained precomposed node");
    assert_eq!(unmounts_precomposed.get(), 1);
    assert_eq!(
        host_drops.get(),
        1,
        "slot A composition drops once its last precomposed node drains"
    );
    assert!(harness.state.precomposed().is_empty());
}

#[derive(Clone, Copy)]
enum TransferSourceState {
    Active,
    Pooled,
}

fn assert_direct_transfer_releases_old_slot(source: TransferSourceState) {
    let mut harness = OwnershipHarness::new();
    let slot_a = SlotId::new(100);
    let slot_b = SlotId::new(200);
    let (node, unmounts) = harness.alloc_node();

    let host_drops = harness.seed_slot_composition(slot_a);
    let cb_drops = harness.seed_slot_callback(slot_a);

    // Pass 1: slot A is active with node, composition, and callback.
    harness.state.begin_pass();
    harness.state.register_active(slot_a, &[node], &[]);
    assert!(
        harness.state.finish_pass().nodes().is_empty(),
        "initial active pass must dispose nothing"
    );
    assert_eq!(
        (host_drops.get(), cb_drops.get()),
        (0, 0),
        "active slot must keep its composition host and callback alive"
    );

    if matches!(source, TransferSourceState::Pooled) {
        harness.state.begin_pass();
        assert!(
            harness.state.finish_pass().nodes().is_empty(),
            "moving slot A into the reuse pool must dispose nothing"
        );
        assert_eq!(
            harness.state.reusable(),
            vec![node],
            "omitted slot A must enter the reuse pool"
        );
    }

    // Directly transfer node to slot B without calling take_node_from_reusables.
    harness.state.begin_pass();
    harness.state.register_active(slot_b, &[node], &[]);
    let disposed = harness.state.finish_pass();
    assert!(
        disposed.nodes().is_empty(),
        "live node transferred to slot B must not be disposed"
    );
    harness
        .composer
        .dispose_subcomposed_nodes(disposed)
        .expect("dispose released slot host");

    assert_eq!(unmounts.get(), 0, "transferred live node stays mounted");
    assert_eq!(
        harness.state.active_slot_for_node(node),
        Some(slot_b),
        "slot B must own the transferred node"
    );
    assert!(
        !harness.state.slot_is_retained(slot_a),
        "old slot A must no longer be retained after direct transfer"
    );
    assert_eq!(
        cb_drops.get(),
        1,
        "direct transfer must release the old slot's callback holder"
    );
    assert_eq!(
        host_drops.get(),
        1,
        "direct transfer must release the old slot's composition host"
    );
}

#[test]
fn direct_transfer_releases_old_slot_composition_and_callbacks() {
    assert_direct_transfer_releases_old_slot(TransferSourceState::Active);
    assert_direct_transfer_releases_old_slot(TransferSourceState::Pooled);
}

#[test]
fn duplicate_node_ids_in_registration_leave_no_stale_entries() {
    // Subcase A: duplicate ids in register_active followed by cross-slot transfer.
    let mut harness = OwnershipHarness::new();
    let slot_a = SlotId::new(1);
    let slot_b = SlotId::new(2);
    let (node, unmounts) = harness.alloc_node();

    harness.state.begin_pass();
    harness.state.register_active(slot_a, &[node, node], &[]);
    assert!(harness.state.finish_pass().nodes().is_empty());

    harness.state.begin_pass();
    harness.state.register_active(slot_b, &[node], &[]);
    let disposed = harness.state.finish_pass();
    assert!(disposed.nodes().is_empty());
    assert!(
        harness.state.reusable().is_empty(),
        "stale duplicate must not enter the reuse pool under slot A"
    );
    assert_eq!(harness.state.reusable_slots_count(), 0);
    assert_eq!(
        harness.state.take_node_from_reusables(slot_a),
        None,
        "slot A must not keep a stale duplicate after transfer"
    );
    assert_eq!(harness.state.active_slot_for_node(node), Some(slot_b));
    assert_eq!(unmounts.get(), 0);

    // Subcase B: duplicate ids in register_active followed by immediate pool eviction.
    let mut evict_harness = OwnershipHarness::new();
    evict_harness.state.set_reusable_pool_limits(0, 0);
    let (evict_node, evict_unmounts) = evict_harness.alloc_node();

    evict_harness.state.begin_pass();
    evict_harness
        .state
        .register_active(slot_a, &[evict_node, evict_node], &[]);
    assert!(evict_harness.state.finish_pass().nodes().is_empty());

    evict_harness.state.begin_pass();
    let evicted = evict_harness.state.finish_pass();
    assert_eq!(
        evicted.nodes(),
        &[evict_node],
        "duplicate registration must dispose the node exactly once"
    );
    evict_harness
        .composer
        .dispose_subcomposed_nodes(evicted)
        .expect("dispose deduplicated node");
    assert_eq!(evict_unmounts.get(), 1);
    assert!(evict_harness.state.reusable().is_empty());
    assert_eq!(evict_harness.state.reusable_slots_count(), 0);

    // Subcase C: duplicate register_precomposed for the same slot disposes once.
    let mut precompose_harness = OwnershipHarness::new();
    let (pre_node, pre_unmounts) = precompose_harness.alloc_node();
    precompose_harness
        .state
        .register_precomposed(slot_a, pre_node);
    precompose_harness
        .state
        .register_precomposed(slot_a, pre_node);
    precompose_harness.state.begin_pass();
    let drained = precompose_harness.state.drain_inactive_precomposed();
    assert_eq!(
        drained.nodes(),
        &[pre_node],
        "duplicate precompose must dispose the node once"
    );
    precompose_harness
        .composer
        .dispose_subcomposed_nodes(drained)
        .expect("dispose deduplicated precomposed node");
    assert_eq!(pre_unmounts.get(), 1);
    assert!(precompose_harness.state.precomposed().is_empty());
}

#[test]
fn a_slot_kept_empty_owns_the_pooled_node_it_claims() {
    let mut state = SubcomposeState::new(Box::new(cranpose_core::ContentTypeReusePolicy));
    let harness = OwnershipHarness::new();
    let (node, _unmounts) = harness.alloc_node();
    let [empty, donor] = [SlotId::new(1), SlotId::new(2)];

    state.begin_pass();
    state.register_active(empty, &[], &[]);
    state.register_active(donor, &[node], &[]);
    assert!(state.finish_pass().nodes().is_empty());

    state.begin_pass();
    state.register_active(empty, &[], &[]);
    assert!(state.finish_pass().nodes().is_empty());
    assert_eq!(state.reusable(), vec![node]);

    state.begin_pass();
    assert_eq!(state.take_node_from_reusables(empty), Some((node, true)));
    state.register_active(empty, &[node], &[]);
    assert!(state.finish_pass().nodes().is_empty());
    assert_eq!(state.active_slot_for_node(node), Some(empty));

    state.begin_pass();
    assert!(state.finish_pass().nodes().is_empty());
    assert_eq!(state.reusable(), vec![node]);
}
