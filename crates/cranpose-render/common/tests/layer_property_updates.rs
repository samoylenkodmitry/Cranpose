use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{MutableState, NodeId, mutableStateOf};
use cranpose_render_common::{
    SceneUpdates,
    graph::ProjectiveTransform,
    graph_scene::Scene,
    scene_store::{ItemRef, LayerRef},
};
use cranpose_ui::{
    Box, BoxSpec, Brush, Canvas, Color, GraphicsLayer, Modifier, Size, TestComposition, Text,
    TextStyle, composable, run_test_composition,
};
use cranpose_ui_graphics::{DrawPrimitive, Rect};

const VIEWPORT: Size = Size::new(240.0, 180.0);

type Rectangles = Vec<(Option<NodeId>, Rect, Color)>;
type Texts = Vec<(NodeId, Rect, String)>;

fn initial_graph(composition: &mut TestComposition, root: NodeId) -> Scene {
    crate::scene_probe::initial_graph(composition, root, VIEWPORT)
}

fn initial_root_graph(composition: &mut TestComposition) -> (NodeId, Scene) {
    let root = composition.root().expect("root");
    let graph = initial_graph(composition, root);
    (root, graph)
}

#[composable]
fn RotatingParent<F>(rotation: Rc<Cell<f32>>, parent_id: Rc<Cell<Option<NodeId>>>, content: F)
where
    F: FnMut() + 'static,
{
    let parent = Box(
        Modifier::empty()
            .size(Size::new(120.0, 80.0))
            .graphics_layer(move || GraphicsLayer {
                rotation_z: rotation.get(),
                ..GraphicsLayer::default()
            }),
        BoxSpec::default(),
        content,
    );
    parent_id.set(Some(parent));
}

fn apply_updates(composition: &mut TestComposition, graph: &mut Scene, updates: SceneUpdates<'_>) {
    let root = composition.root().expect("root");
    let runtime = composition.runtime_handle();
    let mut applier = composition.applier_mut();
    applier.set_runtime_handle(runtime);
    assert!(
        graph.update_from_applier(&mut applier, root, updates),
        "the scene takes the update in place"
    );
    applier.clear_runtime_handle();
}

fn graph_output(
    layer: LayerRef<'_>,
    parent_transform: ProjectiveTransform,
    rectangles: &mut Rectangles,
    texts: &mut Texts,
) {
    let transform = layer.transform_to_parent().then(parent_transform);
    for item in layer.items() {
        let (owner, primitives): (_, Vec<DrawPrimitive>) = match item {
            ItemRef::Layer(child) | ItemRef::Leaf(child) => {
                graph_output(child, transform, rectangles, texts);
                continue;
            }
            ItemRef::Run(run) => (
                run.command.map(|command| command.node_id),
                run.primitives().collect(),
            ),
            ItemRef::Shape(shape) => (layer.owner(), shape.primitives().collect()),
            ItemRef::Draw(draw) => (None, vec![draw.primitive.clone()]),
            ItemRef::Text(text) => {
                texts.push((
                    text.node_id(),
                    transform.bounds_for_rect(text.rect()),
                    text.render_text.text().to_owned(),
                ));
                continue;
            }
        };
        rectangles.extend(
            primitives
                .into_iter()
                .filter_map(|primitive| match primitive {
                    DrawPrimitive::Rect {
                        rect,
                        brush: Brush::Solid(color),
                        ..
                    } => Some((owner, transform.bounds_for_rect(rect), color)),
                    _ => None,
                }),
        );
    }
}

fn graph_output_owned(layer: LayerRef<'_>) -> (Rectangles, Texts) {
    let mut rectangles = Vec::new();
    let mut texts = Vec::new();
    graph_output(
        layer,
        ProjectiveTransform::identity(),
        &mut rectangles,
        &mut texts,
    );
    (rectangles, texts)
}

