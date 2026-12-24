use cranpose_core::{
    NodeId,
    collections::{growth_slack::GrowthSlack, ordered_nodes::OrderedNodes},
};

// Ids as a page hands them to one pass: neighbours, the same node of each row
// of a long list, and ids far apart.
fn named(count: usize) -> [Vec<NodeId>; 3] {
    [1, 512, 65_537].map(|step| (0..count).rev().map(|index| NodeId(index * step)).collect())
}

fn assert_holds(nodes: &mut OrderedNodes<usize>, ids: &[NodeId]) {
    assert_eq!(
        nodes.nodes().collect::<Vec<_>>(),
        ids,
        "the order they came in"
    );
    for (value, &id) in ids.iter().enumerate() {
        assert_eq!(nodes.value(id), Some(&mut { value }), "{id:?}");
    }
    assert_eq!(nodes.value(NodeId(usize::MAX)), None, "a node never named");
}

fn name(nodes: &mut OrderedNodes<usize>, ids: &[NodeId]) {
    for (value, &id) in ids.iter().enumerate() {
        assert_eq!(nodes.add(id, value), None, "{id:?} is new");
        let held = nodes.add(id, usize::MAX);
        assert_eq!(
            held,
            Some(&mut { value }),
            "named again, it keeps its value"
        );
    }
}

#[test]
fn nodes_come_back_in_the_order_they_were_named() {
    for ids in named(3_000) {
        let mut nodes = OrderedNodes::default();
        assert!(nodes.is_empty() && nodes.value(ids[0]).is_none());
        name(&mut nodes, &ids);
        assert_holds(&mut nodes, &ids);
    }
}

#[test]
fn a_pass_holds_more_nodes_than_the_room_it_asked_for() {
    for ids in named(200) {
        let mut nodes = OrderedNodes::default();
        for room in [0, 1, 7, 200, 5_000] {
            nodes.clear_for(room);
            assert!(nodes.is_empty() && nodes.value(ids[0]).is_none());
            name(&mut nodes, &ids);
            assert_holds(&mut nodes, &ids);
        }
    }
}

#[test]
fn a_trim_keeps_the_nodes_and_an_empty_table_takes_new_ones() {
    let [ids, ..] = named(40);
    let mut nodes = OrderedNodes::default();
    nodes.clear_for(100_000);
    name(&mut nodes, &ids);
    nodes.trim_growth_slack();
    assert_holds(&mut nodes, &ids);
    nodes.clear_for(0);
    nodes.trim_growth_slack();
    assert!(nodes.is_empty());
    name(&mut nodes, &ids);
    assert_holds(&mut nodes, &ids);
}
