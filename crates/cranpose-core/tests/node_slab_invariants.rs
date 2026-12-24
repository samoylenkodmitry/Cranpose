use std::{
    any::{Any, TypeId},
    cell::Cell,
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
};

use cranpose_core::{
    Applier, ApplierHost, Composition, ConcreteApplierHost, Key, MemoryApplier, Node, NodeDisposal,
    NodeError, NodeId, RecyclableEmit, RecyclableShell, with_current_composer,
};

struct Leaf(u32);

impl Node for Leaf {}

fn leaf_value(applier: &MemoryApplier, id: NodeId) -> Option<u32> {
    let node: &dyn Any = applier.get_ref(id).ok()?;
    node.downcast_ref::<Leaf>().map(|node| node.0)
}

#[derive(Default)]
struct RecyclableLeaf {
    unmounts: Option<Rc<Cell<usize>>>,
    drops: Option<Rc<Cell<usize>>>,
}

impl Drop for RecyclableLeaf {
    fn drop(&mut self) {
        if let Some(drops) = &self.drops {
            drops.set(drops.get() + 1);
        }
    }
}

impl Node for RecyclableLeaf {
    fn unmount(&mut self) {
        if let Some(unmounts) = &self.unmounts {
            unmounts.set(unmounts.get() + 1);
        }
    }

    fn recycle_key(&self) -> Option<TypeId> {
        Some(TypeId::of::<Self>())
    }
}

struct CustomRecycleBucket;

struct CustomKeyLeaf(u32);

impl Node for CustomKeyLeaf {
    fn recycle_key(&self) -> Option<TypeId> {
        Some(TypeId::of::<CustomRecycleBucket>())
    }
}

fn panic_message(payload: Box<dyn Any + Send>) -> String {
    if let Some(msg) = payload.downcast_ref::<&str>() {
        (*msg).to_string()
    } else if let Some(msg) = payload.downcast_ref::<String>() {
        msg.clone()
    } else {
        String::new()
    }
}

// Point (a): boxed lend survives compact() and defers physical compaction until a safe point.
#[test]
fn boxed_lend_survives_compact_and_defers_physical_compaction() {
    let mut applier = MemoryApplier::new();
    let a = applier.create(Box::new(Leaf(1)));
    let b = applier.create(Box::new(Leaf(2)));
    let c = applier.create(Box::new(Leaf(3)));

    applier.remove(c).expect("remove nonrecyclable C");

    {
        let mut held = applier.lend(a).expect("lend boxed A");
        let (node, rest) = held.parts();
        assert_eq!(
            node.as_any_mut().downcast_mut::<Leaf>().map(|leaf| leaf.0),
            Some(1)
        );
        rest.compact();
    }

    assert_eq!(
        leaf_value(&applier, a),
        Some(1),
        "dropping lent A after compact must still read A, not B"
    );
    assert_eq!(
        leaf_value(&applier, b),
        Some(2),
        "B must keep its own value after compact during A's loan"
    );

    // Add one more tombstone so tombstones >= live even after A returns, verify deferred compaction
    // runs at the next safe maintenance point once no dense loan is active.
    let d = applier.create(Box::new(Leaf(4)));
    applier.remove(d).expect("remove D");
    let e = applier.create(Box::new(Leaf(5)));
    applier.remove(e).expect("remove E");
    // Now 2 live (a, b) and 2 tombstones (c, d/e reused slot -> ensure >= 2 free slots):
    let f = applier.create(Box::new(Leaf(6)));
    let g = applier.create(Box::new(Leaf(7)));
    applier.remove(f).expect("remove F");
    applier.remove(g).expect("remove G");
    assert!(applier.tombstone_count() >= 2);

    {
        let mut held = applier.lend(a).expect("lend A before deferred compact");
        held.parts().1.compact();
    }
    assert_eq!(leaf_value(&applier, a), Some(1));
    assert_eq!(leaf_value(&applier, b), Some(2));
    assert!(
        applier.tombstone_count() >= 2,
        "physical compaction stays deferred while dense loan is active"
    );

    applier.end_recycle_frame();
    assert_eq!(
        applier.tombstone_count(),
        0,
        "next safe maintenance point runs deferred compaction"
    );
    assert_eq!(leaf_value(&applier, a), Some(1));
    assert_eq!(leaf_value(&applier, b), Some(2));
}

