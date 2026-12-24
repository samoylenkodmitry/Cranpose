// A node that asks for a node update while a pass applies its commands.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{
    Composition, MemoryApplier, Node, NodeId, key, location_key, pop_parent, push_parent,
    schedule_node_update, with_current_composer,
};

use super::ordered_parent::OrderedParent;

struct Leaf;

impl Node for Leaf {}

#[derive(Clone, Default, PartialEq)]
struct Updates {
    asked: Rc<Cell<usize>>,
    ran: Rc<Cell<usize>>,
}

struct AskingParent {
    held: OrderedParent,
    updates: Updates,
}

impl Node for AskingParent {
    fn insert_child(&mut self, child: NodeId) -> bool {
        let Updates { asked, ran } = self.updates.clone();
        asked.set(asked.get() + 1);
        schedule_node_update(move |_| {
            ran.set(ran.get() + 1);
            Ok(())
        });
        self.held.insert_child(child)
    }

    fn remove_child(&mut self, child: NodeId) -> bool {
        self.held.remove_child(child)
    }

    fn collect_children_into(&self, out: &mut smallvec::SmallVec<[NodeId; 8]>) {
        self.held.collect_children_into(out);
    }

    fn collect_owned_children_into(&self, out: &mut smallvec::SmallVec<[NodeId; 8]>) {
        self.held.collect_owned_children_into(out);
    }

    fn owned_child_index(&self, child: NodeId) -> Option<usize> {
        self.held.owned_child_index(child)
    }
}

#[cranpose_macros::composable]
fn Row(leaves: usize, updates: Updates) {
    let parent = with_current_composer(|composer| {
        composer.emit_node(|| AskingParent {
            held: OrderedParent::default(),
            updates: updates.clone(),
        })
    });
    push_parent(parent);
    for leaf in 0..leaves {
        key(leaf, || {
            with_current_composer(|composer| composer.emit_node(|| Leaf));
        });
    }
    pop_parent();
}

// How often each of `rows` asks in a pass that gives it its first leaf and in
// one that gives it a second.
fn asked_by_a_row(rows: usize) -> [usize; 2] {
    let mut composition = Composition::new(MemoryApplier::new());
    let updates = Updates::default();
    let root = location_key!();
    [1, 2].map(|leaves| {
        let before = updates.asked.get();
        composition
            .render(root, || {
                for row in 0..rows {
                    key(row, || Row(leaves, updates.clone()));
                }
            })
            .expect("render");
        // The runtime holds the updates that the end of the pass asked for.
        composition
            .flush_pending_node_updates()
            .expect("late updates");
        let asked = updates.asked.get();
        assert_eq!(updates.ran.get(), asked, "each update of {rows} rows runs");
        assert_eq!((asked - before) % rows, 0, "{rows} rows ask alike");
        (asked - before) / rows
    })
}

// A pass applies its commands before its end once it holds 4,096 of them.
#[test]
fn a_node_asks_for_an_update_while_a_large_pass_applies_its_commands() {
    let small = asked_by_a_row(10);
    assert!(small.iter().all(|&asked| asked > 0), "{small:?}");
    assert_eq!(asked_by_a_row(5_000), small);
}
