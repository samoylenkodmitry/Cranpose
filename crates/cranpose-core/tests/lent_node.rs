use std::{
    any::Any,
    panic::{AssertUnwindSafe, catch_unwind},
};

use cranpose_core::{Applier, MemoryApplier, Node, NodeError, NodeId};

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
