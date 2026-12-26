use std::{
    any::TypeId,
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{
    Applier, Composer, Composition, Key, MemoryApplier, MutableState, Node, NodeId,
    RecyclableShell, bubble_measure_dirty_in_composer, location_key, queue_semantics_invalidation,
    rememberMovableContentOf, with_current_composer, with_key,
};
use smallvec::SmallVec;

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
