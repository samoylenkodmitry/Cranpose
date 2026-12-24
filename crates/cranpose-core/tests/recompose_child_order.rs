use std::{cell::Cell, rc::Rc};

use cranpose_core::{
    Applier, Composition, MemoryApplier, MutableState, Node, NodeId, key, pop_parent, push_parent,
    with_current_composer,
};

use super::ordered_parent::{OrderedParent, ParentTracked};

struct LabelNode {
    label: &'static str,
}
impl super::ordered_parent::FixtureLeaf for LabelNode {}

#[cranpose_macros::composable]
fn Screen(
    add_before_a: MutableState<bool>,
    add_after_virtual: MutableState<bool>,
    parent_id: Rc<Cell<Option<NodeId>>>,
) {
    let parent = with_current_composer(|composer| composer.emit_node(OrderedParent::default));
    parent_id.set(Some(parent));
    push_parent(parent);
    RowA(add_before_a);
    RowB(add_after_virtual);
    pop_parent();
}

#[cranpose_macros::composable]
fn RowA(add_extra: MutableState<bool>) {
    if add_extra.get() {
        Child("a-extra");
    }
    Child("a");
}

#[cranpose_macros::composable]
fn RowB(add_extra: MutableState<bool>) {
    if add_extra.get() {
        Child("b-extra");
    }
    Child("b");
}

#[cranpose_macros::composable]
fn Child(label: &'static str) {
    with_current_composer(|composer| {
        composer.emit_node(|| ParentTracked::new(LabelNode { label }));
    });
}

fn insert_virtual_child(
    composition: &mut Composition<MemoryApplier>,
    parent: NodeId,
    label: &'static str,
    index: usize,
) {
    let mut applier = composition.applier_mut();
    let mut node = ParentTracked::new(LabelNode { label });
    node.is_virtual = true;
    let node_id = applier.create(Box::new(node));
    applier
        .get_mut(node_id)
        .expect("virtual child was inserted")
        .on_attached_to_parent(parent);
    applier
        .with_node::<OrderedParent, _>(parent, |parent| {
            parent.hidden_children.push(node_id);
            parent.insert_child(node_id);
            parent.move_child(parent.children.len() - 1, index);
        })
        .expect("composition root is the virtual parent's parent");
}

fn child_labels(composition: &mut Composition<MemoryApplier>, parent: NodeId) -> Vec<&'static str> {
    let mut applier = composition.applier_mut();
    let children = applier
        .with_node::<OrderedParent, _>(parent, |parent| parent.children.clone())
        .expect("composition root exists");
    children
        .into_iter()
        .map(|child| {
            applier
                .with_node::<ParentTracked<LabelNode>, _>(child, |node| node.label)
                .expect("ordered child exists")
        })
        .collect()
}

#[test]
fn recomposition_preserves_order_around_virtual_children() {
    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let add_before_a = MutableState::with_runtime(false, runtime.clone());
    let add_after_virtual = MutableState::with_runtime(false, runtime);
    let parent_id = Rc::new(Cell::new(None));
    let root_key = cranpose_core::location_key(file!(), line!(), column!());

    composition
        .render(root_key, || {
            Screen(add_before_a, add_after_virtual, Rc::clone(&parent_id));
        })
        .expect("initial composition succeeds");
    let parent = parent_id.get().expect("composition emitted its parent");
    insert_virtual_child(&mut composition, parent, "virtual-before-b", 1);
    insert_virtual_child(&mut composition, parent, "virtual-after-b", 3);
    assert_eq!(
        child_labels(&mut composition, parent),
        ["a", "virtual-before-b", "b", "virtual-after-b"]
    );

    add_before_a.set(true);
    composition
        .process_invalid_scopes()
        .expect("first row recomposes");
    assert_eq!(
        child_labels(&mut composition, parent),
        ["a-extra", "a", "virtual-before-b", "b", "virtual-after-b"]
    );
    add_after_virtual.set(true);
    composition
        .process_invalid_scopes()
        .expect("second row recomposes");
    assert_eq!(
        child_labels(&mut composition, parent),
        [
            "a-extra",
            "a",
            "virtual-before-b",
            "b-extra",
            "b",
            "virtual-after-b"
        ]
    );
    add_before_a.set(false);
    composition
        .process_invalid_scopes()
        .expect("first extra is removed");
    add_after_virtual.set(false);
    composition
        .process_invalid_scopes()
        .expect("second extra is removed");
    assert_eq!(
        child_labels(&mut composition, parent),
        ["a", "virtual-before-b", "b", "virtual-after-b"]
    );
}

#[cranpose_macros::composable]
fn Around(show: MutableState<bool>, parent_id: Rc<Cell<Option<NodeId>>>) {
    let parent = with_current_composer(|composer| composer.emit_node(OrderedParent::default));
    parent_id.set(Some(parent));
    push_parent(parent);
    Child("before");
    Maybe(show);
    Child("after");
    pop_parent();
}

#[cranpose_macros::composable]
fn Maybe(show: MutableState<bool>) {
    if show.get() {
        Child("shown");
    }
}

