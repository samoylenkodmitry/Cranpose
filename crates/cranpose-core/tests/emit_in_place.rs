use std::{
    any::TypeId,
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{
    Applier, Composer, Composition, Key, MemoryApplier, MutableState, Node, NodeId,
    RecyclableShell, location_key, with_current_composer, with_key,
};
use smallvec::SmallVec;

#[derive(Default)]
struct ReuseNodeA {
    label: String,
    parent: Option<NodeId>,
    children: Vec<NodeId>,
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
fn replacing_a_page_keeps_a_child_in_the_middle_of_the_new_order() {
    let mut composition = Composition::new(MemoryApplier::new());
    let key = location_key(file!(), line!(), column!());
    let counters = ReuseCounters::new();
    let mut page = |order: &[u64]| {
        let mut batch = None;
        composition
            .render(key, || {
                batch = Some(render_keyed_batch(order, "", None, &counters));
            })
            .expect("render the next page");
        let (parent, children) = batch.expect("rendered page");
        assert_eq!(applier_children(&mut composition, parent), children);
        for &child in &children {
            assert_eq!(
                composition
                    .applier_mut()
                    .get_ref(child)
                    .expect("live child")
                    .parent(),
                Some(parent)
            );
        }
        children
    };
    page(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
    let next = page(&[19, 18, 17, 16, 15, 14, 13, 12, 11, 10]);
    let mixed = page(&[20, 21, 22, 23, 24, 19, 25, 26, 27, 28]);
    assert_eq!(mixed[5], next[0]);
    let reversed = page(&[28, 27, 26, 25, 19, 24, 23, 22, 21, 20]);
    assert!(reversed.iter().eq(mixed.iter().rev()));
    let shortened = page(&[20, 21, 26, 27, 28]);
    assert_eq!(
        shortened,
        [mixed[0], mixed[1], mixed[7], mixed[8], mixed[9]]
    );
    assert!(page(&[]).is_empty());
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