fn layer_for(layer: LayerRef<'_>, node_id: NodeId) -> Option<LayerRef<'_>> {
    if layer.node_id() == Some(node_id) || layer.wraps() == Some(node_id) {
        return Some(layer);
    }
    layer
        .children()
        .filter(|child| child.kind() != cranpose_render_common::scene_store::RecordKind::Leaf)
        .find_map(|child| layer_for(child, node_id))
}

#[test]
fn layer_only_update_keeps_outer_draw_and_child_canvas_recordings() {
    let rotation = Rc::new(Cell::new(0.0_f32));
    let parent_id = Rc::new(Cell::new(None));
    let child_ids = Rc::new(RefCell::new(Vec::new()));
    let outer_behind = Rc::new(Cell::new(0));
    let outer_overlay = Rc::new(Cell::new(0));
    let behind_canvas_draws = Rc::new(Cell::new(0));
    let overlay_canvas_draws = Rc::new(Cell::new(0));

    let draw_rotation = Rc::clone(&rotation);
    let draw_parent_id = Rc::clone(&parent_id);
    let draw_child_ids = Rc::clone(&child_ids);
    let draw_outer_behind = Rc::clone(&outer_behind);
    let draw_outer_overlay = Rc::clone(&outer_overlay);
    let draw_behind_canvas_draws = Rc::clone(&behind_canvas_draws);
    let draw_overlay_canvas_draws = Rc::clone(&overlay_canvas_draws);
    let mut composition = run_test_composition(move || {
        let layer_rotation = Rc::clone(&draw_rotation);
        let before = Rc::clone(&draw_outer_behind);
        let after = Rc::clone(&draw_outer_overlay);
        let parent = Box(
            Modifier::empty()
                .size(Size::new(120.0, 80.0))
                .draw_with_content(move |scope| {
                    before.set(before.get() + 1);
                    scope.draw_rect(Brush::solid(Color::BLUE));
                    scope.draw_content();
                    after.set(after.get() + 1);
                    scope.draw_rect(Brush::solid(Color::WHITE));
                })
                .graphics_layer(move || GraphicsLayer {
                    rotation_z: layer_rotation.get(),
                    ..GraphicsLayer::default()
                }),
            BoxSpec::default(),
            {
                let children = Rc::clone(&draw_child_ids);
                let behind_draws = Rc::clone(&draw_behind_canvas_draws);
                let overlay_draws = Rc::clone(&draw_overlay_canvas_draws);
                move || {
                    let behind_draws = Rc::clone(&behind_draws);
                    let behind = Canvas(
                        Modifier::empty().size(Size::new(40.0, 24.0)),
                        move |scope| {
                            behind_draws.set(behind_draws.get() + 1);
                            scope.draw_rect(Brush::solid(Color::RED));
                        },
                    );
                    let overlay_draws = Rc::clone(&overlay_draws);
                    let overlay = Canvas(
                        Modifier::empty().size(Size::new(40.0, 24.0)),
                        move |scope| {
                            overlay_draws.set(overlay_draws.get() + 1);
                            scope.draw_rect(Brush::solid(Color::GREEN));
                        },
                    );
                    children.borrow_mut().clear();
                    children.borrow_mut().extend([behind, overlay]);
                }
            },
        );
        draw_parent_id.set(Some(parent));
    });

    let (root, mut graph) = initial_root_graph(&mut composition);
    let parent = parent_id.get().expect("outer Box node");
    let children = child_ids.borrow().clone();
    let draws_before = (
        outer_behind.get(),
        outer_overlay.get(),
        behind_canvas_draws.get(),
        overlay_canvas_draws.get(),
    );
    rotation.set(37.0);
    apply_updates(
        &mut composition,
        &mut graph,
        &[(parent, cranpose_render_common::NodeUpdate::Layer)],
    );
    assert_eq!(
        (
            outer_behind.get(),
            outer_overlay.get(),
            behind_canvas_draws.get(),
            overlay_canvas_draws.get(),
        ),
        draws_before,
        "a layer-only update must retain both outer draw phases and child Canvas recordings"
    );
    assert_eq!(children.len(), 2);
    let fresh = crate::scene_probe::fresh_graph(&mut composition, root);
    assert_eq!(
        graph_output_owned(graph.root_layer().expect("a scene")),
        graph_output_owned(fresh.root_layer().expect("a scene")),
        "patched output including transforms matches fresh lowering"
    );
}

#[test]
fn parent_layer_update_republishes_child_text_viewport_geometry() {
    let rotation = Rc::new(Cell::new(0.0_f32));
    let parent_id = Rc::new(Cell::new(None));
    let window_rect = Rc::new(RefCell::new(None::<MutableState<Rect>>));
    let draw_rotation = Rc::clone(&rotation);
    let draw_parent_id = Rc::clone(&parent_id);
    let draw_window_rect = Rc::clone(&window_rect);
    let mut composition = run_test_composition(move || {
        let window_rect = Rc::clone(&draw_window_rect);
        RotatingParent(
            Rc::clone(&draw_rotation),
            Rc::clone(&draw_parent_id),
            move || {
                let sink = cranpose_core::rememberMutableStateOf(|| Rect::from_size(Size::ZERO));
                *window_rect.borrow_mut() = Some(sink);
                Text(
                    "child label",
                    Modifier::empty()
                        .size(Size::new(60.0, 24.0))
                        .report_window_rect_state(sink),
                    TextStyle::default(),
                );
            },
        );
    });

    let (root, mut graph) = initial_root_graph(&mut composition);
    let parent = parent_id.get().expect("parent Box");
    let sink = window_rect.borrow().expect("Text reports its window rect");
    let before = sink.get();
    let before_transform = layer_for(graph.root_layer().expect("a scene"), parent)
        .expect("parent layer")
        .transform_to_parent();
    rotation.set(90.0);
    apply_updates(
        &mut composition,
        &mut graph,
        &[(parent, cranpose_render_common::NodeUpdate::Layer)],
    );
    let after = sink.get();
    assert_ne!(after, before, "the child's viewport moves with its parent");
    let fresh = crate::scene_probe::fresh_graph(&mut composition, root);
    assert_eq!(
        sink.get(),
        after,
        "fresh lowering publishes the same window rect"
    );
    assert_ne!(
        layer_for(graph.root_layer().expect("a scene"), parent)
            .expect("updated parent layer")
            .transform_to_parent(),
        before_transform
    );
    assert_eq!(
        layer_for(graph.root_layer().expect("a scene"), parent)
            .expect("updated parent layer")
            .transform_to_parent(),
        layer_for(fresh.root_layer().expect("a scene"), parent)
            .expect("fresh parent layer")
            .transform_to_parent()
    );
    assert_eq!(
        graph_output_owned(graph.root_layer().expect("a scene")),
        graph_output_owned(fresh.root_layer().expect("a scene")),
        "child text and viewport match fresh lowering"
    );
}

// A node takes a reporter of its window rect and a new rotation in one
// update, which names it for its layer alone: the scene reads the slices the
// node has now, not the note of its old ones.
#[test]
fn a_layer_update_publishes_a_sink_the_node_takes_with_it() {
    let rotation = Rc::new(Cell::new(0.0_f32));
    let parent_id = Rc::new(Cell::new(None::<NodeId>));
    let reporting = Rc::new(Cell::new(None::<MutableState<bool>>));
    let sink = Rc::new(Cell::new(Rect::from_size(Size::ZERO)));
    let (draw_rotation, draw_parent_id, draw_reporting, draw_sink) = (
        Rc::clone(&rotation),
        Rc::clone(&parent_id),
        Rc::clone(&reporting),
        Rc::clone(&sink),
    );
    let mut composition = run_test_composition(move || {
        let on = cranpose_core::remember(|| mutableStateOf(false)).with(|state| *state);
        draw_reporting.set(Some(on));
        let rotation = Rc::clone(&draw_rotation);
        let modifier = Modifier::empty()
            .size(Size::new(120.0, 80.0))
            .graphics_layer(move || GraphicsLayer {
                rotation_z: rotation.get(),
                ..GraphicsLayer::default()
            });
        let modifier = if on.get() {
            modifier.report_window_rect(Rc::clone(&draw_sink))
        } else {
            modifier
        };
        draw_parent_id.set(Some(Box(modifier, BoxSpec::default(), || {})));
    });

    let (root, mut graph) = initial_root_graph(&mut composition);
    let parent = parent_id.get().expect("the Box");
    rotation.set(90.0);
    reporting.get().expect("the state").set(true);
    crate::scene_probe::relayout(&mut composition, root, VIEWPORT);
    apply_updates(
        &mut composition,
        &mut graph,
        &[(parent, cranpose_render_common::NodeUpdate::Layer)],
    );
    let published = sink.get();
    assert_ne!(
        published,
        Rect::from_size(Size::ZERO),
        "the node publishes the sink it took"
    );
    let _fresh = crate::scene_probe::fresh_graph(&mut composition, root);
    assert_eq!(sink.get(), published, "a fresh scene publishes the same");
}

#[test]
fn parent_layer_and_child_content_dirt_are_both_applied() {
    let rotation = Rc::new(Cell::new(0.0_f32));
    let color = Rc::new(Cell::new(Color::RED));
    let parent_id = Rc::new(Cell::new(None::<NodeId>));
    let child_id = Rc::new(Cell::new(None::<NodeId>));
    let draw_rotation = Rc::clone(&rotation);
    let draw_color = Rc::clone(&color);
    let draw_parent_id = Rc::clone(&parent_id);
    let draw_child_id = Rc::clone(&child_id);
    let mut composition = run_test_composition(move || {
        let draw_color = Rc::clone(&draw_color);
        let draw_child_id = Rc::clone(&draw_child_id);
        RotatingParent(
            Rc::clone(&draw_rotation),
            Rc::clone(&draw_parent_id),
            move || {
                let canvas_color = Rc::clone(&draw_color);
                let child = Canvas(
                    Modifier::empty().size(Size::new(40.0, 24.0)),
                    move |scope| scope.draw_rect(Brush::solid(canvas_color.get())),
                );
                draw_child_id.set(Some(child));
            },
        );
    });

    let (root, mut graph) = initial_root_graph(&mut composition);
    let parent = parent_id.get().expect("parent Box id");
    let child = child_id.get().expect("Canvas id");
    let old_transform = layer_for(graph.root_layer().expect("a scene"), parent)
        .expect("parent layer")
        .transform_to_parent();
    rotation.set(43.0);
    color.set(Color::GREEN);
    apply_updates(
        &mut composition,
        &mut graph,
        &[
            (child, cranpose_render_common::NodeUpdate::Content),
            (parent, cranpose_render_common::NodeUpdate::Layer),
        ],
    );
    assert_ne!(
        layer_for(graph.root_layer().expect("a scene"), parent)
            .expect("updated parent layer")
            .transform_to_parent(),
        old_transform,
        "the parent's layer dirt is applied"
    );
    let fresh = crate::scene_probe::fresh_graph(&mut composition, root);
    let actual = graph_output_owned(graph.root_layer().expect("a scene"));
    let expected = graph_output_owned(fresh.root_layer().expect("a scene"));
    assert_eq!(actual, expected, "child content survives parent layer dirt");
    assert!(
        actual.0.iter().any(|(_, _, drawn)| *drawn == Color::GREEN),
        "the child Canvas records its updated color"
    );
}

#[test]
fn parent_content_and_child_layer_dirt_match_a_fresh_rebuild() {
    let parent_color = Rc::new(Cell::new(Color::RED));
    let child_rotation = Rc::new(Cell::new(0.0_f32));
    let parent_id = Rc::new(Cell::new(None::<NodeId>));
    let child_id = Rc::new(Cell::new(None::<NodeId>));
    let draw_color = Rc::clone(&parent_color);
    let draw_rotation = Rc::clone(&child_rotation);
    let draw_parent_id = Rc::clone(&parent_id);
    let draw_child_id = Rc::clone(&child_id);
    let mut composition = run_test_composition(move || {
        let color = Rc::clone(&draw_color);
        let parent = Box(
            Modifier::empty()
                .size(Size::new(120.0, 80.0))
                .draw_behind(move |scope| scope.draw_rect(Brush::solid(color.get()))),
            BoxSpec::default(),
            {
                let rotation = Rc::clone(&draw_rotation);
                let draw_child_id = Rc::clone(&draw_child_id);
                move || {
                    let layer_rotation = Rc::clone(&rotation);
                    let child = Box(
                        Modifier::empty()
                            .size(Size::new(40.0, 24.0))
                            .graphics_layer(move || GraphicsLayer {
                                rotation_z: layer_rotation.get(),
                                ..GraphicsLayer::default()
                            }),
                        BoxSpec::default(),
                        || {
                            Text("child", Modifier::empty(), TextStyle::default());
                        },
                    );
                    draw_child_id.set(Some(child));
                }
            },
        );
        draw_parent_id.set(Some(parent));
    });

    let (root, mut graph) = initial_root_graph(&mut composition);
    let parent = parent_id.get().expect("parent Box id");
    let child = child_id.get().expect("child Box id");
    let old_transform = layer_for(graph.root_layer().expect("a scene"), child)
        .expect("child graphics layer")
        .transform_to_parent();
    parent_color.set(Color::BLUE);
    child_rotation.set(61.0);
    apply_updates(
        &mut composition,
        &mut graph,
        &[
            (parent, cranpose_render_common::NodeUpdate::Content),
            (child, cranpose_render_common::NodeUpdate::Layer),
        ],
    );
    assert_ne!(
        layer_for(graph.root_layer().expect("a scene"), child)
            .expect("updated child layer")
            .transform_to_parent(),
        old_transform,
        "parent content rebuilding must not lose the child's layer change"
    );
    let fresh = crate::scene_probe::fresh_graph(&mut composition, root);
    let actual = graph_output_owned(graph.root_layer().expect("a scene"));
    let expected = graph_output_owned(fresh.root_layer().expect("a scene"));
    assert_eq!(
        actual, expected,
        "content-dirty parent matches a fresh graph"
    );
    assert!(
        actual.0.iter().any(|(_, _, color)| *color == Color::BLUE),
        "the parent draw refreshes its changed color"
    );
}

fn rich_graphics_layer() -> GraphicsLayer {
    use cranpose_ui_graphics::{
        BlendMode, ColorFilter, CompositingStrategy, LayerShape, RenderEffect, RoundedCornerShape,
        TransformOrigin,
    };
    GraphicsLayer {
        alpha: 0.75,
        scale: 1.0,
        scale_x: 1.25,
        scale_y: 0.9,
        rotation_x: 5.0,
        rotation_y: -3.0,
        rotation_z: 15.0,
        camera_distance: 12.0,
        transform_origin: TransformOrigin::new(0.25, 0.75),
        translation_x: 10.0,
        translation_y: -4.0,
        space: None,
        shadow_elevation: 0.0,
        ambient_shadow_color: Color::RED,
        spot_shadow_color: Color::BLUE,
        shape: LayerShape::Rounded(RoundedCornerShape::uniform(8.0)),
        clip: true,
        compositing_strategy: CompositingStrategy::ModulateAlpha,
        blend_mode: BlendMode::DstOut,
        color_filter: Some(ColorFilter::tint(Color::GREEN)),
        render_effect: Some(RenderEffect::blur(4.0)),
        backdrop_effect: Some(RenderEffect::blur(2.0)),
    }
}

fn child_layer_of(scene: &Scene, node: NodeId) -> LayerRef<'_> {
    layer_for(scene.root_layer().expect("a scene"), node).expect("child layer")
}

