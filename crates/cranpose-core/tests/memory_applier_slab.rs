use std::{
    any::TypeId,
    cell::Cell,
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
};

use cranpose_core::{
    Applier, Composition, Key, MemoryApplier, Node, NodeId, RecyclableShell, with_current_composer,
};

#[derive(Default)]
struct SlabTestNode {
    label: String,
    children: Vec<NodeId>,
    reused: u32,
    shrunk: u32,
}

impl Node for SlabTestNode {
    fn insert_child(&mut self, child: NodeId) -> bool {
        self.children.push(child);
        true
    }

    fn remove_child(&mut self, child: NodeId) -> bool {
        if let Some(pos) = self.children.iter().position(|&id| id == child) {
            self.children.remove(pos);
            true
        } else {
            false
        }
    }

    fn collect_children_into(&self, out: &mut smallvec::SmallVec<[NodeId; 8]>) {
        out.extend_from_slice(&self.children);
    }

    fn recycle_key(&self) -> Option<TypeId> {
        Some(TypeId::of::<Self>())
    }

    fn recycle_pool_limit(&self) -> Option<usize> {
        Some(64)
    }

    fn prepare_for_recycle(&mut self) {
        self.label.clear();
        self.children.clear();
    }

    fn shrink_for_live_compaction(&mut self) {
        self.label.shrink_to_fit();
        self.shrunk += 1;
    }
}

fn emit_test_node(label: &str, reused_counter: &Cell<u32>) -> NodeId {
    with_current_composer(|composer| {
        let id = composer.emit_recyclable_node(SlabTestNode::default, |node, shell| {
            if shell == RecyclableShell::Pooled {
                node.reused += 1;
                reused_counter.set(reused_counter.get() + 1);
            }
            node.label.clear();
            node.label.push_str(label);
        });
        composer.compose_no_children(id, false);
        id
    })
}

fn compose_children(
    composition: &mut Composition<MemoryApplier>,
    count: usize,
    reused_hits: &Rc<Cell<u32>>,
) -> Vec<NodeId> {
    let emitted = Rc::new(std::cell::RefCell::new(Vec::<NodeId>::new()));
    let reused_hits = Rc::clone(reused_hits);
    let emitted_out = Rc::clone(&emitted);
    composition
        .render(Key(1u64), move || {
            let mut ids = Vec::with_capacity(count);
            let root = with_current_composer(|composer| {
                composer.emit_node(|| SlabTestNode {
                    label: "root".to_string(),
                    ..Default::default()
                })
            });
            with_current_composer(|composer| {
                composer.push_parent(root);
                for i in 0..count {
                    composer.with_group(Key(i as u64), |_| {
                        ids.push(emit_test_node(&format!("node-{i}"), &reused_hits));
                    });
                }
                composer.pop_parent();
            });
            *emitted_out.borrow_mut() = ids;
        })
        .expect("compose children");
    emitted.take()
}

#[test]
fn typed_slab_lend_and_panic_restore() {
    let mut composition = Composition::new(MemoryApplier::new());
    let reused_hits = Rc::new(Cell::new(0u32));
    let ids = compose_children(&mut composition, 320, &reused_hits);
    assert_eq!(ids.len(), 320);

    let mut applier = composition.applier_mut();
    assert_eq!(
        applier
            .typed_ref::<SlabTestNode>(ids[300])
            .map(|n| n.label.as_str()),
        Some("node-300")
    );

    if let Some(node) = applier.typed_mut::<SlabTestNode>(ids[10]) {
        node.label.push_str("-edited");
    }
    let sibling = applier
        .with_lent_typed::<SlabTestNode, _>(ids[10], |node, rest| {
            assert_eq!(node.label, "node-10-edited");
            assert!(rest.typed_ref::<SlabTestNode>(ids[10]).is_none());
            rest.typed_ref::<SlabTestNode>(ids[300])
                .map(|n| n.label.clone())
        })
        .expect("lent slab node");
    assert_eq!(sibling.as_deref(), Some("node-300"));

    let unwound = catch_unwind(AssertUnwindSafe(|| {
        let _: Option<()> = applier.with_lent_typed::<SlabTestNode, ()>(ids[10], |node, _| {
            node.label.push_str("-unwound");
            panic!("unwind while lent");
        });
    }));
    assert!(unwound.is_err());
    assert_eq!(
        applier
            .typed_ref::<SlabTestNode>(ids[10])
            .map(|n| n.label.as_str()),
        Some("node-10-edited-unwound")
    );

    {
        let mut held = applier.lend(ids[11]).expect("boxed lend on slab node");
        let (node, rest) = held.parts();
        assert!(rest.get_ref(ids[11]).is_err());
        let typed = node
            .as_any_mut()
            .downcast_mut::<SlabTestNode>()
            .expect("downcast slab node");
        typed.label.push_str("-boxed");
    }
    assert_eq!(
        applier
            .typed_ref::<SlabTestNode>(ids[11])
            .map(|n| n.label.as_str()),
        Some("node-11-boxed")
    );
}

