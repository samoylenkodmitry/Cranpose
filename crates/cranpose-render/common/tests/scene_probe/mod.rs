// What a built scene actually paints, for tests that need to compare the
// scene against the tree it was built from.

use cranpose_core::{MemoryApplier, NodeId};
use cranpose_render_common::{
    NodeUpdate, RenderScene,
    graph::ProjectiveTransform,
    graph_scene::Scene,
    scene_store::{ItemRef, LayerRef},
};
use cranpose_ui::{
    LayoutEngine, MeasureLayoutOptions, Size, TestComposition, measure_layout_with_options,
};
use cranpose_ui_graphics::{Brush, Color, DrawPrimitive, Rect};

// Every string `layer` and the records beneath it paint, in draw order.
pub(crate) fn painted_text(layer: LayerRef<'_>, out: &mut Vec<String>) {
    for item in layer.items() {
        match item {
            ItemRef::Text(text) => out.push(text.render_text.text().to_owned()),
            ItemRef::Run(run) => {
                for primitive in run.primitives() {
                    if let DrawPrimitive::Text(text) = primitive {
                        out.push(text.text.to_string());
                    }
                }
            }
            ItemRef::Layer(child) | ItemRef::Leaf(child) => painted_text(child, out),
            ItemRef::Draw(_) | ItemRef::Shape(_) => {}
        }
    }
}

pub(crate) fn initial_graph(
    composition: &mut TestComposition,
    root: NodeId,
    viewport: Size,
) -> Scene {
    let runtime = composition.runtime_handle();
    let applier = composition.applier_handle();
    applier.borrow().set_runtime_handle(runtime);
    applier
        .compute_layout(root, viewport)
        .expect("composition lays out");
    let mut scene = Scene::new();
    scene.rebuild_from_applier(&mut applier.borrow(), root);
    assert!(scene.root_layer().is_some(), "initial scene");
    applier.borrow().clear_runtime_handle();
    scene
}

pub(crate) fn with_applier<R>(
    composition: &mut TestComposition,
    read: impl FnOnce(&mut MemoryApplier) -> R,
) -> R {
    let runtime = composition.runtime_handle();
    let mut applier = composition.applier_mut();
    applier.set_runtime_handle(runtime);
    let result = read(&mut applier);
    applier.clear_runtime_handle();
    result
}

// Composes and lays out as the app shell does, building neither the
// semantics tree nor the layout tree: the layout tree publishes every window
// origin itself, so a test of what the scene publishes needs it gone.
pub(crate) fn relayout(composition: &mut TestComposition, root: NodeId, viewport: Size) {
    while composition.process_invalid_scopes().expect("recompose") {}
    composition.with_runtime_applier(|applier| {
        let options = MeasureLayoutOptions {
            collect_semantics: false,
            build_layout_tree: false,
        };
        measure_layout_with_options(applier, root, viewport, options).expect("relayout");
    });
}

pub(crate) fn update_scene(
    composition: &mut TestComposition,
    root: NodeId,
    viewport: Size,
    scene: &mut Scene,
) -> Vec<NodeId> {
    update_scene_in_order(composition, root, viewport, scene, |_| {})
}

// Updates `scene` as `update_scene` does, with the updates in the order that
// `arrange` gives them.
pub(crate) fn update_scene_in_order(
    composition: &mut TestComposition,
    root: NodeId,
    viewport: Size,
    scene: &mut Scene,
    arrange: impl FnOnce(&mut [(NodeId, NodeUpdate)]),
) -> Vec<NodeId> {
    relayout(composition, root, viewport);
    with_applier(composition, |applier| {
        let geometry = cranpose_ui::take_geometry_scene_nodes();
        let mut content = geometry.reshaped;
        for &node in &geometry.unplaced {
            content.extend(scene.drawn_parent(node));
        }
        content.extend(cranpose_ui::take_draw_repass_nodes());
        content.extend(applier.take_structural_change_parents_attached_to(root));
        content.sort_unstable();
        content.dedup();
        let moved: Vec<NodeId> = geometry.moved.iter().map(|moved| moved.node).collect();
        let mut layers = Vec::new();
        cranpose_ui::take_layer_property_repass_nodes_into(&mut layers);
        let named = |nodes: &[NodeId], update| -> Vec<_> {
            nodes.iter().map(|&node| (node, update)).collect()
        };
        let mut updates = named(&content, NodeUpdate::Content);
        updates.extend(named(&layers, NodeUpdate::Layer));
        updates.extend(named(&moved, NodeUpdate::Moved));
        arrange(&mut updates);
        assert!(
            scene.update_from_applier(applier, root, &updates),
            "the scoped update applies"
        );
        moved
    })
}

