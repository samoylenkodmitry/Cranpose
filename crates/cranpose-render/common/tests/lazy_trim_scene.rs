#![cfg(feature = "embedded-default-font")]

use std::{cell::RefCell, rc::Rc};

use cranpose_core::{MemoryApplier, MutableState, NodeId};
use cranpose_foundation::lazy::{LazyItems, LazyListScope, rememberLazyListState};
use cranpose_render_common::{RenderScene, graph_scene::Scene};
use cranpose_ui::{
    LayoutEngine, LinearArrangement, Modifier, PaddingValues, Size, Text, TextStyle,
    widgets::{LazyColumn, LazyColumnSpec},
};
use scene_probe::painted_text;

use crate::scene_probe;

const VIEWPORT: Size = Size {
    width: 320.0,
    height: 480.0,
};

#[cranpose_ui::composable]
fn TrimmableList(dropped: MutableState<usize>) {
    let state = rememberLazyListState();
    let visible: Vec<usize> = (dropped.get().min(3)..3).collect();
    let keys = visible.clone();
    LazyColumn(
        Modifier::empty().fill_max_size(),
        state,
        LazyColumnSpec::default()
            .content_padding(PaddingValues::new(0.0, 100.0, 0.0, 128.0))
            .vertical_arrangement(LinearArrangement::spaced_by(12.0)),
        move |scope| {
            let bodies = visible.clone();
            scope.item(|| {
                Text(
                    "Header".to_string(),
                    Modifier::empty().fill_max_width().height(40.0),
                    TextStyle::default(),
                );
            });
            scope.items(
                LazyItems::new(bodies.len())
                    .key(move |order: usize| keys.get(order).copied().unwrap_or(order) as u64),
                move |order| {
                    let Some(&body) = bodies.get(order) else {
                        return;
                    };
                    Text(
                        format!("Body {body}"),
                        Modifier::empty().fill_max_width().height(96.0),
                        TextStyle::default(),
                    );
                },
            );
        },
    );
}

// The scope the app shell hands the scoped scene update of `scene`: the
// content of every node the layout pass reshaped or placed anew, of every
// node `scene` draws an unplaced node within and of every parent whose
// child set changed, and the nodes it only moved.
fn scoped_scene_nodes(
    applier: &mut MemoryApplier,
    root: NodeId,
    scene: &Scene,
) -> (Vec<NodeId>, Vec<NodeId>) {
    let mut geometry = cranpose_ui::take_geometry_scene_nodes();
    for &node in &geometry.unplaced {
        geometry.reshaped.extend(scene.drawn_parent(node));
    }
    let mut attached = |ids: Vec<NodeId>, nodes: &mut Vec<NodeId>| {
        for node in ids {
            if let Some(node) = applier.scene_node_attached_to(node, root)
                && !nodes.contains(&node)
            {
                nodes.push(node);
            }
        }
    };
    let mut nodes = Vec::new();
    let mut moved = Vec::new();
    attached(geometry.reshaped, &mut nodes);
    attached(
        geometry.moved.iter().map(|moved| moved.node).collect(),
        &mut moved,
    );
    for node in applier.take_structural_change_parents_attached_to(root) {
        if !nodes.contains(&node) {
            nodes.push(node);
        }
    }
    (nodes, moved)
}

#[test]
fn dropping_leading_keyed_lazy_rows_one_at_a_time_repaints_the_survivors() {
    let dropped_cell: Rc<RefCell<Option<MutableState<usize>>>> = Rc::new(RefCell::new(None));
    let mut composition = cranpose_ui::run_test_composition({
        let dropped_cell = Rc::clone(&dropped_cell);
        move || {
            let dropped = cranpose_core::rememberMutableStateOf(|| 0usize);
            *dropped_cell.borrow_mut() = Some(dropped);
            TrimmableList(dropped);
        }
    });

    let root = composition.root().expect("list root");
    let handle = composition.runtime_handle();
    let mut graph = {
        let applier = composition.applier_handle();
        applier.borrow().set_runtime_handle(handle.clone());
        applier.compute_layout(root, VIEWPORT).expect("layout");
        let mut graph = Scene::new();
        graph.rebuild_from_applier(&mut applier.borrow(), root);
        assert!(graph.root_layer().is_some(), "render graph");
        applier.borrow().clear_runtime_handle();
        graph
    };
    let _ = scoped_scene_nodes(&mut composition.applier_mut(), root, &graph);

    let mut painted = Vec::new();
    painted_text(graph.root_layer().expect("a scene"), &mut painted);
    assert_eq!(
        painted,
        vec![
            "Header".to_string(),
            "Body 0".to_string(),
            "Body 1".to_string(),
            "Body 2".to_string()
        ],
        "every row should paint before the first is dropped"
    );

    let dropped = dropped_cell.borrow().expect("state captured");
    for count in 1..=2usize {
        dropped.set(count);
        while composition
            .process_invalid_scopes()
            .expect("drop the leading lazy row")
        {}

        {
            let applier = composition.applier_handle();
            applier.borrow().set_runtime_handle(handle.clone());
            applier.compute_layout(root, VIEWPORT).expect("relayout");
            let (dirty, moved) = scoped_scene_nodes(&mut applier.borrow(), root, &graph);
            assert!(
                !dirty.is_empty() || !moved.is_empty(),
                "dropping row {} told the scene phase nothing had moved",
                count - 1
            );
            // The app shell hands on each node that the scene draws, also the
            // row that the list let go since.
            let mut drawn = Vec::new();
            graph.node_window_bounds(&mut |node, _| drawn.push(node));
            drawn.retain(|&node| node != root);
            let in_place = graph.update_from_applier(
                &mut applier.borrow(),
                root,
                &dirty
                    .iter()
                    .map(|&id| (id, cranpose_render_common::NodeUpdate::Content))
                    .chain(
                        moved
                            .iter()
                            .chain(&drawn)
                            .map(|&id| (id, cranpose_render_common::NodeUpdate::Moved)),
                    )
                    .collect::<Vec<_>>(),
            );
            assert!(in_place, "the update applies in place");
            applier.borrow().clear_runtime_handle();
        }

        let mut painted = Vec::new();
        painted_text(graph.root_layer().expect("a scene"), &mut painted);
        let mut expected = vec!["Header".to_string()];
        expected.extend((count..3).map(|body| format!("Body {body}")));
        assert_eq!(
            painted, expected,
            "after dropping {count} leading row(s) the renderer must be handed exactly the \
             rows that are left, in order"
        );
    }
}