// Point (a): typed slab lend survives compact() both normally and across panic unwind.
#[test]
fn typed_slab_lend_survives_compact_normally_and_on_unwind() {
    let mut composition = Composition::new(MemoryApplier::new());
    let ids = Rc::new(std::cell::RefCell::new(Vec::new()));
    let ids_out = Rc::clone(&ids);
    composition
        .render(Key(1), move || {
            let emitted = with_current_composer(|composer| {
                let a = composer.with_group(Key(10), |_| composer.emit_node(|| Leaf(10)));
                let b = composer.with_group(Key(20), |_| composer.emit_node(|| Leaf(20)));
                vec![a, b]
            });
            *ids_out.borrow_mut() = emitted;
        })
        .expect("emit two typed slab nodes");
    let ids = ids.take();
    let (a, b) = (ids[0], ids[1]);

    let mut applier = composition.applier_mut();
    let c = applier.create(Box::new(Leaf(30)));
    applier.remove(c).expect("remove expendable boxed C");

    let ran = applier.with_lent_typed::<Leaf, _>(a, |node, rest| {
        assert_eq!(node.0, 10);
        rest.compact();
        true
    });
    assert_eq!(ran, Some(true));
    assert_eq!(
        applier.typed_ref::<Leaf>(a).map(|node| node.0),
        Some(10),
        "typed slab A must not be overwritten by B when compact runs during loan"
    );
    assert_eq!(applier.typed_ref::<Leaf>(b).map(|node| node.0), Some(20));

    let unwound = catch_unwind(AssertUnwindSafe(|| {
        let _: Option<()> = applier.with_lent_typed::<Leaf, ()>(a, |node, rest| {
            assert_eq!(node.0, 10);
            rest.compact();
            panic!("unwind after compact while lent");
        });
    }));
    assert!(unwound.is_err());
    assert_eq!(
        applier.typed_ref::<Leaf>(a).map(|node| node.0),
        Some(10),
        "typed slab A must survive compact followed by panic unwind"
    );
    assert_eq!(applier.typed_ref::<Leaf>(b).map(|node| node.0), Some(20));
}

// Point (b): insert_recycled_node_or_create rejects lent dense and lent high IDs via AlreadyExists.
#[test]
fn insert_recycled_node_rejects_lent_dense_and_high_ids() {
    let mut applier = MemoryApplier::new();
    let dense = applier.create(Box::new(Leaf(1)));

    let dense_fallback = {
        let mut held = applier.lend(dense).expect("lend dense node");
        let (_, rest) = held.parts();
        let inserted = rest.insert_recycled_node_or_create(dense, Box::new(Leaf(99)));
        assert!(
            !inserted.stable_id_reused,
            "lent dense id must remain reserved against recycled insertion"
        );
        assert_ne!(inserted.id, dense);
        assert_eq!(
            inserted.fallback_error,
            Some(NodeError::AlreadyExists { id: dense })
        );
        inserted.id
    };
    assert_eq!(leaf_value(&applier, dense), Some(1));
    assert_eq!(leaf_value(&applier, dense_fallback), Some(99));

    let high = NodeId(2_000_000_000);
    let high_insert = applier.insert_recycled_node_or_create(high, Box::new(Leaf(11)));
    assert!(high_insert.stable_id_reused);
    assert_eq!(applier.node_generation(high), 0);

    {
        let mut held = applier.lend(high).expect("lend high-id node");
        let (_, rest) = held.parts();
        let collision = rest.insert_recycled_node_or_create(high, Box::new(Leaf(88)));
        assert!(
            !collision.stable_id_reused,
            "lent high id must remain reserved against recycled insertion"
        );
        assert_ne!(collision.id, high);
        assert_eq!(
            collision.fallback_error,
            Some(NodeError::AlreadyExists { id: high })
        );
        rest.remove(collision.id)
            .expect("remove fallback high replacement while original stays lent");
    }
    assert_eq!(leaf_value(&applier, high), Some(11));
    assert_eq!(
        applier.node_generation(high),
        0,
        "original high-id node keeps its generation when lent"
    );
}

// Point (c): a recycled shell held outside the pool across compaction loses its retired
// generation record and must get a fresh id instead of reusing the expired id at generation 0.
#[test]
fn recycled_shell_held_across_compaction_does_not_reuse_expired_id() {
    let host = ConcreteApplierHost::new(MemoryApplier::new());
    let first_unmounts = Rc::new(Cell::new(0usize));
    let first_drops = Rc::new(Cell::new(0usize));

    let original_id;
    let reinserted_id;
    {
        let mut applier = host.borrow_typed();
        original_id = applier.create(Box::new(RecyclableLeaf {
            unmounts: Some(Rc::clone(&first_unmounts)),
            drops: Some(Rc::clone(&first_drops)),
        }));
        assert_eq!(applier.node_generation(original_id), 0);

        // Queue a pending disposal for the original (id, generation 0) lifetime while the
        // applier is borrowed, so it flushes when the borrow drops.
        host.dispose_nodes(NodeDisposal::new(vec![(original_id, 0)]))
            .expect("queue deferred disposal for generation 0");

        applier.remove(original_id).expect("remove recyclable leaf");
        assert_eq!(applier.node_generation(original_id), 1);

        let recycled = applier
            .take_recycled_node(TypeId::of::<RecyclableLeaf>())
            .expect("take recycled shell out of pool");
        assert_eq!(recycled.stable_id(), original_id);

        // Compact while the shell is held outside the pool, pruning its retired generation.
        applier.compact();

        let (old_id, node, _) = recycled.into_parts();
        let inserted = applier.insert_recycled_node_or_create(old_id, node);
        assert!(
            !inserted.stable_id_reused,
            "expired retirement record must not allow reusing old id at generation 0"
        );
        assert_ne!(inserted.id, original_id);
        reinserted_id = inserted.id;
    }

    // Deferred disposal for (original_id, 0) has now flushed; the reinserted node must survive.
    assert_eq!(
        first_unmounts.get(),
        0,
        "stale generation-0 disposal must not unmount the reinserted node"
    );
    assert_eq!(
        first_drops.get(),
        0,
        "stale generation-0 disposal must not drop the reinserted node"
    );
    assert!(
        host.borrow_typed().get_ref(reinserted_id).is_ok(),
        "reinserted node under fresh id stays live"
    );
}

