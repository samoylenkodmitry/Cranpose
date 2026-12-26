use std::{cell::RefCell, rc::Rc};

use cranpose_core::{MutableState, NodeId, RecordRef};
use cranpose_render_common::{
    graph::{DrawRunNode, LayerNode, PrimitivePhase, RenderNode},
    scene_store::{
        JournalRead, Reach, RecordEvent, RecordEvents, RecordKind, RecordSeed, SceneStore,
        SceneVersion,
    },
};
use cranpose_ui::{BoxSpec, Modifier};
use cranpose_ui_graphics::{Brush, Color, DrawPrimitive, Rect, Size};

use crate::scene_probe::{initial_graph, update_scene};

// A store holding a root layer, which keeps every change.
fn rooted_store() -> SceneStore {
    let mut store = SceneStore::new();
    store.follow(RecordEvents::ALL);
    insert_root(&mut store);
    store
}

// Inserts a root layer into `store`, which holds no records, in its own
// update.
fn insert_root(store: &mut SceneStore) {
    store.begin_update();
    store.insert(RecordSeed {
        kind: RecordKind::Layer,
        node: Some(NodeId(1)),
        parent: None,
    });
    store.finish_update();
}

// Adds a layer for `node` under the root and removes it again, in one update
// each.
fn add_and_remove(store: &mut SceneStore, node: NodeId) {
    store.begin_update();
    let child = store.insert(RecordSeed {
        kind: RecordKind::Layer,
        node: Some(node),
        parent: store.root(),
    });
    store.finish_update();
    store.begin_update();
    store.remove_subtree(child);
    store.finish_update();
}

// A reader of a store's changes: the version of the store it read last.
struct Reader(Option<SceneVersion>);

impl Reader {
    // A reader that read `store` as it is now.
    fn of(store: &SceneStore) -> Self {
        Self(Some(store.version()))
    }

    // The changes of `store` since the last read, `None` when lost.
    fn events(&mut self, store: &SceneStore) -> Option<Vec<(RecordEvent, NodeId)>> {
        let read = self.0.replace(store.version());
        match store.changes_since(read) {
            JournalRead::Changes(entries) => Some(
                entries
                    .iter()
                    .map(|entry| (entry.event, entry.node.expect("a node's record")))
                    .collect(),
            ),
            JournalRead::Lost => None,
        }
    }

    // Whether `store` changed since the last read.
    fn changed(&mut self, store: &SceneStore) -> bool {
        store.changed_since(self.0.replace(store.version()))
    }
}

#[test]
fn a_reader_reads_each_change_once() {
    let mut store = rooted_store();
    let mut reader = Reader::of(&store);

    add_and_remove(&mut store, NodeId(2));

    assert_eq!(
        reader.events(&store),
        Some(vec![
            (RecordEvent::Inserted, NodeId(2)),
            (RecordEvent::Removed, NodeId(2)),
        ])
    );
    assert_eq!(reader.events(&store), Some(Vec::new()));
}

#[test]
fn a_reader_further_behind_than_the_journal_keeps_loses_the_changes() {
    let mut store = rooted_store();
    let mut behind = Reader::of(&store);
    let mut current = Reader::of(&store);

    for node in 2..400 {
        add_and_remove(&mut store, NodeId(node));
        assert!(current.events(&store).is_some());
    }

    assert_eq!(behind.events(&store), None);
    add_and_remove(&mut store, NodeId(400));
    assert_eq!(
        behind.events(&store).map(|events| events.len()),
        Some(2),
        "a reader that lost the changes follows the store again"
    );
}

#[test]
fn a_reader_that_reads_once_in_three_updates_keeps_the_changes() {
    let mut store = rooted_store();
    let mut reader = Reader::of(&store);

    for round in 0..20 {
        add_child(&mut store, NodeId(2 + 2 * round));
        add_and_remove(&mut store, NodeId(3 + 2 * round));
        assert_eq!(
            reader.events(&store).map(|events| events.len()),
            Some(3),
            "round {round}: a window that draws once in three updates reads the changes of all three"
        );
    }
}

