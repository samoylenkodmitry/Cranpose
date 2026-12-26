//! A node the layout pass only moves keeps what its layer drew: the scene
//! update moves the layer, as the app shell routes such nodes, and gives it
//! new layer properties when those changed too.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{MutableState, NodeId};
use cranpose_render_common::{
    graph::ProjectiveTransform,
    graph_scene::Scene,
    scene_store::{ItemRef, LayerRef},
};
use cranpose_ui::{
    Box, BoxSpec, Brush, Canvas, Color, Column, ColumnSpec, GraphicsLayer, LayoutEngine, Modifier,
    Size, TestComposition, Text, TextStyle, composable, run_test_composition,
};
use cranpose_ui_graphics::{DrawPrimitive, Rect};

use crate::scene_probe::fresh_graph;

const VIEWPORT: Size = Size::new(240.0, 240.0);

/// What a test reads back from its composition.
#[derive(Default)]
struct Probe {
    spacer_height: Option<MutableState<f32>>,
    canvas_color: Option<MutableState<Color>>,
    canvas_angle: Option<MutableState<f32>>,
    canvas: Option<NodeId>,
    label_window_rect: Option<MutableState<Rect>>,
}

/// A box as tall as `height`, read in its own scope: a new height
/// recomposes only the spacer, as the gauntlet's tickers do.
#[composable]
fn Spacer(height: MutableState<f32>) {
    Box(
        Modifier::empty().size(Size::new(40.0, height.get())),
        BoxSpec::default(),
        || {},
    );
}

/// A column whose spacer pushes down a canvas and a label that reports its
/// window rect; `draws` counts the canvas's draw calls.
fn moving_column(probe: Rc<RefCell<Probe>>, draws: Rc<Cell<usize>>) -> TestComposition {
    run_test_composition(move || {
        let probe = Rc::clone(&probe);
        let draws = Rc::clone(&draws);
        Column(
            Modifier::empty().size(Size::new(200.0, 200.0)),
            ColumnSpec::default(),
            move || {
                let height = cranpose_core::rememberMutableStateOf(|| 20.0_f32);
                let color = cranpose_core::rememberMutableStateOf(|| Color::RED);
                let angle = cranpose_core::rememberMutableStateOf(|| 0.0_f32);
                let window_rect =
                    cranpose_core::rememberMutableStateOf(|| Rect::from_size(Size::ZERO));
                Spacer(height);
                let draws = Rc::clone(&draws);
                let canvas = Canvas(
                    Modifier::empty()
                        .size(Size::new(40.0, 24.0))
                        .graphics_layer(move || GraphicsLayer {
                            rotation_z: angle.get(),
                            ..Default::default()
                        }),
                    move |scope| {
                        draws.set(draws.get() + 1);
                        scope.draw_rect(Brush::solid(color.get()));
                    },
                );
                Text(
                    "moved label",
                    Modifier::empty()
                        .size(Size::new(80.0, 20.0))
                        .report_window_rect_state(window_rect),
                    TextStyle::default(),
                );
                *probe.borrow_mut() = Probe {
                    spacer_height: Some(height),
                    canvas_color: Some(color),
                    canvas_angle: Some(angle),
                    canvas: Some(canvas),
                    label_window_rect: Some(window_rect),
                };
            },
        );
    })
}

fn initial_graph(composition: &mut TestComposition, root: NodeId) -> Scene {
    composition.with_runtime_applier(|applier| {
        applier.compute_layout(root, VIEWPORT).expect("layout");
        let mut borrowed = applier.borrow();
        let mut graph = Scene::new();
        graph.rebuild_from_applier(&mut borrowed, root);
        assert!(graph.root_layer().is_some(), "initial graph");
        let _ = cranpose_ui::take_geometry_scene_nodes();
        let _ = cranpose_ui::take_draw_repass_nodes();
        let _ = borrowed.take_structural_change_parents_attached_to(root);
        graph
    })
}

fn update_frame(composition: &mut TestComposition, root: NodeId, graph: &mut Scene) -> Vec<NodeId> {
    crate::scene_probe::update_scene(composition, root, VIEWPORT, graph)
}

/// Every solid rectangle and text the graph paints, in window space.
fn painted(layer: LayerRef<'_>, parent: ProjectiveTransform, out: &mut Vec<(Rect, String)>) {
    let transform = layer.transform_to_parent().then(parent);
    for item in layer.items() {
        let primitives: Vec<DrawPrimitive> = match item {
            ItemRef::Layer(child) | ItemRef::Leaf(child) => {
                painted(child, transform, out);
                continue;
            }
            ItemRef::Run(run) => run.primitives().collect(),
            ItemRef::Shape(shape) => shape.primitives().collect(),
            ItemRef::Draw(draw) => vec![draw.primitive.clone()],
            ItemRef::Text(text) => {
                out.push((
                    transform.bounds_for_rect(text.rect()),
                    text.render_text.text().to_owned(),
                ));
                continue;
            }
        };
        out.extend(
            primitives
                .into_iter()
                .filter_map(|primitive| match primitive {
                    DrawPrimitive::Rect {
                        rect,
                        brush: Brush::Solid(color),
                        ..
                    } => Some((transform.bounds_for_rect(rect), format!("{color:?}"))),
                    _ => None,
                }),
        );
    }
}