fn mutable_layer_scene(
    initial: GraphicsLayer,
) -> (TestComposition, Rc<RefCell<GraphicsLayer>>, NodeId) {
    let layer_state = Rc::new(RefCell::new(initial));
    let child_id = Rc::new(Cell::new(None));
    let draw_layer = Rc::clone(&layer_state);
    let draw_child_id = Rc::clone(&child_id);
    let composition = run_test_composition(move || {
        let draw_layer = Rc::clone(&draw_layer);
        let draw_child_id = Rc::clone(&draw_child_id);
        Box(
            Modifier::empty().size(Size::new(120.0, 80.0)),
            BoxSpec::default(),
            move || {
                let draw_layer = Rc::clone(&draw_layer);
                let child = Box(
                    Modifier::empty()
                        .size(Size::new(40.0, 24.0))
                        .graphics_layer(move || draw_layer.borrow().clone()),
                    BoxSpec::default(),
                    || {},
                );
                draw_child_id.set(Some(child));
            },
        );
    });
    let child = child_id.get().expect("child Box");
    (composition, layer_state, child)
}

#[test]
fn hot_and_cold_graphics_layer_updates_keep_fields_facts_and_reach_exact() {
    use std::sync::Arc;

    use cranpose_render_common::scene_store::Reach;
    use cranpose_ui_graphics::{
        BlendMode, ColorFilter, CompositingStrategy, LayerShape, RenderEffect, TransformOrigin,
        space::{LayerSpace, Mat4},
    };

    let initial = rich_graphics_layer();
    let (mut composition, layer_state, child) = mutable_layer_scene(initial.clone());
    let (root, mut graph) = initial_root_graph(&mut composition);
    graph.refresh_reach();
    assert_eq!(child_layer_of(&graph, child).graphics_layer(), &initial);
    assert!(!graph.root_layer().expect("a scene").has_space());
    assert_ne!(graph.root_layer().expect("a scene").reach(), Reach::Unknown);

    let faded = GraphicsLayer {
        alpha: 0.55,
        ..initial.clone()
    };
    *layer_state.borrow_mut() = faded.clone();
    apply_updates(
        &mut composition,
        &mut graph,
        &[(child, cranpose_render_common::NodeUpdate::Layer)],
    );
    assert_eq!(child_layer_of(&graph, child).graphics_layer(), &faded);
    assert_ne!(graph.root_layer().expect("a scene").reach(), Reach::Unknown);

    let hot_updated = GraphicsLayer {
        alpha: 0.4,
        scale: 1.5,
        scale_x: 0.8,
        scale_y: 1.1,
        rotation_x: -10.0,
        rotation_y: 20.0,
        rotation_z: 45.0,
        camera_distance: 16.0,
        transform_origin: TransformOrigin::new(0.0, 1.0),
        translation_x: -18.0,
        translation_y: 22.0,
        ..initial
    };
    *layer_state.borrow_mut() = hot_updated.clone();
    apply_updates(
        &mut composition,
        &mut graph,
        &[(child, cranpose_render_common::NodeUpdate::Layer)],
    );
    assert_eq!(child_layer_of(&graph, child).graphics_layer(), &hot_updated);
    let fresh = crate::scene_probe::fresh_graph(&mut composition, root);
    assert_eq!(
        child_layer_of(&graph, child).graphics_layer(),
        child_layer_of(&fresh, child).graphics_layer()
    );
    graph.refresh_reach();
    assert_ne!(graph.root_layer().expect("a scene").reach(), Reach::Unknown);

    let cold_updated = GraphicsLayer {
        alpha: 0.9,
        space: Some(Arc::new(LayerSpace::Transform(Mat4::IDENTITY))),
        shadow_elevation: 6.0,
        ambient_shadow_color: Color::WHITE,
        spot_shadow_color: Color::GREEN,
        shape: LayerShape::Rectangle,
        clip: false,
        compositing_strategy: CompositingStrategy::Offscreen,
        blend_mode: BlendMode::SrcOver,
        color_filter: Some(ColorFilter::modulate(Color::BLUE)),
        render_effect: Some(RenderEffect::blur(9.0)),
        backdrop_effect: None,
        ..hot_updated
    };
    *layer_state.borrow_mut() = cold_updated.clone();
    apply_updates(
        &mut composition,
        &mut graph,
        &[(child, cranpose_render_common::NodeUpdate::Layer)],
    );
    assert_eq!(
        child_layer_of(&graph, child).graphics_layer(),
        &cold_updated
    );
    assert!(graph.root_layer().expect("a scene").has_space());
    assert_eq!(graph.root_layer().expect("a scene").reach(), Reach::Unknown);
}