#[test]
fn a_cleared_store_loses_the_changes() {
    let mut store = rooted_store();
    let mut reader = Reader::of(&store);

    add_and_remove(&mut store, NodeId(2));
    store.clear();

    assert_eq!(reader.events(&store), None);
}

#[test]
fn a_reader_of_another_store_follows_this_one() {
    let first = rooted_store();
    let mut second = rooted_store();
    let mut reader = Reader::of(&first);

    assert_eq!(reader.events(&second), None);
    add_and_remove(&mut second, NodeId(2));
    assert_eq!(reader.events(&second).map(|events| events.len()), Some(2));
}

#[test]
fn a_reader_learns_whether_the_store_changed_while_it_follows_nothing() {
    let mut store = SceneStore::new();
    store.follow(RecordEvents::NONE);
    insert_root(&mut store);
    let mut reader = Reader::of(&store);

    assert!(!reader.changed(&store), "no update came");
    store.begin_update();
    store.finish_update();
    assert!(!reader.changed(&store), "an update wrote nothing");
    add_and_remove(&mut store, NodeId(2));
    assert!(reader.changed(&store), "a record came and went");
    assert!(!reader.changed(&store), "the change was read once");

    for _ in 0..400 {
        store.begin_update();
        store.finish_update();
    }
    assert!(
        !reader.changed(&store),
        "updates that write nothing change nothing, however many came"
    );
    store.clear();
    assert!(reader.changed(&store), "a cleared store changed");
    assert!(
        store.changed_since(None),
        "a reader that read nothing finds a change"
    );
    assert!(
        rooted_store().changed_since(Some(store.version())),
        "a version of another store finds a change"
    );
}

const DOT: Rect = Rect {
    x: 40.0,
    y: 30.0,
    width: 8.0,
    height: 8.0,
};

// A page of node 1 that paints its whole box and then a dot of `dot`.
fn page(dot: Color) -> LayerNode {
    let run = |rect, color| {
        RenderNode::DrawRun(DrawRunNode::new(
            PrimitivePhase::BeforeChildren,
            vec![DrawPrimitive::Rect {
                rect,
                brush: Brush::solid(color),
                stroke: None,
            }],
        ))
    };
    let size = Size::new(200.0, 100.0);
    LayerNode {
        node_id: Some(NodeId(1)),
        size,
        children: vec![run(Rect::from_size(size), Color::BLACK), run(DOT, dot)],
        ..Default::default()
    }
}

#[test]
fn a_page_described_again_reports_only_the_draw_that_changed() {
    let mut store = SceneStore::new();
    store.describe(&page(Color::RED));
    store.follow(RecordEvents::ALL);
    let mut reader = Reader::of(&store);

    store.describe(&page(Color::WHITE));
    assert_eq!(
        reader.events(&store),
        Some(vec![(RecordEvent::Redrawn(Reach::Finite(DOT)), NodeId(1))]),
        "the page redrew the dot alone"
    );

    store.describe(&page(Color::WHITE));
    assert_eq!(
        reader.events(&store),
        Some(Vec::new()),
        "the same page changes nothing"
    );
}

#[test]
fn a_page_that_rests_between_changes_reports_only_the_draw_that_changed() {
    let mut store = SceneStore::new();
    store.describe(&page(Color::RED));
    store.follow(RecordEvents::ALL);
    let mut reader = Reader::of(&store);

    for (change, dot) in [Color::WHITE, Color::RED, Color::BLUE]
        .into_iter()
        .enumerate()
    {
        store.trim();
        store.describe(&page(dot));
        assert_eq!(
            reader.events(&store),
            Some(vec![(RecordEvent::Redrawn(Reach::Finite(DOT)), NodeId(1))]),
            "change {change} after a rest redrew the dot alone"
        );
    }
}

