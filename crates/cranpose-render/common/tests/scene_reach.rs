// A scene's reach holds everything its records paint, and follows them as
// updates move them or change what they draw.

use std::{cell::RefCell, rc::Rc};

use cranpose_core::{MutableState, NodeId};
use cranpose_render_common::{
    graph::ProjectiveTransform,
    graph_scene::Scene,
    scene_store::{ItemRef, LayerRef, Reach},
};
use cranpose_ui::{
    Box, BoxSpec, Brush, Canvas, Color, Column, ColumnSpec, GraphicsLayer, Modifier, Size,
    TestComposition, run_test_composition,
};
use cranpose_ui_graphics::{DrawPrimitive, Rect};

use crate::scene_probe::{initial_graph, update_scene};

const VIEWPORT: Size = Size::new(240.0, 240.0);

// A column of a spacer `height` tall above a canvas that paints `overhang`
// past each side of its 40 by 24 box.
fn spaced_canvas(
    height: Rc<RefCell<Option<MutableState<f32>>>>,
    overhang: Rc<RefCell<Option<MutableState<f32>>>>,
) -> TestComposition {
    run_test_composition(move || {
        let height = Rc::clone(&height);
        let overhang = Rc::clone(&overhang);
        Column(
            Modifier::empty().size(Size::new(200.0, 200.0)),
            ColumnSpec::default(),
            move || {
                let spacer = cranpose_core::rememberMutableStateOf(|| 20.0_f32);
                let past = cranpose_core::rememberMutableStateOf(|| 6.0_f32);
                *height.borrow_mut() = Some(spacer);
                *overhang.borrow_mut() = Some(past);
                Box(
                    Modifier::empty().size(Size::new(40.0, spacer.get())),
                    BoxSpec::default(),
                    || {},
                );
                Canvas(
                    Modifier::empty().size(Size::new(40.0, 24.0)),
                    move |scope| {
                        let past = past.get();
                        scope.draw_rect_at(
                            Rect {
                                x: -past,
                                y: -past,
                                width: 40.0 + 2.0 * past,
                                height: 24.0 + 2.0 * past,
                            },
                            Brush::solid(Color::RED),
                        );
                    },
                );
            },
        );
    })
}

// The rects `layer` and the records beneath it paint, in the space
// `to_root` maps `layer`'s into.
fn painted(layer: LayerRef<'_>, to_root: ProjectiveTransform, out: &mut Vec<Rect>) {
    for item in layer.items() {
        let primitives: Vec<DrawPrimitive> = match item {
            ItemRef::Layer(child) | ItemRef::Leaf(child) => {
                painted(child, child.transform_to_parent().then(to_root), out);
                continue;
            }
            ItemRef::Run(run) => run.primitives().collect(),
            ItemRef::Shape(shape) => shape.primitives().collect(),
            ItemRef::Draw(draw) => vec![draw.primitive.clone()],
            ItemRef::Text(_) => continue,
        };
        out.extend(
            primitives
                .into_iter()
                .filter_map(|primitive| match primitive {
                    DrawPrimitive::Rect { rect, .. } => Some(to_root.bounds_for_rect(rect)),
                    _ => None,
                }),
        );
    }
}

// The root's reach, checked to hold every rect the scene paints and to
// reach no further than they do.
fn checked_reach(scene: &mut Scene) -> Rect {
    assert_eq!(
        scene.root_layer().map(LayerRef::reach),
        Some(Reach::Unknown),
        "a changed scene's reach waits to be worked out"
    );
    scene.refresh_reach();
    let root = scene.root_layer().expect("a root");
    let mut rects = Vec::new();
    painted(root, ProjectiveTransform::identity(), &mut rects);
    let Reach::Finite(reach) = root.reach() else {
        panic!(
            "a scene of rects reaches a known rect, not {:?}",
            root.reach()
        );
    };
    let union = rects
        .iter()
        .copied()
        .reduce(|a, b| a.union(b))
        .expect("the scene paints");
    assert_eq!(reach, union, "the reach is the rects the scene paints");
    reach
}