#[test]
fn set_graphics_layer_ignores_equal_writes_and_clears_space_on_removal() {
    use std::sync::Arc;

    use cranpose_render_common::scene_store::{RecordKind, RecordSeed, SceneStore};
    use cranpose_ui_graphics::space::{LayerSpace, Mat4};

    let with_space = GraphicsLayer {
        space: Some(Arc::new(LayerSpace::Transform(Mat4::IDENTITY))),
        ..rich_graphics_layer()
    };
    let mut store = SceneStore::new();
    store.begin_update();
    let record = store.insert(RecordSeed {
        kind: RecordKind::Layer,
        node: None,
        parent: None,
    });
    store.set_graphics_layer(record, Some(&with_space));
    store.finish_update();
    assert!(store.layer(record).has_space());

    let before_noop = store.layer(record).changes();
    store.begin_update();
    store.set_graphics_layer(record, Some(&with_space));
    store.finish_update();
    assert!(store.layer(record).changes().same_own(before_noop));

    store.begin_update();
    store.set_graphics_layer(record, None);
    store.finish_update();
    assert_eq!(store.graphics_layer(record), None);
    assert_eq!(
        store.layer(record).graphics_layer(),
        &GraphicsLayer::DEFAULT
    );
    assert!(!store.layer(record).has_space());
}