#[test]
fn a_reader_that_follows_reaches_again_learns_each_redraw_after() {
    let mut store = SceneStore::new();
    store.describe(&page(Color::RED));
    store.follow(RecordEvents::NONE);
    let mut reader = Reader::of(&store);

    store.describe(&page(Color::WHITE));
    assert!(
        reader.changed(&store),
        "a reader that follows nothing learns that the page changed"
    );
    store.describe(&page(Color::WHITE));
    assert!(
        !reader.changed(&store),
        "a reader that follows nothing learns that the same page changed nothing"
    );

    store.follow(RecordEvents::ALL);
    for (colour, label) in [(Color::RED, "back to red"), (Color::WHITE, "white again")] {
        store.describe(&page(colour));
        assert_eq!(
            reader.events(&store),
            Some(vec![(RecordEvent::Redrawn(Reach::Finite(DOT)), NodeId(1))]),
            "{label}: the page redrew the dot"
        );
    }
}

// A box of two keyed squares, painted in the order `swapped` gives.
fn keyed_squares(swapped: Rc<RefCell<Option<MutableState<bool>>>>) -> cranpose_ui::TestComposition {
    cranpose_ui::run_test_composition(move || {
        let state = cranpose_core::rememberMutableStateOf(|| false);
        *swapped.borrow_mut() = Some(state);
        cranpose_ui::Box(
            Modifier::empty().size(Size::new(100.0, 100.0)),
            BoxSpec::default(),
            move || {
                let colours = [(1, Color::RED), (2, Color::BLUE)];
                let order = if state.get() { [1, 0] } else { [0, 1] };
                for at in order {
                    let (key, colour) = colours[at];
                    cranpose_core::key(key, || {
                        cranpose_ui::Box(
                            Modifier::empty()
                                .size(Size::new(40.0, 40.0))
                                .clip_to_bounds()
                                .background(colour),
                            BoxSpec::default(),
                            || {},
                        );
                    });
                }
            },
        );
    })
}

#[test]
fn a_box_whose_children_swap_places_reports_only_the_displaced_child_changed() {
    let swapped = Rc::default();
    let mut composition = keyed_squares(Rc::clone(&swapped));
    let root = composition.root().expect("a root");
    let viewport = Size::new(120.0, 120.0);
    let mut scene = initial_graph(&mut composition, root, viewport);
    scene.follow(RecordEvents::ALL);
    let read = Some(scene.store().version());

    swapped.borrow().expect("the order").set(true);
    update_scene(&mut composition, root, viewport, &mut scene);
    let changed: Vec<_> = match scene.store().changes_since(read) {
        JournalRead::Changes(entries) => entries
            .iter()
            .filter(|entry| entry.event == RecordEvent::Changed)
            .filter_map(|entry| entry.node)
            .collect(),
        JournalRead::Lost => Vec::new(),
    };
    assert_eq!(changed.len(), 1, "one swapped child covers the overlap");
    assert_ne!(
        changed[0], root,
        "reordering sibling children does not invalidate the whole parent"
    );
}

// A box of four keyed children whose paint order comes from `order`.
fn keyed_row_order(
    order: Rc<RefCell<Option<MutableState<[usize; 4]>>>>,
    ids: Rc<RefCell<[Option<NodeId>; 4]>>,
) -> cranpose_ui::TestComposition {
    cranpose_ui::run_test_composition(move || {
        let state = cranpose_core::rememberMutableStateOf(|| [0, 1, 2, 3]);
        *order.borrow_mut() = Some(state);
        let ids = Rc::clone(&ids);
        cranpose_ui::Box(
            Modifier::empty().size(Size::new(100.0, 100.0)),
            BoxSpec::default(),
            move || {
                for slot in state.get() {
                    let ids = Rc::clone(&ids);
                    cranpose_core::key(slot, move || {
                        let node = cranpose_ui::Box(
                            Modifier::empty()
                                .size(Size::new(20.0, 20.0))
                                .clip_to_bounds()
                                .background(Color::RED),
                            BoxSpec::default(),
                            || {},
                        );
                        ids.borrow_mut()[slot] = Some(node);
                    });
                }
            },
        );
    })
}