// Point (d): create and typed creation skip reserved high IDs when next_stable_id crosses 1e9.
#[test]
fn fresh_allocation_skips_reserved_high_id_at_threshold_boundary() {
    let mut applier = MemoryApplier::new();
    let threshold = NodeId(1_000_000_000);
    let below = NodeId(999_999_999);

    let first = applier.insert_recycled_node_or_create(threshold, Box::new(Leaf(100)));
    assert!(first.stable_id_reused);
    assert_eq!(first.id, threshold);

    let second = applier.insert_recycled_node_or_create(below, Box::new(Leaf(99)));
    assert!(second.stable_id_reused);
    assert_eq!(second.id, below);

    let created = applier.create(Box::new(Leaf(101)));
    assert_ne!(created, threshold, "create must skip reserved high id");
    assert_ne!(created, below);
    assert_eq!(
        leaf_value(&applier, threshold),
        Some(100),
        "live node at 1_000_000_000 must not be overwritten"
    );
    assert_eq!(leaf_value(&applier, below), Some(99));
    assert_eq!(leaf_value(&applier, created), Some(101));

    // Also verify typed emission through Composition skips a pre-reserved next high id.
    let next_high = NodeId(created.0 + 1);
    let pre_reserved = applier.insert_recycled_node_or_create(next_high, Box::new(Leaf(200)));
    assert!(pre_reserved.stable_id_reused);

    let mut composition = Composition::new(applier);
    let emitted_id = Rc::new(Cell::new(None));
    let emitted_out = Rc::clone(&emitted_id);
    composition
        .render(Key(1), move || {
            let id = with_current_composer(|composer| composer.emit_node(|| Leaf(201)));
            emitted_out.set(Some(id));
        })
        .expect("emit typed node across reserved high id");
    let emitted = emitted_id.get().expect("emitted node id");
    assert_ne!(emitted, next_high);
    let applier = composition.applier_mut();
    assert_eq!(leaf_value(&applier, next_high), Some(200));
    assert_eq!(leaf_value(&applier, emitted), Some(201));
}

// Point (e): compacting a TypedSlab<N> remaps pooled shells stored under a custom recycle_key != TypeId::of::<N>().
#[test]
fn typed_slab_compaction_remaps_custom_recycle_key_pool() {
    let mut composition = Composition::new(MemoryApplier::new());
    let ids = Rc::new(std::cell::RefCell::new(Vec::new()));
    let ids_out = Rc::clone(&ids);
    composition
        .render(Key(1), move || {
            let emitted = with_current_composer(|composer| {
                let a = composer.with_group(Key(1), |_| composer.emit_node(|| CustomKeyLeaf(1)));
                let b = composer.with_group(Key(2), |_| composer.emit_node(|| CustomKeyLeaf(2)));
                vec![a, b]
            });
            *ids_out.borrow_mut() = emitted;
        })
        .expect("emit two custom-recycle-key typed nodes");
    let ids = ids.take();
    let (a, b) = (ids[0], ids[1]);

    let mut applier = composition.applier_mut();
    applier
        .remove(a)
        .expect("remove A into custom recycle pool");
    let c = applier.create(Box::new(Leaf(3)));
    applier
        .remove(c)
        .expect("remove boxed C so tombstones >= live");

    applier.compact();

    assert_eq!(
        applier.typed_ref::<CustomKeyLeaf>(b).map(|node| node.0),
        Some(2),
        "live B survives compaction"
    );

    let recycled = applier
        .take_recycled_node(TypeId::of::<CustomRecycleBucket>())
        .expect("custom recycle pool retains A across compaction");
    assert_eq!(recycled.stable_id(), a);
    assert_eq!(
        applier.typed_ref::<CustomKeyLeaf>(b).map(|node| node.0),
        Some(2),
        "taking A from custom recycle pool must not steal live B's compacted slab slot"
    );
}