pub(crate) fn fresh_graph(composition: &mut TestComposition, root: NodeId) -> Scene {
    with_applier(composition, |applier| {
        let mut scene = Scene::new();
        scene.rebuild_from_applier(applier, root);
        assert!(scene.root_layer().is_some(), "fresh scene");
        scene
    })
}

// Each node the scene draws, whether it draws through a layer of its own or
// in its parent's, where it lands in the window, and each rectangle and text
// it paints there.
pub(crate) fn picture(graph: &Scene) -> Vec<String> {
    fn items(layer: LayerRef<'_>, transform: ProjectiveTransform, out: &mut Vec<String>) {
        for item in layer.items() {
            match item {
                ItemRef::Layer(layer) => walk_layer(layer, transform, out),
                ItemRef::Leaf(leaf) => {
                    let transform = leaf.transform_to_parent().then(transform);
                    out.push(format!(
                        "inline {:?} at {:?}",
                        leaf.node_id(),
                        transform.bounds_for_rect(leaf.node_rect())
                    ));
                    items(leaf, transform, out);
                }
                ItemRef::Run(run) => rect_lines(run.primitives(), transform, out),
                ItemRef::Shape(shape) => rect_lines(shape.primitives(), transform, out),
                ItemRef::Text(text) => {
                    out.push(format!(
                        "text {} at {:?}",
                        text.render_text.text(),
                        transform.bounds_for_rect(text.rect())
                    ));
                }
                ItemRef::Draw(_) => {}
            }
        }
    }
    fn rect_lines(
        primitives: impl Iterator<Item = DrawPrimitive>,
        transform: ProjectiveTransform,
        out: &mut Vec<String>,
    ) {
        for primitive in primitives {
            if let DrawPrimitive::Rect { rect, brush, .. } = primitive {
                out.push(format!(
                    "rect {:?} {brush:?}",
                    transform.bounds_for_rect(rect)
                ));
            }
        }
    }
    fn walk_layer(layer: LayerRef<'_>, parent: ProjectiveTransform, out: &mut Vec<String>) {
        let transform = layer.transform_to_parent().then(parent);
        out.push(format!(
            "layer {:?} at {:?} alpha {}",
            layer.node_id(),
            transform.bounds_for_rect(layer.node_rect()),
            layer.opacity()
        ));
        items(layer, transform, out);
    }
    let mut out = Vec::new();
    walk_layer(
        graph.root_layer().expect("a scene"),
        ProjectiveTransform::identity(),
        &mut out,
    );
    out
}

// Every solid rectangle color `scene` paints, in draw order.
pub(crate) fn solid_rect_colors(scene: &Scene) -> Vec<Color> {
    solid_rects(scene)
        .into_iter()
        .map(|(_, color)| color)
        .collect()
}

// Every solid rectangle `scene` paints, in its record's space, with its
// color, in draw order.
pub(crate) fn solid_rects(scene: &Scene) -> Vec<(Rect, Color)> {
    let mut rects = Vec::new();
    painted_solid_rects(scene.root_layer().expect("a scene"), &mut rects);
    rects
}

fn painted_solid_rects(layer: LayerRef<'_>, rects: &mut Vec<(Rect, Color)>) {
    for item in layer.items() {
        let primitives: Vec<DrawPrimitive> = match item {
            ItemRef::Layer(child) | ItemRef::Leaf(child) => {
                painted_solid_rects(child, rects);
                continue;
            }
            ItemRef::Run(run) => run.primitives().collect(),
            ItemRef::Shape(shape) => shape.primitives().collect(),
            ItemRef::Draw(draw) => vec![draw.primitive.clone()],
            ItemRef::Text(_) => continue,
        };
        rects.extend(
            primitives
                .into_iter()
                .filter_map(|primitive| match primitive {
                    DrawPrimitive::Rect {
                        rect,
                        brush: Brush::Solid(color),
                        ..
                    } => Some((rect, color)),
                    _ => None,
                }),
        );
    }
}