fn changed_after_reorder(next_order: [usize; 4]) -> (Vec<NodeId>, [NodeId; 4]) {
    let order = Rc::default();
    let ids = Rc::new(RefCell::new([None; 4]));
    let mut composition = keyed_row_order(Rc::clone(&order), Rc::clone(&ids));
    let root = composition.root().expect("a root");
    let viewport = Size::new(120.0, 120.0);
    let mut scene = initial_graph(&mut composition, root, viewport);
    scene.follow(RecordEvents::ALL);
    let read = Some(scene.store().version());

    order.borrow().expect("the order").set(next_order);
    update_scene(&mut composition, root, viewport, &mut scene);
    let changed = match scene.store().changes_since(read) {
        JournalRead::Changes(entries) => entries
            .iter()
            .filter(|entry| entry.event == RecordEvent::Changed)
            .filter_map(|entry| entry.node)
            .collect(),
        JournalRead::Lost => Vec::new(),
    };
    let resolved = ids.borrow().map(|id| id.expect("child node id"));
    (changed, resolved)
}

#[test]
fn rotating_the_first_child_to_the_end_reports_only_that_child() {
    let (changed, ids) = changed_after_reorder([1, 2, 3, 0]);
    assert_eq!(
        changed,
        vec![ids[0]],
        "moving the first child to the end should report only that child"
    );
}

#[test]
fn swapping_two_middle_children_leaves_parent_and_outer_children_unchanged() {
    let (changed, ids) = changed_after_reorder([0, 2, 1, 3]);
    assert_eq!(changed.len(), 1, "one swapped child covers the swap");
    assert!(
        changed[0] == ids[1] || changed[0] == ids[2],
        "expected one of the two swapped siblings ({:?} or {:?}), got {changed:?}",
        ids[1],
        ids[2]
    );
}

