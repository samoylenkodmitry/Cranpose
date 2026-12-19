use cranpose_core::{
    Applier, Composition, Key, MemoryApplier, Node, NodeId, with_current_composer,
};

#[derive(Default)]
struct Parent {
    label: u32,
    children: Vec<NodeId>,
}

impl Node for Parent {
    fn insert_child(&mut self, child: NodeId) -> bool {
        self.children.push(child);
        true
    }

    fn remove_child(&mut self, child: NodeId) -> bool {
        self.children.retain(|&id| id != child);
        true
    }
}

struct Leaf(u32);

impl Node for Leaf {}

// Emits a `Parent` and under it a `Leaf` of each label of `leaves`, the
// parent and the leaves each into their own typed slab.
fn compose_slab_nodes(
    composition: &mut Composition<MemoryApplier>,
    leaves: &'static [u32],
) -> (NodeId, Vec<NodeId>) {
    let ids = std::rc::Rc::new(std::cell::RefCell::new(None));
    let out = std::rc::Rc::clone(&ids);
    composition
        .render(Key(1), move || {
            let ids = with_current_composer(|composer| {
                let parent = composer.emit_node(|| Parent {
                    label: 1,
                    ..Parent::default()
                });
                composer.push_parent(parent);
                let leaves = leaves
                    .iter()
                    .map(|&label| {
                        let leaf = composer.emit_node(|| Leaf(label));
                        composer.compose_no_children(leaf, false);
                        leaf
                    })
                    .collect();
                composer.pop_parent();
                (parent, leaves)
            });
            *out.borrow_mut() = Some(ids);
        })
        .expect("compose the slab nodes");
    ids.take().expect("the composition ran")
}

fn parent_label(applier: &MemoryApplier, id: NodeId) -> Option<u32> {
    applier.typed_ref::<Parent>(id).map(|node| node.label)
}

fn leaf_label(applier: &MemoryApplier, id: NodeId) -> Option<u32> {
    applier.typed_ref::<Leaf>(id).map(|node| node.0)
}

// Writes `label` through `typed_mut::<Leaf>`; whether the id read as a `Leaf`.
fn relabel_leaf(applier: &mut MemoryApplier, id: NodeId, label: u32) -> bool {
    applier
        .typed_mut::<Leaf>(id)
        .map(|node| node.0 = label)
        .is_some()
}

#[test]
fn a_typed_read_finds_a_slab_node_as_its_own_type_only() {
    let mut composition = Composition::new(MemoryApplier::new());
    let (parent, leaves) = compose_slab_nodes(&mut composition, &[2]);
    let leaf = leaves[0];
    let mut applier = composition.applier_mut();

    assert_eq!(parent_label(&applier, parent), Some(1));
    assert_eq!(leaf_label(&applier, leaf), Some(2));
    assert_eq!(leaf_label(&applier, parent), None, "a Parent is no Leaf");
    assert_eq!(parent_label(&applier, leaf), None, "a Leaf is no Parent");
    assert!(!relabel_leaf(&mut applier, parent, 9));
    assert!(applier.typed_mut::<Parent>(leaf).is_none());

    assert!(relabel_leaf(&mut applier, leaf, 7));
    assert_eq!(leaf_label(&applier, leaf), Some(7));
    applier
        .typed_mut::<Parent>(parent)
        .expect("the parent reads as a Parent")
        .label = 5;
    assert_eq!(parent_label(&applier, parent), Some(5));
}

#[test]
fn a_typed_read_finds_a_boxed_node_as_its_own_type_only() {
    let mut applier = MemoryApplier::new();
    let leaf = applier.create(Box::new(Leaf(3)));

    assert_eq!(leaf_label(&applier, leaf), Some(3));
    assert_eq!(parent_label(&applier, leaf), None);
    assert!(applier.typed_mut::<Parent>(leaf).is_none());
    assert!(relabel_leaf(&mut applier, leaf, 4));
    assert_eq!(leaf_label(&applier, leaf), Some(4));

    applier.remove(leaf).expect("remove the boxed leaf");
    assert_eq!(
        leaf_label(&applier, leaf),
        None,
        "a removed node reads None"
    );
    assert!(!relabel_leaf(&mut applier, leaf, 5));
}

#[test]
fn a_typed_read_finds_a_high_id_node_as_its_own_type_only() {
    let mut applier = MemoryApplier::new();
    let high = NodeId(2_000_000_000);
    let inserted = applier.insert_recycled_node_or_create(high, Box::new(Leaf(6)));
    assert_eq!(inserted.id, high);

    assert_eq!(leaf_label(&applier, high), Some(6));
    assert_eq!(parent_label(&applier, high), None);
    assert!(applier.typed_mut::<Parent>(high).is_none());
    assert!(relabel_leaf(&mut applier, high, 8));
    assert_eq!(leaf_label(&applier, high), Some(8));

    let missing = NodeId(2_000_000_001);
    assert_eq!(leaf_label(&applier, missing), None);
    assert!(!relabel_leaf(&mut applier, missing, 1));
}

#[test]
fn a_typed_read_of_an_id_never_made_reads_none() {
    let mut applier = MemoryApplier::new();
    let leaf = applier.create(Box::new(Leaf(1)));
    let never = NodeId(leaf.0 + 1000);

    assert_eq!(leaf_label(&applier, never), None);
    assert!(!relabel_leaf(&mut applier, never, 2));
}

#[test]
fn a_run_of_typed_reads_finds_each_node_as_its_own_type_only() {
    let mut composition = Composition::new(MemoryApplier::new());
    let (parent, leaves) = compose_slab_nodes(&mut composition, &[2, 3]);
    let mut applier = composition.applier_mut();
    let boxed = applier.create(Box::new(Leaf(4)));
    let high = NodeId(2_000_000_000);
    let inserted = applier.insert_recycled_node_or_create(high, Box::new(Leaf(5)));
    assert_eq!(inserted.id, high);
    let missing = NodeId(2_000_000_001);

    let mut reads = applier.typed_nodes::<Leaf>();
    let labels: Vec<_> = [leaves[0], parent, leaves[1], boxed, high, missing]
        .into_iter()
        .map(|id| reads.get(id).map(|leaf| leaf.0))
        .collect();
    assert_eq!(
        labels,
        [Some(2), None, Some(3), Some(4), Some(5), None],
        "a Parent read after a Leaf is no Leaf"
    );
}