#[test]
fn set_graphics_layer_compares_float_fields_by_bits() {
    use cranpose_render_common::scene_store::{RecordKind, RecordSeed, SceneStore};
    use cranpose_ui_graphics::TransformOrigin;

    let with_nan = GraphicsLayer {
        alpha: f32::NAN,
        translation_x: 0.0,
        transform_origin: TransformOrigin::new(f32::NAN, 0.5),
        shadow_elevation: f32::NAN,
        ..GraphicsLayer::default()
    };
    let mut store = SceneStore::new();
    store.begin_update();
    let record = store.insert(RecordSeed {
        kind: RecordKind::Layer,
        node: None,
        parent: None,
    });
    store.set_graphics_layer(record, Some(&with_nan));
    store.finish_update();

    let after_first = store.layer(record).changes();
    store.begin_update();
    store.set_graphics_layer(record, Some(&with_nan));
    store.finish_update();
    assert!(
        store.layer(record).changes().same_own(after_first),
        "a repeated NaN field stays unchanged across updates"
    );

    let with_neg_zero = GraphicsLayer {
        translation_x: -0.0,
        ..with_nan
    };
    store.begin_update();
    store.set_graphics_layer(record, Some(&with_neg_zero));
    store.finish_update();
    assert!(
        !store.layer(record).changes().same_own(after_first),
        "a -0.0 field differs from 0.0 by bits"
    );
}
