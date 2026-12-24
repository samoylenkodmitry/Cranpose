// An update that holds a dirty node and a dirty node beneath it updates the
// one above first: a node the update of the one above takes out of the scene
// has nothing left to update. That holds also when the record above was made
// after the record of its parent, in a slot an earlier update freed, so the
// records of the two nodes no longer sort by their depth. A dirty node that
// left the tree before the update has nothing to update either.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, NodeId};
use cranpose_render_common::{NodeUpdate, graph_scene::Scene};
use cranpose_ui::{
    Box, BoxSpec, Color, Column, ColumnSpec, Modifier, Size, TestComposition, composable,
    run_test_composition,
};

use crate::scene_probe::{fresh_graph, initial_graph, relayout, solid_rects, with_applier};

const VIEWPORT: Size = Size::new(120.0, 120.0);

// What the test reads back from its composition.
#[derive(Clone, Default)]
struct Probe {
    show_first: Rc<Cell<Option<MutableState<bool>>>>,
    show_second: Rc<Cell<Option<MutableState<bool>>>>,
    show_inner: Rc<Cell<Option<MutableState<bool>>>>,
    first_holder: Rc<Cell<Option<NodeId>>>,
    second_holder: Rc<Cell<Option<NodeId>>>,
    outer: Rc<Cell<Option<NodeId>>>,
    inner: Rc<Cell<Option<NodeId>>>,
}

// A holder of boxes whose records an update frees once `show` turns off.
#[composable(no_skip)]
fn FirstHolder(show: MutableState<bool>, probe: Probe) {
    let holder = Box(
        Modifier::empty().size(Size::new(120.0, 40.0)),
        BoxSpec::default(),
        move || {
            if show.get() {
                for _ in 0..6 {
                    Box(
                        Modifier::empty()
                            .size(Size::new(10.0, 10.0))
                            .background(Color::GREEN),
                        BoxSpec::default(),
                        || {
                            Box(
                                Modifier::empty().size(Size::new(4.0, 4.0)),
                                BoxSpec::default(),
                                || {},
                            );
                        },
                    );
                }
            }
        },
    );
    probe.first_holder.set(Some(holder));
}

// A holder of the outer box, which holds the inner box while `show_inner`
// is on, once `show` turns on. A child from the start keeps the holder a
// layer.
#[composable(no_skip)]
fn SecondHolder(show: MutableState<bool>, probe: Probe) {
    let show_inner = cranpose_core::rememberMutableStateOf(|| true);
    probe.show_inner.set(Some(show_inner));
    let held = probe.clone();
    let holder = Box(
        Modifier::empty().size(Size::new(120.0, 60.0)),
        BoxSpec::default(),
        move || {
            Box(
                Modifier::empty().size(Size::new(4.0, 4.0)),
                BoxSpec::default(),
                || {},
            );
            if !show.get() {
                return;
            }
            let probe = held.clone();
            let outer = Box(
                Modifier::empty()
                    .size(Size::new(60.0, 40.0))
                    .background(Color::BLUE),
                BoxSpec::default(),
                move || {
                    if show_inner.get() {
                        let inner = Box(
                            Modifier::empty()
                                .size(Size::new(20.0, 20.0))
                                .background(Color::RED),
                            BoxSpec::default(),
                            || {},
                        );
                        probe.inner.set(Some(inner));
                    }
                },
            );
            held.outer.set(Some(outer));
        },
    );
    probe.second_holder.set(Some(holder));
}

#[test]
fn a_dirty_node_that_leaves_with_the_update_of_its_parent_updates_in_place() {
    let probe = Probe::default();
    let composed = probe.clone();
    let mut composition = run_test_composition(move || {
        let probe = composed.clone();
        Column(
            Modifier::empty().size(VIEWPORT),
            ColumnSpec::default(),
            move || {
                let show_first = cranpose_core::rememberMutableStateOf(|| true);
                let show_second = cranpose_core::rememberMutableStateOf(|| false);
                probe.show_first.set(Some(show_first));
                probe.show_second.set(Some(show_second));
                FirstHolder(show_first, probe.clone());
                SecondHolder(show_second, probe.clone());
            },
        );
    });
    let root = composition.root().expect("a root");
    let mut scene = initial_graph(&mut composition, root, VIEWPORT);

    // The first holder lets go of its records; the outer box then takes their
    // slots, which lie before the record of the second holder.
    probe.show_first.get().expect("composed").set(false);
    let first_holder = probe.first_holder.get().expect("the first holder");
    update(
        &mut composition,
        root,
        &mut scene,
        &[(first_holder, NodeUpdate::Content)],
    );
    probe.show_second.get().expect("composed").set(true);
    let second_holder = probe.second_holder.get().expect("the second holder");
    update(
        &mut composition,
        root,
        &mut scene,
        &[(second_holder, NodeUpdate::Content)],
    );
    let outer = probe.outer.get().expect("the outer box");
    let inner = probe.inner.get().expect("the inner box");

    // The inner box draws anew and leaves the outer box in one update.
    probe.show_inner.get().expect("composed").set(false);
    update(
        &mut composition,
        root,
        &mut scene,
        &[(inner, NodeUpdate::Draws), (outer, NodeUpdate::Content)],
    );
    assert_eq!(
        solid_rects(&scene),
        solid_rects(&fresh_graph(&mut composition, root)),
        "the update paints what a fresh scene paints"
    );
}

#[test]
fn a_dirty_node_that_left_the_tree_updates_in_place() {
    let probe = Probe::default();
    let composed = probe.clone();
    let mut composition = run_test_composition(move || {
        let probe = composed.clone();
        Column(
            Modifier::empty().size(VIEWPORT),
            ColumnSpec::default(),
            move || {
                let show_second = cranpose_core::rememberMutableStateOf(|| true);
                probe.show_second.set(Some(show_second));
                SecondHolder(show_second, probe.clone());
            },
        );
    });
    let root = composition.root().expect("a root");
    let mut scene = initial_graph(&mut composition, root, VIEWPORT);
    let outer = probe.outer.get().expect("the outer box");
    let holder = probe.second_holder.get().expect("the holder");

    // The scene lets go of the outer box; a pass that ran before it left
    // still names it.
    probe.show_second.get().expect("composed").set(false);
    update(
        &mut composition,
        root,
        &mut scene,
        &[(holder, NodeUpdate::Content)],
    );
    update(
        &mut composition,
        root,
        &mut scene,
        &[(outer, NodeUpdate::Content), (holder, NodeUpdate::Moved)],
    );
    assert_eq!(
        solid_rects(&scene),
        solid_rects(&fresh_graph(&mut composition, root)),
        "the update paints what a fresh scene paints"
    );
}

// Composes and lays out again, then updates `scene` in place for the nodes
// of `dirty`.
fn update(
    composition: &mut TestComposition,
    root: NodeId,
    scene: &mut Scene,
    dirty: &[(NodeId, NodeUpdate)],
) {
    relayout(composition, root, VIEWPORT);
    with_applier(composition, |applier| {
        assert!(
            scene.update_from_applier(applier, root, dirty),
            "the update applies in place"
        );
    });
}