// Point (f): a node mutation callback in emit_recyclable_node_with holds an exclusive borrow of
// the applier's in-place slab slot and can never compose; reentering panics naming that contract.
#[test]
fn reused_recyclable_configure_panics_naming_non_reentrant_contract() {
    let mut composition = Composition::new(MemoryApplier::new());
    let pass = Rc::new(Cell::new(0u32));

    let run_pass = |composition: &mut Composition<MemoryApplier>, pass: &Rc<Cell<u32>>| {
        let pass = Rc::clone(pass);
        composition.render(Key(1), move || {
            with_current_composer(|composer| {
                let _ = composer.emit_recyclable_node_with(
                    || RecyclableLeaf::default(),
                    |_node, emit| {
                        if emit == RecyclableEmit::Reused && pass.get() > 0 {
                            let _ = composer.emit_node(|| Leaf(42));
                        }
                    },
                );
            });
        })
    };

    run_pass(&mut composition, &pass).expect("initial emit");
    pass.set(1);

    let unwound = catch_unwind(AssertUnwindSafe(|| {
        let _ = run_pass(&mut composition, &pass);
    }));
    let payload = unwound.expect_err("reentrant emit inside Reused configure must panic");
    let message = panic_message(payload);
    assert!(
        message.contains("cannot compose or reenter the applier"),
        "reentrant borrow panic must name the non-reentrant callback contract, got: {message:?}"
    );
}

// Point (g): a panic in New(Fresh) or New(Pooled) configure must drop the slab payload on unwind
// instead of leaving an unowned node in the slab.
#[test]
fn panic_in_fresh_or_pooled_configure_frees_slab_payload_on_unwind() {
    let mut composition = Composition::new(MemoryApplier::new());

    // New(Fresh) panic:
    let fresh_drops = Rc::new(Cell::new(0usize));
    let fresh_drops_in = Rc::clone(&fresh_drops);
    let fresh_unwound = catch_unwind(AssertUnwindSafe(|| {
        let _ = composition.render(Key(1), move || {
            let drops = Rc::clone(&fresh_drops_in);
            with_current_composer(|composer| {
                let _ = composer.emit_recyclable_node_with(
                    move || RecyclableLeaf {
                        unmounts: None,
                        drops: Some(drops),
                    },
                    |_node, emit| {
                        assert_eq!(emit, RecyclableEmit::New(RecyclableShell::Fresh));
                        panic!("fresh configure boom");
                    },
                );
            });
        });
    }));
    assert!(fresh_unwound.is_err());
    assert_eq!(
        fresh_drops.get(),
        1,
        "fresh slab payload must drop immediately on unwind while applier stays alive"
    );
    assert_eq!(composition.applier_mut().len(), 0);

    // New(Pooled) panic: first create and recycle a tracked typed node into the slab pool.
    let pooled_drops = Rc::new(Cell::new(0usize));
    let pooled_drops_in = Rc::clone(&pooled_drops);
    let pooled_id = Rc::new(Cell::new(None));
    let pooled_id_out = Rc::clone(&pooled_id);
    composition
        .render(Key(2), move || {
            let drops = Rc::clone(&pooled_drops_in);
            with_current_composer(|composer| {
                let id = composer.emit_recyclable_node(
                    move || RecyclableLeaf {
                        unmounts: None,
                        drops: Some(drops),
                    },
                    |_, _| {},
                );
                pooled_id_out.set(Some(id));
            });
        })
        .expect("create recyclable node for pooling");
    let pooled_id = pooled_id.get().expect("created pooled node");
    {
        let mut applier = composition.applier_mut();
        applier
            .remove(pooled_id)
            .expect("move node into slab recycle pool");
        assert_eq!(applier.debug_recycled_node_count_for::<RecyclableLeaf>(), 1);
        assert_eq!(pooled_drops.get(), 0);
    }

    let pooled_unwound = catch_unwind(AssertUnwindSafe(|| {
        let _ = composition.render(Key(3), move || {
            with_current_composer(|composer| {
                let _ =
                    composer.emit_recyclable_node_with(RecyclableLeaf::default, |_node, emit| {
                        assert_eq!(emit, RecyclableEmit::New(RecyclableShell::Pooled));
                        panic!("pooled configure boom");
                    });
            });
        });
    }));
    assert!(pooled_unwound.is_err());
    assert_eq!(
        pooled_drops.get(),
        1,
        "pooled slab payload must drop immediately on unwind instead of leaking in the slab"
    );
    assert_eq!(composition.applier_mut().len(), 0);
    assert_eq!(
        composition
            .applier_mut()
            .debug_recycled_node_count_for::<RecyclableLeaf>(),
        0
    );
}
