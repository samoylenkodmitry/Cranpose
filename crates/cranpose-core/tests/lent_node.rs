use std::{
    any::Any,
    panic::{AssertUnwindSafe, catch_unwind},
};

use cranpose_core::{
    Applier, Composition, Key, MemoryApplier, Node, NodeError, NodeId, with_current_composer,
};

struct Labeled(u32);

impl Node for Labeled {}

fn label(applier: &MemoryApplier, id: NodeId) -> Option<u32> {
    let node: &dyn Any = applier.get_ref(id).ok()?;
    node.downcast_ref::<Labeled>().map(|node| node.0)
}

fn label_of(node: &mut dyn Node) -> u32 {
    node.as_any_mut()
        .downcast_mut::<Labeled>()
        .map_or(0, |node| node.0)
}

#[test]
fn a_lent_node_reads_missing_while_the_applier_serves_the_rest() {
    let mut applier = MemoryApplier::new();
    let lent = applier.create(Box::new(Labeled(1)));
    let other = applier.create(Box::new(Labeled(2)));

    let mut held = applier.lend(lent).expect("a live node lends");
    let (node, rest) = held.parts();
    assert_eq!(label_of(node), 1);
    assert!(matches!(rest.get_ref(lent), Err(NodeError::Missing { .. })));
    assert_eq!(label(rest, other), Some(2));
    let created = rest.create(Box::new(Labeled(3)));
    assert_eq!(label(rest, created), Some(3));
    drop(held);

    assert_eq!(label(&applier, lent), Some(1));
    assert_eq!(label(&applier, other), Some(2));
    assert_eq!(label(&applier, created), Some(3));
}

#[test]
fn a_lent_node_goes_back_when_a_panic_unwinds_through_the_lend() {
    let mut applier = MemoryApplier::new();
    let lent = applier.create(Box::new(Labeled(7)));

    let unwound = catch_unwind(AssertUnwindSafe(|| {
        let mut held = applier.lend(lent).expect("a live node lends");
        let (node, _) = held.parts();
        assert_ne!(
            label_of(node),
            7,
            "the reader fails while it holds the node"
        );
    }));

    assert!(unwound.is_err());
    assert_eq!(label(&applier, lent), Some(7));
}

#[test]
fn a_node_under_a_high_id_lends_and_goes_back() {
    let mut applier = MemoryApplier::new();
    let high = NodeId(2_000_000_000);
    let inserted = applier.insert_recycled_node_or_create(high, Box::new(Labeled(9)));
    assert!(inserted.stable_id_reused);

    let mut held = applier.lend(high).expect("a high id node lends");
    let (node, rest) = held.parts();
    assert_eq!(label_of(node), 9);
    assert!(matches!(rest.get_ref(high), Err(NodeError::Missing { .. })));
    drop(held);

    assert_eq!(label(&applier, high), Some(9));
}

#[test]
fn an_id_that_names_no_live_node_lends_nothing() {
    let mut applier = MemoryApplier::new();
    let removed = applier.create(Box::new(Labeled(4)));
    applier.remove(removed).expect("a live node is removed");

    assert!(applier.lend(removed).is_none());
    assert!(applier.lend(NodeId(2_000_000_001)).is_none());
}

#[test]
fn typed_slab_lending_survives_small_chunk_growth_and_compaction() {
    let mut composition = Composition::new(MemoryApplier::new());
    let emit_count = |composition: &mut Composition<MemoryApplier>, count: usize| -> Vec<NodeId> {
        let ids = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let out = std::rc::Rc::clone(&ids);
        composition
            .render(Key(1), move || {
                let emitted = with_current_composer(|composer| {
                    let mut list = Vec::with_capacity(count);
                    for index in 0..count {
                        let key = Key(100 + u64::try_from(index).expect("index fits u64"));
                        let id = composer.with_group(key, |_| {
                            composer.emit_recyclable_node(
                                || Labeled(0),
                                |node, _| {
                                    node.0 = u32::try_from(100 + index).expect("index fits u32");
                                },
                            )
                        });
                        list.push(id);
                    }
                    list
                });
                *out.borrow_mut() = emitted;
            })
            .expect("compose recyclable slab nodes");
        ids.take()
    };

    let small = emit_count(&mut composition, 4);
    {
        let mut applier = composition.applier_mut();
        let updated = applier.with_lent_typed::<Labeled, _>(small[0], |node, rest| {
            assert_eq!(node.0, 100);
            assert!(rest.typed_ref::<Labeled>(small[0]).is_none());
            assert_eq!(rest.typed_ref::<Labeled>(small[3]).map(|n| n.0), Some(103));
            node.0 = 42;
            true
        });
        assert_eq!(updated, Some(true));
        assert_eq!(
            applier.typed_ref::<Labeled>(small[0]).map(|n| n.0),
            Some(42)
        );
    }

    // Grow across 8 -> 32 -> 128 -> 256 (and 8 -> 32 -> 64 on 32-bit) into multiple chunks.
    let large = emit_count(&mut composition, 270);
    {
        let mut applier = composition.applier_mut();
        assert_eq!(
            applier.typed_ref::<Labeled>(large[0]).map(|n| n.0),
            Some(42)
        );
        for (index, id) in large.iter().copied().enumerate().skip(1) {
            assert_eq!(
                applier.typed_ref::<Labeled>(id).map(|n| n.0),
                Some(u32::try_from(100 + index).expect("index fits u32"))
            );
        }
        let lent_tail = applier.with_lent_typed::<Labeled, _>(large[265], |node, rest| {
            assert_eq!(node.0, 365);
            assert_eq!(rest.typed_ref::<Labeled>(large[10]).map(|n| n.0), Some(110));
            node.0 = 999;
            true
        });
        assert_eq!(lent_tail, Some(true));
        assert_eq!(
            applier.typed_ref::<Labeled>(large[265]).map(|n| n.0),
            Some(999)
        );
    }

    // Shrink back to 10 nodes and compact back into a small first chunk.
    let shrunk = emit_count(&mut composition, 10);
    {
        let mut applier = composition.applier_mut();
        applier.clear_recycled_nodes();
        applier.compact();
        assert_eq!(
            applier.typed_ref::<Labeled>(shrunk[0]).map(|n| n.0),
            Some(42)
        );
        for (index, id) in shrunk.iter().copied().enumerate().skip(1) {
            assert_eq!(
                applier.typed_ref::<Labeled>(id).map(|n| n.0),
                Some(u32::try_from(100 + index).expect("index fits u32"))
            );
        }
        let lent_after_compact = applier.with_lent_typed::<Labeled, _>(shrunk[5], |node, _| {
            node.0 = 555;
            true
        });
        assert_eq!(lent_after_compact, Some(true));
        assert_eq!(
            applier.typed_ref::<Labeled>(shrunk[5]).map(|n| n.0),
            Some(555)
        );
    }
}
