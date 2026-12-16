// Leaves without layer properties of their own draw in their parent's
// layer. A scene update that gives such a leaf a layer, takes it away,
// gives it a child or changes what it draws leaves the scene as a fresh
// build makes it, and a cached layer above the leaf sees the change.

use std::cell::Cell;

use cranpose_core::MutableState;
use cranpose_render_common::{
    graph::ProjectiveTransform,
    graph_scene::Scene,
    scene_store::{ItemRef, LayerRef},
};
use cranpose_ui::{
    Box, BoxSpec, Color, Column, ColumnSpec, Modifier, Size, Text, TextStyle, run_test_composition,
};
use cranpose_ui_graphics::{CompositingStrategy, DrawPrimitive, GraphicsLayer, RoundedCornerShape};

use crate::scene_probe::{fresh_graph, initial_graph, update_scene};

const VIEWPORT: Size = Size::new(240.0, 160.0);
const FILL: Color = Color(0.3, 0.5, 0.9, 1.0);

// Each node the scene draws, whether it draws through a layer of its own or
// in its parent's, where it lands in the window, and each rectangle and text
// it paints there.
fn picture(graph: &Scene) -> Vec<String> {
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
                        transform.bounds_for_rect(text.rect)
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

// Whether the scene draws `text` through a layer of its own.
fn text_has_layer(graph: &Scene, text: &str) -> bool {
    fn search(layer: LayerRef<'_>, text: &str, in_layer: bool) -> Option<bool> {
        let owned = layer.owned_leaves();
        layer
            .items()
            .enumerate()
            .find_map(|(pos, item)| match item {
                ItemRef::Layer(layer) => search(layer, text, layer.node_id().is_some()),
                ItemRef::Leaf(leaf) => search(leaf, text, false),
                ItemRef::Text(drawn) if drawn.render_text.text() == text => {
                    let in_owned = owned.iter().any(|leaf| leaf.item_range().contains(&pos));
                    Some(in_layer && !in_owned)
                }
                ItemRef::Text(_) | ItemRef::Draw(_) | ItemRef::Run(_) | ItemRef::Shape(_) => None,
            })
    }
    search(graph.root_layer().expect("a scene"), text, true).expect("the text draws")
}

#[test]
fn a_label_that_takes_and_drops_a_layer_draws_as_a_fresh_scene_does() {
    // Whether the label is faded, and the box's width.
    type States = (MutableState<bool>, MutableState<f32>);
    let states: std::rc::Rc<Cell<Option<States>>> = std::rc::Rc::new(Cell::new(None));
    let slot = std::rc::Rc::clone(&states);
    let mut composition = run_test_composition(move || {
        let faded = cranpose_core::rememberMutableStateOf(|| false);
        let width = cranpose_core::rememberMutableStateOf(|| 80.0_f32);
        slot.set(Some((faded, width)));
        Column(Modifier::empty(), ColumnSpec::default(), move || {
            let label = if faded.get() {
                Modifier::empty().graphics_layer_value(GraphicsLayer {
                    alpha: 0.5,
                    ..GraphicsLayer::default()
                })
            } else {
                Modifier::empty()
            };
            Text("label", label, TextStyle::default());
            Box(
                Modifier::empty()
                    .size_points(width.get(), 20.0)
                    .background(FILL),
                BoxSpec::default(),
                || {},
            );
            Text("below", Modifier::empty(), TextStyle::default());
        });
    });
    let root = composition.root().expect("root");
    let mut graph = initial_graph(&mut composition, root, VIEWPORT);
    assert!(
        !text_has_layer(&graph, "label"),
        "a label without layer properties draws in its parent's layer"
    );
    let (faded, width) = states.get().expect("states");
    for (fade, wide) in [(true, 80.0), (true, 120.0), (false, 120.0), (false, 60.0)] {
        faded.set(fade);
        width.set(wide);
        update_scene(&mut composition, root, VIEWPORT, &mut graph);
        assert_eq!(
            text_has_layer(&graph, "label"),
            fade,
            "the label draws through a layer exactly while it is faded"
        );
        assert_eq!(
            picture(&graph),
            picture(&fresh_graph(&mut composition, root)),
            "faded {fade}, box {wide} wide: the updated scene is the one a fresh build makes"
        );
    }
}

#[test]
fn a_leaf_that_gains_and_loses_a_child_draws_as_a_fresh_scene_does() {
    let state: std::rc::Rc<Cell<Option<MutableState<bool>>>> = std::rc::Rc::new(Cell::new(None));
    let slot = std::rc::Rc::clone(&state);
    let mut composition = run_test_composition(move || {
        let nested = cranpose_core::rememberMutableStateOf(|| false);
        slot.set(Some(nested));
        Column(Modifier::empty(), ColumnSpec::default(), move || {
            Box(
                Modifier::empty().size_points(100.0, 40.0).background(FILL),
                BoxSpec::default(),
                move || {
                    if nested.get() {
                        Text("inside", Modifier::empty(), TextStyle::default());
                    }
                },
            );
            Text("after", Modifier::empty(), TextStyle::default());
        });
    });
    let root = composition.root().expect("root");
    let mut graph = initial_graph(&mut composition, root, VIEWPORT);
    let nested = state.get().expect("state");
    for show in [true, false, true] {
        nested.set(show);
        update_scene(&mut composition, root, VIEWPORT, &mut graph);
        assert_eq!(
            picture(&graph),
            picture(&fresh_graph(&mut composition, root)),
            "child shown {show}: the updated scene is the one a fresh build makes"
        );
    }
}

// The key the cached pixels of the offscreen column of `graph` go by.
fn cached(graph: &Scene) -> u64 {
    fn find(layer: LayerRef<'_>) -> Option<LayerRef<'_>> {
        if layer.isolation().explicit_offscreen {
            return Some(layer);
        }
        layer.children().find_map(find)
    }
    find(graph.root_layer().expect("a scene"))
        .expect("the offscreen column")
        .target_content_hash()
}

const OFFSCREEN: GraphicsLayer = GraphicsLayer {
    compositing_strategy: CompositingStrategy::Offscreen,
    ..GraphicsLayer::DEFAULT
};

#[test]
fn a_cached_layer_misses_when_a_leaf_it_draws_gains_a_child() {
    let state: std::rc::Rc<Cell<Option<MutableState<bool>>>> = std::rc::Rc::new(Cell::new(None));
    let slot = std::rc::Rc::clone(&state);
    let mut composition = run_test_composition(move || {
        let nested = cranpose_core::rememberMutableStateOf(|| false);
        slot.set(Some(nested));
        Column(
            Modifier::empty().graphics_layer_value(OFFSCREEN),
            ColumnSpec::default(),
            move || {
                Box(
                    Modifier::empty().size_points(100.0, 40.0).background(FILL),
                    BoxSpec::default(),
                    move || {
                        if nested.get() {
                            Box(
                                Modifier::empty()
                                    .size_points(10.0, 10.0)
                                    .background(Color::RED),
                                BoxSpec::default(),
                                || {},
                            );
                        }
                    },
                );
            },
        );
    });
    let root = composition.root().expect("root");
    let mut graph = initial_graph(&mut composition, root, VIEWPORT);
    let before = cached(&graph);
    state.get().expect("state").set(true);
    update_scene(&mut composition, root, VIEWPORT, &mut graph);
    assert_ne!(
        cached(&graph),
        before,
        "the column's cached pixels lack the new child, so its key changes"
    );
    assert_eq!(
        picture(&graph),
        picture(&fresh_graph(&mut composition, root))
    );
}

#[test]
fn a_cached_layer_misses_when_a_leaf_it_draws_changes_its_text() {
    let state: std::rc::Rc<Cell<Option<MutableState<&'static str>>>> =
        std::rc::Rc::new(Cell::new(None));
    let slot = std::rc::Rc::clone(&state);
    let mut composition = run_test_composition(move || {
        let label = cranpose_core::rememberMutableStateOf(|| "alpha");
        slot.set(Some(label));
        Column(
            Modifier::empty().graphics_layer_value(OFFSCREEN),
            ColumnSpec::default(),
            move || {
                Text(label.get(), Modifier::empty(), TextStyle::default());
                Text("stays", Modifier::empty(), TextStyle::default());
            },
        );
    });
    let root = composition.root().expect("root");
    let mut graph = initial_graph(&mut composition, root, VIEWPORT);
    let before = cached(&graph);
    let label = state.get().expect("state");
    // A text of the same width: only what the leaf draws changes.
    label.set("omega");
    update_scene(&mut composition, root, VIEWPORT, &mut graph);
    assert_ne!(
        cached(&graph),
        before,
        "the column's cached pixels hold the old text, so its key changes with it"
    );
    label.set("alpha");
    update_scene(&mut composition, root, VIEWPORT, &mut graph);
    assert_eq!(
        cached(&graph),
        before,
        "the same text gives the same key, so the cache can hit again"
    );
    assert_eq!(
        picture(&graph),
        picture(&fresh_graph(&mut composition, root))
    );
}

// Labels that draw a background under their text and a border over it, one
// in its parent's layer and one through a layer of its own. A change of the
// string, the tint or both, an empty string and the way back draw as a
// fresh scene does.
#[test]
fn a_label_between_its_own_draws_redraws_as_a_fresh_scene_does() {
    type States = (MutableState<&'static str>, MutableState<Color>);
    const GREEN: Color = Color(0.1, 0.6, 0.2, 1.0);
    let states: std::rc::Rc<Cell<Option<States>>> = std::rc::Rc::new(Cell::new(None));
    let slot = std::rc::Rc::clone(&states);
    let mut composition = run_test_composition(move || {
        let label = cranpose_core::rememberMutableStateOf(|| "label");
        let tint = cranpose_core::rememberMutableStateOf(|| FILL);
        slot.set(Some((label, tint)));
        Column(Modifier::empty(), ColumnSpec::default(), move || {
            let framed = |modifier: Modifier| {
                modifier.background(tint.get()).border(
                    1.0,
                    Color(0.9, 0.2, 0.1, 1.0),
                    RoundedCornerShape::uniform(2.0),
                )
            };
            Text(label.get(), framed(Modifier::empty()), TextStyle::default());
            let faded = Modifier::empty().graphics_layer_value(GraphicsLayer {
                alpha: 0.5,
                ..GraphicsLayer::default()
            });
            Text(label.get(), framed(faded), TextStyle::default());
        });
    });
    let root = composition.root().expect("root");
    let mut graph = initial_graph(&mut composition, root, VIEWPORT);
    let (label, tint) = states.get().expect("label states");
    for (text, color) in [
        ("label", GREEN),
        ("a longer label", GREEN),
        ("short", FILL),
        ("", FILL),
        ("label", GREEN),
    ] {
        label.set(text);
        tint.set(color);
        update_scene(&mut composition, root, VIEWPORT, &mut graph);
        assert_eq!(
            picture(&graph),
            picture(&fresh_graph(&mut composition, root)),
            "{text:?}"
        );
    }
}

#[test]
fn padded_container_owns_leaves_and_tracks_padding_changes() {
    let pad_state: std::rc::Rc<Cell<Option<MutableState<f32>>>> = std::rc::Rc::new(Cell::new(None));
    let slot = std::rc::Rc::clone(&pad_state);
    let mut composition = run_test_composition(move || {
        let pad = cranpose_core::rememberMutableStateOf(|| 8.0_f32);
        slot.set(Some(pad));
        Column(
            Modifier::empty().background(FILL).padding(pad.get()),
            ColumnSpec::default(),
            move || {
                Text("header", Modifier::empty(), TextStyle::default());
                Box(
                    Modifier::empty()
                        .size_points(12.0, 12.0)
                        .background(Color(0.2, 0.7, 0.4, 1.0)),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    });
    let root = composition.root().expect("root");
    let mut graph = initial_graph(&mut composition, root, VIEWPORT);
    let root_layer = graph.root_layer().expect("root layer");
    assert_eq!(
        root_layer.owned_leaves().len(),
        2,
        "padded Column should own both simple leaf children directly"
    );
    assert_eq!(
        picture(&graph),
        picture(&fresh_graph(&mut composition, root))
    );

    let pad = pad_state.get().expect("pad state");
    for next_pad in [20.0_f32, 0.0_f32, 12.5_f32] {
        pad.set(next_pad);
        update_scene(&mut composition, root, VIEWPORT, &mut graph);
        assert_eq!(
            graph.root_layer().expect("root layer").owned_leaves().len(),
            2,
            "owned leaves stay owned at pad={next_pad}"
        );
        assert_eq!(
            picture(&graph),
            picture(&fresh_graph(&mut composition, root)),
            "scene matches fresh build at pad={next_pad}"
        );
    }
}