fn painted_output(graph: &Scene) -> Vec<(Rect, String)> {
    let mut out = Vec::new();
    painted(
        graph.root_layer().expect("a scene"),
        ProjectiveTransform::identity(),
        &mut out,
    );
    out
}

#[test]
fn a_node_that_only_moved_keeps_what_it_drew() {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let draws = Rc::new(Cell::new(0));
    let mut composition = moving_column(Rc::clone(&probe), Rc::clone(&draws));
    let root = composition.root().expect("root");
    let mut graph = initial_graph(&mut composition, root);
    let (height, canvas, window_rect) = {
        let probe = probe.borrow();
        (
            probe.spacer_height.expect("spacer height"),
            probe.canvas.expect("canvas"),
            probe.label_window_rect.expect("label window rect"),
        )
    };
    let drawn = draws.get();
    let label_before = window_rect.get();

    height.set(50.0);
    let moved = update_frame(&mut composition, root, &mut graph);

    assert!(moved.contains(&canvas), "the canvas only moved: {moved:?}");
    assert_eq!(draws.get(), drawn, "a moved canvas keeps its recording");
    let label_after = window_rect.get();
    assert_eq!(
        label_after.y - label_before.y,
        30.0,
        "the moved label publishes its new window rect"
    );
    let fresh = fresh_graph(&mut composition, root);
    assert_eq!(window_rect.get(), label_after, "a fresh scene agrees");
    assert_eq!(
        painted_output(&graph),
        painted_output(&fresh),
        "the moved scene paints what a fresh one does"
    );
}

#[test]
fn a_node_that_moved_and_changed_what_it_draws_draws_again() {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let draws = Rc::new(Cell::new(0));
    let mut composition = moving_column(Rc::clone(&probe), Rc::clone(&draws));
    let root = composition.root().expect("root");
    let mut graph = initial_graph(&mut composition, root);
    let (height, color) = {
        let probe = probe.borrow();
        (
            probe.spacer_height.expect("spacer height"),
            probe.canvas_color.expect("canvas color"),
        )
    };
    let drawn = draws.get();

    height.set(50.0);
    color.set(Color::GREEN);
    update_frame(&mut composition, root, &mut graph);

    assert_eq!(draws.get(), drawn + 1, "the canvas draws its new color");
    let fresh = fresh_graph(&mut composition, root);
    assert_eq!(
        painted_output(&graph),
        painted_output(&fresh),
        "the scene paints the moved canvas in its new color"
    );
}

#[test]
fn a_node_that_moved_and_turned_keeps_what_it_drew() {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let draws = Rc::new(Cell::new(0));
    let mut composition = moving_column(Rc::clone(&probe), Rc::clone(&draws));
    let root = composition.root().expect("root");
    let mut graph = initial_graph(&mut composition, root);
    let (height, angle, canvas) = {
        let probe = probe.borrow();
        (
            probe.spacer_height.expect("spacer height"),
            probe.canvas_angle.expect("canvas angle"),
            probe.canvas.expect("canvas"),
        )
    };
    let drawn = draws.get();

    height.set(50.0);
    angle.set(30.0);
    let moved = update_frame(&mut composition, root, &mut graph);

    assert!(moved.contains(&canvas), "the canvas moved: {moved:?}");
    assert_eq!(
        draws.get(),
        drawn,
        "a canvas that moved and turned keeps its recording"
    );
    let fresh = fresh_graph(&mut composition, root);
    assert_eq!(
        painted_output(&graph),
        painted_output(&fresh),
        "the scene paints the canvas moved and turned"
    );
}

// A scene description that only moves a child changes its parent's
// subtree, so a reader that skips unchanged subtrees draws the child at its
// new place.
#[test]
fn a_described_child_that_only_moves_changes_its_parents_subtree() {
    use cranpose_render_common::{
        graph::{LayerNode, RenderNode},
        scene_store::SceneStore,
    };
    use cranpose_ui_graphics::Point;

    let root_with_child_at = |x: f32| LayerNode {
        node_id: Some(NodeId(1)),
        size: Size::new(100.0, 100.0),
        children: vec![RenderNode::Layer(Box::new(LayerNode {
            node_id: Some(NodeId(2)),
            size: Size::new(10.0, 10.0),
            origin_in_parent: Point::new(x, 0.0),
            transform_to_parent: ProjectiveTransform::translation(x, 0.0),
            ..Default::default()
        }))],
        ..Default::default()
    };
    let mut store = SceneStore::from_layer(&root_with_child_at(10.0));
    let root = store.root().expect("a root");
    let before = store.layer(root).changes();

    store.describe(&root_with_child_at(20.0));

    assert!(
        !before.same_subtree(store.layer(root).changes()),
        "the root's subtree holds the moved child"
    );
}