#[test]
fn a_scene_reaches_where_its_records_paint_as_updates_move_them() {
    let (height, overhang) = (Rc::default(), Rc::default());
    let mut composition = spaced_canvas(Rc::clone(&height), Rc::clone(&overhang));
    let root: NodeId = composition.root().expect("a root");
    let mut scene = initial_graph(&mut composition, root, VIEWPORT);
    let first = checked_reach(&mut scene);
    assert_eq!(
        (first.x, first.y),
        (-6.0, 14.0),
        "the overhang reaches past"
    );

    height.borrow().expect("the spacer's height").set(120.0);
    update_scene(&mut composition, root, VIEWPORT, &mut scene);
    let moved = checked_reach(&mut scene);
    assert_eq!(moved.y, 114.0, "the canvas moved down");

    overhang.borrow().expect("the overhang").set(1.0);
    update_scene(&mut composition, root, VIEWPORT, &mut scene);
    let redrawn = checked_reach(&mut scene);
    assert_eq!((redrawn.x, redrawn.y), (-1.0, 119.0), "the reach shrank");
}

// A column, clipped when `clip` holds, around a box that casts a shadow.
fn shadowed(clip: bool) -> TestComposition {
    run_test_composition(move || {
        let column = Modifier::empty().size(Size::new(200.0, 200.0));
        Column(
            if clip {
                column.clip_to_bounds()
            } else {
                column
            },
            ColumnSpec::default(),
            || {
                Box(
                    Modifier::empty()
                        .size(Size::new(40.0, 40.0))
                        .graphics_layer(|| GraphicsLayer {
                            shadow_elevation: 8.0,
                            ..Default::default()
                        }),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    })
}

#[test]
fn a_shadow_leaves_the_reach_unknown_until_a_clip_bounds_it() {
    for clip in [false, true] {
        let mut composition = shadowed(clip);
        let root = composition.root().expect("a root");
        let mut scene = initial_graph(&mut composition, root, VIEWPORT);
        scene.refresh_reach();
        let root = scene.root_layer().expect("a root layer");
        let expected = if clip {
            Reach::Finite(Rect::from_size(Size::new(200.0, 200.0)))
        } else {
            Reach::Unknown
        };
        assert_eq!(root.reach(), expected, "clipped: {clip}");
        let caster = std::iter::successors(Some(root), |layer| layer.children().next())
            .find_map(|layer| layer.extent().caster)
            .expect("the box casts a shadow");
        assert_eq!(caster.height, 8.0);
        assert_eq!(
            (caster.bounds.width, caster.bounds.height),
            (40.0, 40.0),
            "the caster is the box"
        );
    }
}

#[test]
fn fresh_nested_backgrounds_and_clips_settle_reach_matching_painted_bounds() {
    let mut composition = run_test_composition(|| {
        Column(
            Modifier::empty().size(Size::new(160.0, 120.0)),
            ColumnSpec::default(),
            || {
                Box(
                    Modifier::empty()
                        .size(Size::new(60.0, 30.0))
                        .background(Color::RED),
                    BoxSpec::default(),
                    || {
                        Box(
                            Modifier::empty()
                                .size(Size::new(20.0, 10.0))
                                .background(Color::BLUE),
                            BoxSpec::default(),
                            || {},
                        );
                    },
                );
                Box(
                    Modifier::empty()
                        .size(Size::new(50.0, 20.0))
                        .clip_to_bounds()
                        .background(Color::GREEN),
                    BoxSpec::default(),
                    || {
                        Box(
                            Modifier::empty()
                                .size(Size::new(90.0, 40.0))
                                .background(Color::WHITE),
                            BoxSpec::default(),
                            || {},
                        );
                    },
                );
            },
        );
    });
    let root = composition.root().expect("a root");
    let mut scene = initial_graph(&mut composition, root, VIEWPORT);
    let child_reaches_before: Vec<_> = scene
        .root_layer()
        .expect("a root")
        .children()
        .map(LayerRef::reach)
        .collect();
    assert_eq!(
        child_reaches_before,
        vec![
            Reach::Finite(Rect::from_size(Size::new(60.0, 30.0))),
            Reach::Finite(Rect::from_size(Size::new(50.0, 20.0))),
        ],
        "fresh container children settle their own clipped reach inline during build"
    );
    scene.refresh_reach();
    let after_refresh = scene.root_layer().expect("a root").reach();
    assert_eq!(
        after_refresh,
        Reach::Finite(Rect {
            x: 0.0,
            y: 0.0,
            width: 60.0,
            height: 50.0,
        }),
        "inline fresh reach clips the second box to 50x20 and unions with 60x30"
    );
}

fn resolve_reaches(layer: LayerRef<'_>) -> (Reach, Reach) {
    use cranpose_render_common::scene_store::LayerOwnReach;
    let (reach, own) = layer.reaches();
    let own_resolved = match own {
        LayerOwnReach::Empty => Reach::Empty,
        LayerOwnReach::SameAsReach => reach,
        LayerOwnReach::Distinct(distinct) => distinct,
    };
    (reach, own_resolved)
}

fn assert_reaches_match(layer: LayerRef<'_>) {
    assert_eq!(
        resolve_reaches(layer),
        (layer.reach(), layer.own_reach()),
        "reaches() matches (reach(), own_reach()) on layer {:?}",
        layer.id()
    );
    for child in layer.children() {
        assert_reaches_match(child);
    }
}

#[test]
fn layer_reaches_matches_reach_and_own_reach_across_states() {
    let overhang = Rc::new(RefCell::new(None));
    let slot = Rc::clone(&overhang);
    let mut composition = run_test_composition(move || {
        let past = cranpose_core::rememberMutableStateOf(|| 4.0_f32);
        *slot.borrow_mut() = Some(past);
        Column(
            Modifier::empty().size(Size::new(200.0, 200.0)),
            ColumnSpec::default(),
            move || {
                // Empty container (OwnReach::Empty, Reach::Empty).
                Box(
                    Modifier::empty().size(Size::new(20.0, 20.0)),
                    BoxSpec::default(),
                    || {},
                );
                // Own-draw-only leaf/container (SameAsReach).
                Box(
                    Modifier::empty()
                        .size(Size::new(40.0, 20.0))
                        .background(Color::RED),
                    BoxSpec::default(),
                    || {},
                );
                // Container with both own background and larger child (Distinct / SideRect).
                Box(
                    Modifier::empty()
                        .size(Size::new(30.0, 30.0))
                        .background(Color::GREEN),
                    BoxSpec::default(),
                    || {
                        Box(
                            Modifier::empty()
                                .size(Size::new(70.0, 50.0))
                                .background(Color::BLUE),
                            BoxSpec::default(),
                            || {},
                        );
                    },
                );
                // Clipped container with overflowing canvas (clipped finite reach).
                Canvas(
                    Modifier::empty()
                        .size(Size::new(32.0, 18.0))
                        .clip_to_bounds(),
                    move |scope| {
                        let extra = past.get();
                        scope.draw_rect_at(
                            Rect {
                                x: -extra,
                                y: -extra,
                                width: 32.0 + 2.0 * extra,
                                height: 18.0 + 2.0 * extra,
                            },
                            Brush::solid(Color::WHITE),
                        );
                    },
                );
                // Unclipped shadow-caster parent (Unknown reach).
                Box(
                    Modifier::empty()
                        .size(Size::new(24.0, 24.0))
                        .graphics_layer(|| GraphicsLayer {
                            shadow_elevation: 6.0,
                            ..Default::default()
                        }),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    });
    let root = composition.root().expect("a root");
    let mut scene = initial_graph(&mut composition, root, VIEWPORT);
    assert_reaches_match(scene.root_layer().expect("stale root"));
    scene.refresh_reach();
    assert_reaches_match(scene.root_layer().expect("settled root"));

    overhang.borrow().expect("overhang").set(12.0);
    update_scene(&mut composition, root, VIEWPORT, &mut scene);
    assert_reaches_match(scene.root_layer().expect("stale after update"));
    scene.refresh_reach();
    assert_reaches_match(scene.root_layer().expect("settled after update"));
}