#[test]
fn typed_slab_recycle_and_compact() {
    let mut composition = Composition::new(MemoryApplier::new());
    let reused_hits = Rc::new(Cell::new(0u32));
    let first_ids = compose_children(&mut composition, 320, &reused_hits);
    assert_eq!(first_ids.len(), 320);
    assert_eq!(reused_hits.get(), 0);

    // Shrink to 16 children: empties chunks and populates the slab recycle pool.
    let shrunk_ids = compose_children(&mut composition, 16, &reused_hits);
    {
        let mut applier = composition.applier_mut();
        assert_eq!(applier.len(), 17);
        assert!(applier.debug_recycled_node_count() > 0);
        applier.compact();
        assert_eq!(applier.len(), 17);
        let live = applier
            .typed_ref::<SlabTestNode>(shrunk_ids[0])
            .expect("live node survives compaction");
        assert_eq!(live.shrunk, 1);
    }

    // Grow back to 48 children: pooled slab shells survive compaction and reuse in place.
    let regrown_ids = compose_children(&mut composition, 48, &reused_hits);
    assert_eq!(reused_hits.get(), 32);
    let applier = composition.applier_mut();
    assert_eq!(applier.len(), 49);
    let regrown = applier
        .typed_ref::<SlabTestNode>(regrown_ids[47])
        .expect("regrown node present");
    assert_eq!(regrown.label, "node-47");
    assert_eq!(regrown.reused, 1);
}

fn assert_compacted_tail(applier: &MemoryApplier, tail_id: NodeId) {
    assert_eq!(applier.len(), 2, "root and tail node stay live");
    assert_eq!(applier.tombstone_count(), 0, "compaction clears tombstones");
    assert_eq!(applier.capacity(), 2, "compaction drops excess slab slots");
    assert_eq!(
        applier
            .typed_ref::<SlabTestNode>(tail_id)
            .map(|n| n.label.as_str()),
        Some("node-699"),
        "tail node keeps its identity and payload"
    );
}

#[test]
fn typed_slab_frees_empty_middle_chunks_and_compacts_after_rest() {
    let mut composition = Composition::new(MemoryApplier::new());
    let reused_hits = Rc::new(Cell::new(0u32));
    let ids = compose_children(&mut composition, 700, &reused_hits);
    assert_eq!(ids.len(), 700);
    let tail_id = ids[699];

    let mut applier = composition.applier_mut();
    for &id in &ids[..699] {
        applier.remove(id).expect("remove interior slab node");
    }
    applier.trim_recycled_nodes();
    assert_compacted_tail(&applier, tail_id);
}

#[test]
fn typed_slab_compacts_after_idle_recycle_frames() {
    let mut composition = Composition::new(MemoryApplier::new());
    let reused_hits = Rc::new(Cell::new(0u32));
    let ids = compose_children(&mut composition, 700, &reused_hits);
    let tail_id = ids[699];

    let mut applier = composition.applier_mut();
    for &id in &ids[..699] {
        applier.remove(id).expect("remove interior slab node");
    }
    assert_eq!(applier.len(), 2);
    assert!(applier.debug_recycled_node_count() > 0);
    assert!(applier.capacity() > 2);

    for _ in 0..512 {
        applier.end_recycle_frame();
        if applier.debug_recycled_node_count() == 0 {
            break;
        }
    }
    assert_eq!(applier.debug_recycled_node_count(), 0);
    assert_compacted_tail(&applier, tail_id);
}

fn emit_block_under_container(
    composer: &cranpose_core::Composer,
    container_key: u64,
    key_base: u64,
    count: u64,
    label: &str,
    reused: &Rc<Cell<u32>>,
) -> (NodeId, NodeId) {
    let mut bounds = (NodeId::default(), NodeId::default());
    composer.with_group(Key(container_key), |_| {
        let container = with_current_composer(|c| {
            c.emit_node(|| SlabTestNode {
                label: label.to_string(),
                ..Default::default()
            })
        });
        with_current_composer(|c| {
            c.push_parent(container);
            let mut first = NodeId::default();
            let mut last = NodeId::default();
            for i in 0..count {
                c.with_group(Key(key_base + i), |_| {
                    let id = emit_test_node(label, reused);
                    if i == 0 {
                        first = id;
                    }
                    last = id;
                });
            }
            c.pop_parent();
            bounds = (first, last);
        });
    });
    bounds
}

