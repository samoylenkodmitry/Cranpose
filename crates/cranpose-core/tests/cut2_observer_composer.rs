use std::{
    any::TypeId,
    cell::{Cell, RefCell},
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_core::{
    Applier, Composer, Composition, DefaultScheduler, Key, MemoryApplier, MutableState, Node,
    NodeId, OwnedMutableState, RecyclableShell, Runtime, SnapshotStateObserver,
    bubble_measure_dirty_in_composer, location_key, queue_semantics_invalidation,
    rememberMovableContentOf, scheduler_ref, snapshot_v2, with_current_composer, with_key,
};
use smallvec::SmallVec;

#[derive(Clone, PartialEq, Eq)]
struct OrderScope(usize);

impl Hash for OrderScope {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

#[test]
fn snapshot_observer_multi_state_notifies_deterministically_and_clears() {
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let s1 = OwnedMutableState::with_runtime(0_i32, runtime.handle());
    let s2 = OwnedMutableState::with_runtime(0_i32, runtime.handle());
    let s3 = OwnedMutableState::with_runtime(0_i32, runtime.handle());
    let observer = SnapshotStateObserver::new(|task| task());
    observer.start();

    let notified: Rc<RefCell<Vec<usize>>> = Rc::new(RefCell::new(Vec::new()));
    let observe_pair = |scope_id: usize, read_s1: bool, read_s2: bool| {
        let sink = Rc::clone(&notified);
        let (s1, s2) = (s1.clone(), s2.clone());
        observer.observe_reads(
            OrderScope(scope_id),
            move |scope| sink.borrow_mut().push(scope.0),
            move || {
                if read_s1 {
                    let _: i32 = s1.get();
                }
                if read_s2 {
                    let _: i32 = s2.get();
                }
            },
        );
    };

    observe_pair(0, true, false);
    observe_pair(1, true, true);
    observe_pair(2, false, true);
    observe_pair(3, true, true);

    let snap = snapshot_v2::take_mutable_snapshot(None, None);
    snap.enter(|| s1.set(1));
    snap.apply().check();
    assert_eq!(
        *notified.borrow(),
        vec![0, 1, 3],
        "single-state apply notifies readers in ascending entry order",
    );

    notified.borrow_mut().clear();
    let snap = snapshot_v2::take_mutable_snapshot(None, None);
    snap.enter(|| {
        s1.set(2);
        s2.set(2);
        s3.set(2);
    });
    snap.apply().check();
    assert_eq!(
        *notified.borrow(),
        vec![0, 1, 2, 3],
        "multi-state apply deduplicates shared observers in deterministic order",
    );

    observer.clear(&OrderScope(1));
    observe_pair(1, true, true);
    notified.borrow_mut().clear();
    let snap = snapshot_v2::take_mutable_snapshot(None, None);
    snap.enter(|| {
        s1.set(3);
        s2.set(3);
    });
    snap.apply().check();
    assert_eq!(
        *notified.borrow(),
        vec![0, 2, 3, 1],
        "re-registered scope moves after earlier registrations while staying deduplicated",
    );

    observer.clear_all();
    assert!(
        !s1.as_state().has_subscribers() && !s2.as_state().has_subscribers(),
        "clear_all drops every state observation lease",
    );
    observer.stop();
}

#[test]
fn snapshot_observer_reobservation_preserves_leases_across_order_and_threshold() {
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let states: Vec<_> = (0..10)
        .map(|i| OwnedMutableState::with_runtime(i, runtime.handle()))
        .collect();
    let observer = SnapshotStateObserver::new(|task| task());
    observer.start();

    let hits = Rc::new(Cell::new(0_usize));
    let observe_indices = |indices: &[usize]| {
        let hits = Rc::clone(&hits);
        observer.observe_reads(
            OrderScope(7),
            move |_| hits.set(hits.get() + 1),
            || {
                for &idx in indices {
                    let _: usize = states[idx].get();
                }
            },
        );
    };

    observe_indices(&[0, 1]);
    observe_indices(&[0, 1]);
    observe_indices(&[1, 0]);
    observe_indices(&[0]);
    assert!(
        states[0].as_state().has_subscribers(),
        "kept state retains an active observation lease after reordering",
    );
    assert!(
        !states[1].as_state().has_subscribers(),
        "dropped state releases its lease without dropping kept state's lease",
    );

    let all: Vec<usize> = (0..states.len()).collect();
    observe_indices(&all);
    for (idx, state) in states.iter().enumerate() {
        assert!(
            state.as_state().has_subscribers(),
            "large observation retains subscriber lease for state {idx}",
        );
    }

    observe_indices(&[0, 2]);
    for (idx, state) in states.iter().enumerate() {
        assert_eq!(
            state.as_state().has_subscribers(),
            idx == 0 || idx == 2,
            "shrinking from large back to small updates leases accurately for state {idx}",
        );
    }

    let snap = snapshot_v2::take_mutable_snapshot(None, None);
    snap.enter(|| states[2].set(99));
    snap.apply().check();
    assert_eq!(
        hits.get(),
        1,
        "retained small observation notifies on subsequent write",
    );

    observe_indices(&[]);
    assert!(
        !states[0].as_state().has_subscribers() && !states[2].as_state().has_subscribers(),
        "empty re-observation releases every remaining lease",
    );
    observer.stop();
}

#[test]
fn snapshot_observer_large_bucket_preserves_ascending_order_and_leases() {
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let shared_large = OwnedMutableState::with_runtime(0_i32, runtime.handle());
    let shared_small = OwnedMutableState::with_runtime(0_i32, runtime.handle());
    let observer = SnapshotStateObserver::new(|task| task());
    observer.start();

    let notified: Rc<RefCell<Vec<usize>>> = Rc::new(RefCell::new(Vec::new()));
    let observe_scope = |id: usize, read_large: bool, read_small: bool| {
        let sink = Rc::clone(&notified);
        let (large, small) = (shared_large.clone(), shared_small.clone());
        observer.observe_reads(
            OrderScope(id),
            move |scope| sink.borrow_mut().push(scope.0),
            move || {
                if read_large {
                    let _: i32 = large.get();
                }
                if read_small {
                    let _: i32 = small.get();
                }
            },
        );
    };

    for id in 0..42 {
        let read_large = id != 15 && id != 41;
        let read_small = id == 15 || id == 41 || id % 3 == 0;
        observe_scope(id, read_large, read_small);
    }

    let snap = snapshot_v2::take_mutable_snapshot(None, None);
    snap.enter(|| shared_large.set(1));
    snap.apply().check();
    let expected_initial: Vec<usize> = (0..41).filter(|&id| id != 15).collect();
    assert_eq!(
        *notified.borrow(),
        expected_initial,
        "large bucket (>32 scopes) notifies single-state apply in registration order",
    );

    // Detach and reattach scope 10 to exercise tombstone reuse, then remove 14
    // and attach scope 15 (entry_id between 13 and 16) via neighbor tombstone.
    observe_scope(10, false, true);
    notified.borrow_mut().clear();
    let snap = snapshot_v2::take_mutable_snapshot(None, None);
    snap.enter(|| shared_large.set(2));
    snap.apply().check();
    assert_eq!(
        *notified.borrow(),
        (0..41)
            .filter(|&id| id != 10 && id != 15)
            .collect::<Vec<_>>(),
        "detached scope disappears from large bucket immediately",
    );
    observe_scope(10, true, false);
    observer.clear(&OrderScope(14));
    observe_scope(15, true, false);

    notified.borrow_mut().clear();
    let snap = snapshot_v2::take_mutable_snapshot(None, None);
    snap.enter(|| {
        shared_small.set(1);
        shared_large.set(3);
    });
    snap.apply().check();
    let expected_merged: Vec<usize> = (0..42).filter(|&id| id != 14).collect();
    assert_eq!(
        *notified.borrow(),
        expected_merged,
        "multi-state apply preserves original order across revived and neighbor-filled tombstones",
    );

    for id in 4..36 {
        observer.clear(&OrderScope(id));
    }
    notified.borrow_mut().clear();
    let snap = snapshot_v2::take_mutable_snapshot(None, None);
    snap.enter(|| shared_large.set(4));
    snap.apply().check();
    assert_eq!(
        *notified.borrow(),
        vec![0, 1, 2, 3, 36, 37, 38, 39, 40],
        "shrinking below tombstone threshold retains exact sorted survivors",
    );

    for id in 4..36 {
        observe_scope(id, true, false);
    }
    notified.borrow_mut().clear();
    let snap = snapshot_v2::take_mutable_snapshot(None, None);
    snap.enter(|| shared_large.set(5));
    snap.apply().check();
    let expected_readded: Vec<usize> = [0, 1, 2, 3, 36, 37, 38, 39, 40]
        .into_iter()
        .chain(4..36)
        .collect();
    assert_eq!(
        *notified.borrow(),
        expected_readded,
        "regrowing past threshold keeps new registrations after earlier survivors",
    );

    observer.clear_all();
    assert!(
        !shared_large.as_state().has_subscribers() && !shared_small.as_state().has_subscribers(),
        "clear_all drops every observation lease across buckets",
    );
    observer.stop();
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadPlan {
    SingleA,
    SingleB,
    MultiBC,
    SingleC,
    Stateless,
    BackwardWriteA,
}

#[cranpose_macros::composable]
fn fast_slot_reader(
    plan: ReadPlan,
    state_a: MutableState<u32>,
    state_b: MutableState<u32>,
    state_c: MutableState<u32>,
    runs: Rc<Cell<usize>>,
    seen: Rc<Cell<u32>>,
) {
    runs.set(runs.get() + 1);
    match plan {
        ReadPlan::SingleA => {
            let first = state_a.value();
            let second = state_a.value();
            seen.set(first + second);
        }
        ReadPlan::SingleB => seen.set(state_b.value()),
        ReadPlan::MultiBC => seen.set(state_b.value() + state_c.value()),
        ReadPlan::SingleC => seen.set(state_c.value()),
        ReadPlan::Stateless => seen.set(0),
        ReadPlan::BackwardWriteA => {
            let current = state_a.value();
            seen.set(current);
            if current == 10 {
                state_a.set_value(11);
            }
        }
    }
}

#[cranpose_macros::composable]
fn fast_slot_host(
    plan: MutableState<ReadPlan>,
    state_a: MutableState<u32>,
    state_b: MutableState<u32>,
    state_c: MutableState<u32>,
    runs: Rc<Cell<usize>>,
    seen: Rc<Cell<u32>>,
) {
    fast_slot_reader(plan.value(), state_a, state_b, state_c, runs, seen);
}

struct FastSlotHarness {
    composition: Composition<MemoryApplier>,
    plan: MutableState<ReadPlan>,
    state_a: MutableState<u32>,
    state_b: MutableState<u32>,
    state_c: MutableState<u32>,
    runs: Rc<Cell<usize>>,
    seen: Rc<Cell<u32>>,
}

impl FastSlotHarness {
    fn new(initial: ReadPlan, abc: [u32; 3]) -> Self {
        let mut composition = Composition::new(MemoryApplier::new());
        let runtime = composition.runtime_handle();
        let plan = MutableState::with_runtime(initial, runtime.clone());
        let state_a = MutableState::with_runtime(abc[0], runtime.clone());
        let state_b = MutableState::with_runtime(abc[1], runtime.clone());
        let state_c = MutableState::with_runtime(abc[2], runtime);
        let runs = Rc::new(Cell::new(0_usize));
        let seen = Rc::new(Cell::new(99_u32));
        let key = location_key(file!(), line!(), column!());
        let mut content = {
            let (runs, seen) = (Rc::clone(&runs), Rc::clone(&seen));
            move || {
                fast_slot_host(
                    plan,
                    state_a,
                    state_b,
                    state_c,
                    Rc::clone(&runs),
                    Rc::clone(&seen),
                );
            }
        };
        composition.render(key, &mut content).expect("first render");
        Self {
            composition,
            plan,
            state_a,
            state_b,
            state_c,
            runs,
            seen,
        }
    }

    fn settle(&mut self, msg: &str) {
        while self.composition.process_invalid_scopes().expect(msg) {}
    }
}

#[test]
fn recompose_scope_fast_slot_handles_transitions_and_backward_writes() {
    let mut h = FastSlotHarness::new(ReadPlan::SingleA, [1, 2, 3]);
    assert_eq!(
        (h.runs.get(), h.seen.get()),
        (1, 2),
        "initial repeated 1-state read",
    );
    assert!(
        h.state_a.as_state().has_subscribers() && !h.state_b.as_state().has_subscribers(),
        "only state_a subscribed initially",
    );

    h.state_a.set_value(5);
    h.settle("recompose a");
    assert_eq!(
        (h.runs.get(), h.seen.get()),
        (2, 10),
        "1-state fast-slot recomposition tracks repeated read",
    );

    h.plan.set_value(ReadPlan::SingleB);
    h.settle("switch to b");
    assert!(
        !h.state_a.as_state().has_subscribers() && h.state_b.as_state().has_subscribers(),
        "switching 1-state -> other 1-state unsubscribes state_a",
    );
    h.state_a.set_value(99);
    assert!(
        !h.composition.process_invalid_scopes().expect("a ignored"),
        "mutating old fast_state does not invalidate scope",
    );

    h.plan.set_value(ReadPlan::MultiBC);
    h.settle("switch to multi");
    assert!(
        h.state_b.as_state().has_subscribers() && h.state_c.as_state().has_subscribers(),
        "multi-state subscribes both state_b and state_c",
    );
    h.state_c.set_value(7);
    h.settle("recompose c");
    assert_eq!(h.seen.get(), 9, "multi-state reads updated c");

    h.plan.set_value(ReadPlan::SingleC);
    h.settle("back to single c");
    assert!(
        !h.state_b.as_state().has_subscribers() && h.state_c.as_state().has_subscribers(),
        "shrinking back to 1-state restores fast_state to state_c",
    );

    h.plan.set_value(ReadPlan::Stateless);
    h.settle("become stateless");
    assert!(
        !h.state_c.as_state().has_subscribers(),
        "stateless body drops fast_state subscription",
    );

    h.state_a.set_value(10);
    h.plan.set_value(ReadPlan::BackwardWriteA);
    h.settle("backward write");
    assert_eq!(
        h.seen.get(),
        11,
        "running write to fast_state schedules follow-up recompose",
    );
}

#[test]
fn recompose_scope_stateless_transition_clears_and_restores_subscriptions() {
    let mut h = FastSlotHarness::new(ReadPlan::Stateless, [10, 20, 30]);
    assert_eq!(
        (h.runs.get(), h.seen.get()),
        (1, 0),
        "initial stateless run",
    );
    assert!(
        !h.state_a.as_state().has_subscribers(),
        "stateless scope subscribes to no state",
    );

    h.plan.set_value(ReadPlan::SingleA);
    h.settle("transition 0 -> 1 read");
    assert_eq!(
        (h.runs.get(), h.seen.get()),
        (2, 20),
        "transition from 0-read to 1-read subscribes and runs",
    );
    assert!(
        h.state_a.as_state().has_subscribers(),
        "HasSubscriptions enabled for 1-read body",
    );

    h.plan.set_value(ReadPlan::Stateless);
    h.settle("transition 1 -> 0 read");
    assert_eq!(
        (h.runs.get(), h.seen.get()),
        (3, 0),
        "1-read -> 0-read clears subscriptions without short-circuiting",
    );
    assert!(
        !h.state_a.as_state().has_subscribers(),
        "0-read body drops prior subscription and clears HasSubscriptions",
    );

    h.state_a.set_value(50);
    assert!(
        !h.composition
            .process_invalid_scopes()
            .expect("0-read ignores a"),
        "stale state_a write does not invalidate scope after 1 -> 0 transition",
    );

    h.plan.set_value(ReadPlan::SingleA);
    h.settle("restore 1 read");
    assert_eq!(
        h.seen.get(),
        100,
        "transitioning 0-read -> 1-read again reads fresh state_a",
    );
    h.state_a.set_value(75);
    h.settle("invalidate restored 1 read");
    assert_eq!(
        h.seen.get(),
        150,
        "restored 1-state subscription invalidates cleanly on mutation",
    );
}

#[derive(Default)]
struct ReuseNodeA {
    label: String,
    parent: Option<NodeId>,
    children: Vec<NodeId>,
    dirty_semantics: Cell<bool>,
    descendant_dirty_semantics: Cell<bool>,
    semantics_marks: Cell<usize>,
    descendant_semantics_marks: Cell<usize>,
}

impl Node for ReuseNodeA {
    fn collect_children_into(&self, out: &mut SmallVec<[NodeId; 8]>) {
        out.clear();
        out.extend_from_slice(&self.children);
    }

    fn insert_child(&mut self, child: NodeId) -> bool {
        let missing = !self.children.contains(&child);
        if missing {
            self.children.push(child);
        }
        missing
    }

    fn remove_child(&mut self, child: NodeId) -> bool {
        let before = self.children.len();
        self.children.retain(|&id| id != child);
        self.children.len() < before
    }

    fn move_child(&mut self, from: usize, to: usize) {
        if from < self.children.len() && to < self.children.len() && from != to {
            let child = self.children.remove(from);
            self.children.insert(to, child);
        }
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

    fn mark_needs_semantics(&self) {
        self.dirty_semantics.set(true);
        self.semantics_marks.set(self.semantics_marks.get() + 1);
    }

    fn mark_descendant_needs_semantics(&self) {
        self.descendant_dirty_semantics.set(true);
        self.descendant_semantics_marks
            .set(self.descendant_semantics_marks.get() + 1);
    }

    fn needs_semantics(&self) -> bool {
        self.dirty_semantics.get() || self.descendant_dirty_semantics.get()
    }

    fn recycle_key(&self) -> Option<TypeId> {
        Some(TypeId::of::<Self>())
    }

    fn recycle_pool_limit(&self) -> Option<usize> {
        Some(16)
    }

    fn prepare_for_recycle(&mut self) {
        self.label.clear();
        self.parent = None;
        self.children.clear();
        self.dirty_semantics.set(false);
        self.descendant_dirty_semantics.set(false);
        self.semantics_marks.set(0);
        self.descendant_semantics_marks.set(0);
    }
}

#[derive(Default)]
struct ReuseNodeB {
    tag: Cell<u32>,
}

impl Node for ReuseNodeB {}

fn emit_a_recyclable(
    label: &str,
    pooled_hits: &Cell<usize>,
    fresh_hits: &Cell<usize>,
    reuse_hits: &Cell<usize>,
) -> NodeId {
    with_current_composer(|composer| {
        let label = label.to_owned();
        let (id, ()) = composer.emit_recyclable_node_with(
            label,
            |_| ReuseNodeA::default(),
            |label, node, shell| {
                match shell {
                    RecyclableShell::Fresh => fresh_hits.set(fresh_hits.get() + 1),
                    RecyclableShell::Pooled => pooled_hits.set(pooled_hits.get() + 1),
                }
                node.label = label;
            },
            |label, node| {
                reuse_hits.set(reuse_hits.get() + 1);
                node.label = label;
            },
        );
        composer.compose_no_children(id, false);
        id
    })
}

fn applier_children(composition: &mut Composition<MemoryApplier>, parent: NodeId) -> Vec<NodeId> {
    let mut children = SmallVec::<[NodeId; 8]>::new();
    composition
        .applier_mut()
        .get_mut(parent)
        .expect("parent exists")
        .collect_children_into(&mut children);
    children.into_vec()
}

struct ReuseCounters {
    pooled: Rc<Cell<usize>>,
    fresh: Rc<Cell<usize>>,
    reused: Rc<Cell<usize>>,
}

impl ReuseCounters {
    fn new() -> Self {
        Self {
            pooled: Rc::new(Cell::new(0)),
            fresh: Rc::new(Cell::new(0)),
            reused: Rc::new(Cell::new(0)),
        }
    }

    fn emit_keyed_row(&self, key_id: u64, label: &str) -> NodeId {
        let mut id = NodeId(0);
        with_key(&key_id, || {
            id = emit_a_recyclable(label, &self.pooled, &self.fresh, &self.reused);
        });
        id
    }
}

fn render_keyed_batch(
    order: &[u64],
    suffix: &str,
    extra: Option<u64>,
    counters: &ReuseCounters,
) -> (NodeId, Vec<NodeId>) {
    let parent = with_current_composer(|composer| composer.emit_node(ReuseNodeA::default));
    with_current_composer(|composer| composer.push_parent(parent));
    let mut ids: Vec<NodeId> = order
        .iter()
        .map(|&key_id| counters.emit_keyed_row(key_id, &format!("{key_id}-{suffix}")))
        .collect();
    if let Some(extra_key) = extra {
        ids.push(counters.emit_keyed_row(extra_key, "extra"));
    }
    with_current_composer(Composer::pop_parent);
    (parent, ids)
}

#[test]
fn emit_in_place_reuse_handles_unmoved_moved_and_recycled_nodes() {
    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let order = MutableState::with_runtime(vec![0_u64, 1, 2], runtime.clone());
    let show_extra = MutableState::with_runtime(true, runtime.clone());
    let suffix = MutableState::with_runtime("v1", runtime);
    let counters = Rc::new(ReuseCounters::new());
    let last_ids: Rc<RefCell<Vec<NodeId>>> = Rc::new(RefCell::new(Vec::new()));
    let parent_holder = Rc::new(Cell::new(None));

    let root_key = location_key(file!(), line!(), column!());
    let mut render = {
        let (counters, last_ids, parent_holder) = (
            Rc::clone(&counters),
            Rc::clone(&last_ids),
            Rc::clone(&parent_holder),
        );
        move || {
            let (parent, ids) = render_keyed_batch(
                &order.value(),
                suffix.value(),
                show_extra.value().then_some(99_u64),
                &counters,
            );
            parent_holder.set(Some(parent));
            *last_ids.borrow_mut() = ids;
        }
    };

    composition
        .render(root_key, &mut render)
        .expect("first render");
    let parent = parent_holder.get().expect("parent recorded");
    let initial_ids = last_ids.borrow().clone();
    assert_eq!(
        (
            counters.fresh.get(),
            counters.pooled.get(),
            counters.reused.get()
        ),
        (4, 0, 0),
        "first pass constructs 4 fresh children",
    );

    suffix.set_value("v2");
    composition
        .render(root_key, &mut render)
        .expect("unmoved reuse");
    assert_eq!(
        *last_ids.borrow(),
        initial_ids,
        "unmoved recomposition keeps identical NodeIds",
    );
    assert_eq!(
        counters.reused.get(),
        4,
        "unmoved recomposition hits in-place reuse on all 4 children",
    );

    order.set_value(vec![2, 0, 1]);
    composition
        .render(root_key, &mut render)
        .expect("reordered reuse");
    let reordered = vec![
        initial_ids[2],
        initial_ids[0],
        initial_ids[1],
        initial_ids[3],
    ];
    assert_eq!(
        *last_ids.borrow(),
        reordered,
        "reordered keyed groups preserve NodeIds without recreating nodes",
    );
    assert_eq!(
        applier_children(&mut composition, parent),
        reordered,
        "applier child order reflects moved keys",
    );

    show_extra.set_value(false);
    composition
        .render(root_key, &mut render)
        .expect("remove extra to recycle");
    show_extra.set_value(true);
    order.set_value(vec![2, 0, 1, 50]);
    composition
        .render(root_key, &mut render)
        .expect("reuse pooled shell");
    assert!(
        counters.pooled.get() >= 1,
        "removed recyclable node feeds pooled reuse on later insert",
    );
}

fn emit_recyclable_at_shared_site<N: Node + Default + 'static>(
    composer: &Composer,
    on_init: fn(&mut N),
    on_reuse: fn(&mut N),
) -> NodeId {
    composer
        .emit_recyclable_node_with(
            (),
            |()| N::default(),
            |(), node, _| on_init(node),
            |(), node| on_reuse(node),
        )
        .0
}

#[test]
fn emit_in_place_reuse_rewinds_and_replaces_when_node_type_changes_at_same_source() {
    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let use_b = MutableState::with_runtime(false, runtime);
    let emitted = Rc::new(Cell::new(None));

    let root_key = location_key(file!(), line!(), column!());
    let mut render = {
        let emitted = Rc::clone(&emitted);
        move || {
            let want_b = use_b.value();
            let id = with_current_composer(|composer| {
                composer.with_group(Key(1), |composer| {
                    if want_b {
                        emit_recyclable_at_shared_site::<ReuseNodeB>(
                            composer,
                            |node| node.tag.set(42),
                            |node| node.tag.set(43),
                        )
                    } else {
                        emit_recyclable_at_shared_site::<ReuseNodeA>(
                            composer,
                            |node| node.label = "a".to_owned(),
                            |node| node.label = "a2".to_owned(),
                        )
                    }
                })
            });
            emitted.set(Some(id));
        }
    };

    composition
        .render(root_key, &mut render)
        .expect("emit type a");
    let id_a = emitted.get().expect("node a id");

    use_b.set_value(true);
    composition
        .render(root_key, &mut render)
        .expect("switch type at same slot rewinds cursor cleanly");
    let id_b = emitted.get().expect("node b id");
    assert_ne!(
        id_b, id_a,
        "type mismatch rewinds in-place cursor and emits replacement node",
    );
    assert!(
        composition.applier_mut().get_ref(id_a).is_err(),
        "replaced node_a is removed from applier",
    );
    assert_eq!(
        composition
            .applier_mut()
            .typed_ref::<ReuseNodeB>(id_b)
            .map(|n| n.tag.get()),
        Some(42),
        "new replacement node_b is stored cleanly",
    );

    composition
        .render(root_key, &mut render)
        .expect("reuse type b");
    assert_eq!(
        emitted.get(),
        Some(id_b),
        "subsequent pass reuses replacement node_b in place",
    );
    assert_eq!(
        composition
            .applier_mut()
            .typed_ref::<ReuseNodeB>(id_b)
            .map(|n| n.tag.get()),
        Some(43),
        "in-place reuse runs on_reuse for replacement node_b",
    );
}

fn show_movable_slot(
    composer: &Composer,
    group: Key,
    parent: NodeId,
    content: Option<&cranpose_core::MovableContent>,
) {
    composer.with_group(group, |composer| {
        composer.push_parent(parent);
        if let Some(content) = content {
            content.show();
        }
        composer.pop_parent();
    });
}

fn clear_semantics_state(applier: &mut MemoryApplier, leaf: NodeId, parents: &[NodeId]) {
    let leaf_node = applier.typed_mut::<ReuseNodeA>(leaf).expect("leaf exists");
    leaf_node.semantics_marks.set(0);
    leaf_node.dirty_semantics.set(false);
    for &parent in parents {
        applier
            .typed_mut::<ReuseNodeA>(parent)
            .expect("parent exists")
            .descendant_dirty_semantics
            .set(false);
    }
}

#[test]
fn compose_pass_dirty_bubble_deduplication_resets_across_reparenting() {
    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let move_child = MutableState::with_runtime(false, runtime);
    let ids = Rc::new(Cell::new(None));
    let leaf_holder = Rc::new(Cell::new(None));

    let root_key = location_key(file!(), line!(), column!());
    let mut render = {
        let (ids, leaf_holder) = (Rc::clone(&ids), Rc::clone(&leaf_holder));
        move || {
            let moved = move_child.value();
            let movable_leaf = {
                let leaf_holder = Rc::clone(&leaf_holder);
                rememberMovableContentOf(move || {
                    let leaf = with_current_composer(|c| c.emit_node(ReuseNodeA::default));
                    leaf_holder.set(Some(leaf));
                })
            };
            with_current_composer(|composer| {
                let left = composer.emit_node(ReuseNodeA::default);
                let right = composer.emit_node(ReuseNodeA::default);
                show_movable_slot(composer, Key(10), left, (!moved).then_some(&movable_leaf));
                if !moved && let Some(leaf) = leaf_holder.get() {
                    for _ in 0..4 {
                        queue_semantics_invalidation(leaf);
                        bubble_measure_dirty_in_composer(leaf);
                    }
                }
                if moved && let Some(leaf) = leaf_holder.get() {
                    queue_semantics_invalidation(leaf);
                }
                show_movable_slot(composer, Key(20), right, moved.then_some(&movable_leaf));
                if moved && let Some(leaf) = leaf_holder.get() {
                    queue_semantics_invalidation(leaf);
                }
                ids.set(Some((left, right)));
            });
        }
    };

    composition
        .render(root_key, &mut render)
        .expect("initial attach under left");
    let (left, right) = ids.get().expect("parent ids recorded");
    let leaf = leaf_holder.get().expect("leaf id recorded");
    {
        let mut applier = composition.applier_mut();
        assert_eq!(
            applier
                .typed_ref::<ReuseNodeA>(leaf)
                .expect("leaf exists")
                .semantics_marks
                .get(),
            1,
            "duplicate semantics invalidations in one compose batch coalesce to one mark",
        );
        clear_semantics_state(&mut applier, leaf, &[left, right]);
    }

    move_child.set_value(true);
    composition
        .render(root_key, &mut render)
        .expect("reparent movable leaf to right");
    while composition.process_invalid_scopes().expect("settle move") {}

    let applier = composition.applier_mut();
    assert_eq!(
        applier
            .typed_ref::<ReuseNodeA>(leaf)
            .expect("leaf exists")
            .semantics_marks
            .get(),
        2,
        "reparenting clears compose-pass dedup so post-move semantics bubble also applies",
    );
    assert!(
        applier
            .typed_ref::<ReuseNodeA>(right)
            .expect("right exists")
            .descendant_dirty_semantics
            .get(),
        "semantics bubble queued after reparenting reaches new parent despite earlier bubble",
    );
}