#[test]
fn reordering_owned_leaf_siblings_redrawn_without_touching_distant_sibling() {
    let swapped: Rc<RefCell<Option<MutableState<bool>>>> = Rc::default();
    let swapped_slot = Rc::clone(&swapped);
    let mut composition = cranpose_ui::run_test_composition(move || {
        let state = cranpose_core::rememberMutableStateOf(|| false);
        *swapped_slot.borrow_mut() = Some(state);
        cranpose_ui::Box(
            Modifier::empty().size(Size::new(240.0, 240.0)),
            BoxSpec::default(),
            move || {
                let first = if state.get() { Color::BLUE } else { Color::RED };
                let second = if state.get() { Color::RED } else { Color::BLUE };
                cranpose_ui::Box(
                    Modifier::empty()
                        .offset(10.0, 10.0)
                        .size(Size::new(20.0, 20.0))
                        .background(first),
                    BoxSpec::default(),
                    || {},
                );
                cranpose_ui::Box(
                    Modifier::empty()
                        .offset(100.0, 100.0)
                        .size(Size::new(20.0, 20.0))
                        .background(Color::GREEN),
                    BoxSpec::default(),
                    || {},
                );
                cranpose_ui::Box(
                    Modifier::empty()
                        .offset(190.0, 190.0)
                        .size(Size::new(20.0, 20.0))
                        .background(second),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    });
    let root = composition.root().expect("a root");
    let viewport = Size::new(240.0, 240.0);
    let mut scene = initial_graph(&mut composition, root, viewport);
    scene.follow(RecordEvents::ALL);
    let read = Some(scene.store().version());

    swapped.borrow().expect("the swap state").set(true);
    update_scene(&mut composition, root, viewport, &mut scene);
    let redrawn: Vec<Rect> = match scene.store().changes_since(read) {
        JournalRead::Changes(entries) => entries
            .iter()
            .filter_map(|entry| match entry.event {
                RecordEvent::Redrawn(Reach::Finite(rect)) => Some(rect),
                _ => None,
            })
            .collect(),
        JournalRead::Lost => Vec::new(),
    };
    let untouched = Rect {
        x: 100.0,
        y: 100.0,
        width: 20.0,
        height: 20.0,
    };
    assert_eq!(redrawn.len(), 2, "two swapped owned leaves emit two rects");
    assert!(
        redrawn
            .iter()
            .all(|rect| rect.intersect(untouched).is_none()),
        "untouched middle leaf must not be covered by swapped siblings: {redrawn:?}"
    );
}

// A box that clips a child wider than it, with a width `width` gives.
fn clipping_box(width: Rc<RefCell<Option<MutableState<f32>>>>) -> cranpose_ui::TestComposition {
    cranpose_ui::run_test_composition(move || {
        let state = cranpose_core::rememberMutableStateOf(|| 40.0f32);
        *width.borrow_mut() = Some(state);
        cranpose_ui::Box(
            Modifier::empty().size(Size::new(100.0, 100.0)),
            BoxSpec::default(),
            move || {
                cranpose_ui::Box(
                    Modifier::empty()
                        .size(Size::new(state.get(), 16.0))
                        .clip_to_bounds(),
                    BoxSpec::default(),
                    || {
                        cranpose_ui::Box(
                            Modifier::empty()
                                .required_size(Size::new(40.0, 16.0))
                                .background(Color::RED),
                            BoxSpec::default(),
                            || {},
                        );
                    },
                );
            },
        );
    })
}

#[test]
fn a_clipping_box_that_shrinks_around_a_still_child_reports_its_subtree_changed() {
    let width = Rc::default();
    let mut composition = clipping_box(Rc::clone(&width));
    let root = composition.root().expect("a root");
    let viewport = Size::new(120.0, 120.0);
    let mut scene = initial_graph(&mut composition, root, viewport);
    scene.follow(RecordEvents::ALL);
    let read = Some(scene.store().version());

    width.borrow().expect("the width").set(30.0);
    update_scene(&mut composition, root, viewport, &mut scene);
    let changed = match scene.store().changes_since(read) {
        JournalRead::Changes(entries) => entries
            .iter()
            .any(|entry| entry.event == RecordEvent::Changed),
        JournalRead::Lost => false,
    };
    assert!(changed, "the box cuts less of its child now");
}

#[test]
fn two_stores_with_the_same_updates_keep_versions_apart() {
    let mut first = rooted_store();
    let mut second = rooted_store();

    add_and_remove(&mut first, NodeId(2));
    add_and_remove(&mut second, NodeId(2));

    assert_ne!(first.version(), second.version());
}

#[test]
fn a_handle_taken_before_a_clear_names_no_record_after_it() {
    let mut store = rooted_store();
    let held = store.record_ref(store.root().expect("a root"));

    store.clear();
    store.begin_update();
    store.insert(RecordSeed {
        kind: RecordKind::Layer,
        node: Some(NodeId(9)),
        parent: None,
    });
    store.finish_update();

    assert_eq!(store.resolve(held), None);
}

// Adds a layer under the root in its own update and returns its handle.
fn add_child(store: &mut SceneStore, node: NodeId) -> RecordRef {
    store.begin_update();
    let child = store.insert(RecordSeed {
        kind: RecordKind::Layer,
        node: Some(node),
        parent: store.root(),
    });
    store.finish_update();
    store.record_ref(child)
}

// Removes the record `held` names in its own update: the last row, which the
// update gives back.
fn remove(store: &mut SceneStore, held: RecordRef) {
    store.begin_update();
    store.remove_subtree(store.resolve(held).expect("a live record"));
    store.finish_update();
}

#[test]
fn a_handle_to_a_removed_last_row_names_no_record_after_a_clear() {
    let mut store = rooted_store();
    let first = add_child(&mut store, NodeId(2));
    remove(&mut store, first);
    let held = add_child(&mut store, NodeId(3));
    remove(&mut store, held);

    store.clear();
    insert_root(&mut store);
    for node in 4..8 {
        add_child(&mut store, NodeId(node));
    }

    assert_eq!(store.resolve(held), None);
}