#[test]
fn typed_slab_partial_block_churn_never_rehouses_kept_nodes() {
    let mut composition = Composition::new(MemoryApplier::new());
    let reused_hits = Rc::new(Cell::new(0u32));
    let anchors = Rc::new(Cell::new((NodeId::default(), NodeId::default())));

    let run_commit = |composition: &mut Composition<MemoryApplier>, show_mid: bool| {
        let reused = Rc::clone(&reused_hits);
        let out = Rc::clone(&anchors);
        composition
            .render(Key(2u64), move || {
                let root = with_current_composer(|composer| {
                    composer.emit_node(|| SlabTestNode {
                        label: "root".to_string(),
                        ..Default::default()
                    })
                });
                with_current_composer(|composer| {
                    composer.push_parent(root);
                    let (first, _) =
                        emit_block_under_container(composer, 10_001, 0, 300, "head", &reused);
                    emit_block_under_container(
                        composer,
                        10_002,
                        1_000,
                        if show_mid { 200 } else { 0 },
                        "mid",
                        &reused,
                    );
                    let (_, last) =
                        emit_block_under_container(composer, 10_003, 2_000, 1_500, "tail", &reused);
                    composer.pop_parent();
                    out.set((first, last));
                });
            })
            .expect("compose 2k block churn");
    };

    run_commit(&mut composition, true);
    let (head_id, tail_id) = anchors.get();
    assert_eq!(composition.applier_mut().len(), 2_004);

    for commit in 0..50usize {
        let show_mid = !commit.is_multiple_of(2);
        run_commit(&mut composition, show_mid);
        let mut applier = composition.applier_mut();
        if !show_mid && commit.is_multiple_of(10) {
            applier.trim_recycled_nodes();
        } else {
            applier.end_recycle_frame();
        }
    }

    let applier = composition.applier_mut();
    assert_eq!(applier.len(), 2_004);
    assert_eq!(
        applier.typed_ref::<SlabTestNode>(head_id).map(|n| n.shrunk),
        Some(0),
        "partial 200-node block churn must not rehouse kept head nodes"
    );
    assert_eq!(
        applier.typed_ref::<SlabTestNode>(tail_id).map(|n| n.shrunk),
        Some(0),
        "partial 200-node block churn must not rehouse kept tail nodes"
    );
}

fn assert_child_labels(applier: &MemoryApplier, ids: &[NodeId]) {
    assert_eq!(
        applier.len(),
        ids.len() + 1,
        "applier must hold the root plus every emitted child"
    );
    for (i, &id) in ids.iter().enumerate() {
        assert_eq!(
            applier
                .typed_ref::<SlabTestNode>(id)
                .map(|n| n.label.as_str()),
            Some(format!("node-{i}").as_str()),
            "child {i} ({id:?}) must keep its expected label"
        );
    }
}

#[test]
fn typed_slab_sequential_ids_after_same_frame_reuse_and_chunk_reclaim() {
    let mut composition = Composition::new(MemoryApplier::new());
    let reused_hits = Rc::new(Cell::new(0u32));

    // 1. Same-frame removal and reuse of sequential ids: remove the tail nodes
    //    and re-emit more nodes before `end_recycle_frame` runs.
    let initial = compose_children(&mut composition, 320, &reused_hits);
    assert_eq!(initial.len(), 320);
    let removed_tail: Vec<NodeId> = initial[280..].to_vec();
    let kept_head = initial[0];
    let kept_mid = initial[279];

    let same_frame_ids = {
        let mut applier = composition.applier_mut();
        for &id in &removed_tail {
            applier.remove(id).expect("remove tail node in same frame");
        }
        assert!(applier.debug_recycled_node_count() >= removed_tail.len());
        drop(applier);
        compose_children(&mut composition, 360, &reused_hits)
    };
    assert_eq!(same_frame_ids.len(), 360);
    assert!(
        reused_hits.get() >= 40,
        "same-frame emit should reuse removed sequential shells"
    );
    {
        let applier = composition.applier_mut();
        assert_eq!(
            applier
                .typed_ref::<SlabTestNode>(kept_head)
                .map(|n| n.label.as_str()),
            Some("node-0")
        );
        assert_eq!(
            applier
                .typed_ref::<SlabTestNode>(kept_mid)
                .map(|n| n.label.as_str()),
            Some("node-279")
        );
        assert_child_labels(&applier, &same_frame_ids);
    }

    // 2. Remove across multiple slab chunks, give the chunks back, then grow
    //    sequentially again past the reclaimed chunk boundary.
    let wide = compose_children(&mut composition, 700, &reused_hits);
    assert_eq!(wide.len(), 700);
    let _shrunk = compose_children(&mut composition, 16, &reused_hits);
    let capacity_after_reclaim = {
        let mut applier = composition.applier_mut();
        applier.trim_recycled_nodes();
        assert_eq!(applier.len(), 17);
        assert_eq!(applier.tombstone_count(), 0);
        applier.capacity()
    };
    assert!(
        capacity_after_reclaim < 700,
        "trim_recycled_nodes should give empty slab chunks back"
    );

    let regrown = compose_children(&mut composition, 340, &reused_hits);
    assert_eq!(regrown.len(), 340);
    assert_child_labels(&composition.applier_mut(), &regrown);
}