#[test]
fn content_that_appears_in_an_empty_scope_takes_its_place() {
    let mut composition = Composition::new(MemoryApplier::new());
    let show = MutableState::with_runtime(false, composition.runtime_handle());
    let parent_id = Rc::new(Cell::new(None));
    let root_key = cranpose_core::location_key(file!(), line!(), column!());
    composition
        .render(root_key, || Around(show, Rc::clone(&parent_id)))
        .expect("initial composition succeeds");
    let parent = parent_id.get().expect("composition emitted its parent");

    show.set(true);
    composition
        .process_invalid_scopes()
        .expect("the empty scope recomposes");

    assert_eq!(
        child_labels(&mut composition, parent),
        ["before", "shown", "after"]
    );

    show.set(false);
    composition
        .process_invalid_scopes()
        .expect("the content leaves");
    assert_eq!(child_labels(&mut composition, parent), ["before", "after"]);
}

#[cranpose_macros::composable]
fn Holder(show: MutableState<bool>, parent_id: Rc<Cell<Option<NodeId>>>) {
    let parent = with_current_composer(|composer| composer.emit_node(OrderedParent::default));
    parent_id.set(Some(parent));
    push_parent(parent);
    Child("kept");
    if show.get() {
        Child("removed");
    }
    pop_parent();
}

#[test]
fn a_child_that_its_parent_removes_leaves_the_parent_once() {
    let mut composition = Composition::new(MemoryApplier::new());
    let show = MutableState::with_runtime(true, composition.runtime_handle());
    let parent_id = Rc::new(Cell::new(None));
    let root_key = cranpose_core::location_key(file!(), line!(), column!());
    composition
        .render(root_key, || Holder(show, Rc::clone(&parent_id)))
        .expect("initial composition succeeds");
    let parent = parent_id.get().expect("composition emitted its parent");
    assert_eq!(child_labels(&mut composition, parent), ["kept", "removed"]);

    // `ParentTracked` asserts that a node it detaches was attached.
    show.set(false);
    composition
        .process_invalid_scopes()
        .expect("the parent recomposes without its second child");
    assert_eq!(child_labels(&mut composition, parent), ["kept"]);
}

type Labels = MutableState<Vec<&'static str>>;

// Rows that recompose alone among the children of one parent.
#[cranpose_macros::composable]
fn Rows(rows: Vec<Labels>, parent_id: Rc<Cell<Option<NodeId>>>) {
    let parent = with_current_composer(|composer| composer.emit_node(OrderedParent::default));
    parent_id.set(Some(parent));
    push_parent(parent);
    for labels in rows {
        Row(labels);
    }
    pop_parent();
}

// `apply` applies what the pass queued so far.
#[cranpose_macros::composable]
fn Row(labels: Labels) {
    for label in labels.get() {
        if label == "apply" {
            with_current_composer(|composer| {
                composer
                    .apply_pending_commands()
                    .expect("the queued changes apply");
            });
        } else {
            key(label, move || Child(label));
        }
    }
}

// Shows `before` in rows of one parent, changes every row in one pass and
// returns the labels then.
fn labels_after(before: &[&[&'static str]], after: &[&[&'static str]]) -> Vec<&'static str> {
    let mut composition = Composition::new(MemoryApplier::new());
    let rows: Vec<Labels> = before
        .iter()
        .map(|labels| MutableState::with_runtime(labels.to_vec(), composition.runtime_handle()))
        .collect();
    let parent_id = Rc::new(Cell::new(None));
    let root_key = cranpose_core::location_key(file!(), line!(), column!());
    composition
        .render(root_key, || Rows(rows.clone(), Rc::clone(&parent_id)))
        .expect("initial composition succeeds");
    for (row, labels) in rows.iter().zip(after) {
        row.set(labels.to_vec());
    }
    composition
        .process_invalid_scopes()
        .expect("the rows recompose");
    let parent = parent_id.get().expect("composition emitted its parent");
    child_labels(&mut composition, parent)
}

#[test]
fn rows_that_grow_in_one_pass_keep_their_children_together() {
    assert_eq!(
        labels_after(
            &[&["a"], &["b"], &["c"]],
            &[&["a", "a2", "a3"], &["b", "b2"], &["c0", "c"]]
        ),
        ["a", "a2", "a3", "b", "b2", "c0", "c"]
    );
    assert_eq!(
        labels_after(&[&[], &[], &["c"]], &[&["a", "a2"], &["b"], &["c", "c2"]]),
        ["a", "a2", "b", "c", "c2"]
    );
}

#[test]
fn a_row_that_grows_after_a_row_that_shrinks_keeps_its_place() {
    assert_eq!(
        labels_after(
            &[&["a", "a2"], &["b"], &["c"]],
            &[&[], &["b0", "b", "b2"], &["c"]]
        ),
        ["b0", "b", "b2", "c"]
    );
}

#[test]
fn children_that_change_places_in_a_row_change_them_in_the_parent() {
    assert_eq!(
        labels_after(
            &[&["a", "b", "c", "d"], &["e"]],
            &[&["c", "new", "a", "d", "b"], &["e"]]
        ),
        ["c", "new", "a", "d", "b", "e"]
    );
}

#[test]
fn a_child_that_follows_changes_applied_in_the_body_takes_its_place() {
    assert_eq!(
        labels_after(
            &[&["a", "a2"], &["b"], &["c"]],
            &[&["a2"], &["apply", "b2"], &["c"]]
        ),
        ["a2", "b2", "c"]
    );
}
