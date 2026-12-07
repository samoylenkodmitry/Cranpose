use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::NodeId;
use cranpose_foundation::{PointerEvent, PointerEventKind};
use cranpose_render_common::{
    HitTestTarget, RenderScene,
    graph::{HitTestNode, ProjectiveTransform},
    graph_scene::HitGeometry,
    hit_graph::{HitGraphSink, collect_hits_from_graph},
};
use cranpose_ui::{
    Modifier, Point, Size,
    space::{Camera, Mat4, Scene3d, Vec3},
    widgets::{Box, BoxSpec},
};

use crate::mesh_surface_hits::{
    INNER, INNER_AT, NESTED, Presses, WALL, wall_content_shown, wall_scene_with_sink,
    window_into_nested,
};

fn flat_button(name: &'static str, at: (f32, f32), size: (f32, f32), sink: &Presses) -> NodeId {
    let sink = Rc::clone(sink);
    Box(
        Modifier::empty()
            .absolute_offset(at.0, at.1)
            .size(Size {
                width: size.0,
                height: size.1,
            })
            .clickable(move |point| sink.borrow_mut().push((name, point))),
        BoxSpec::default(),
        || {},
    )
}

fn assert_press_near(
    scene: &cranpose_render_common::graph_scene::Scene,
    pressed: &Presses,
    at: Point,
    expected_name: &'static str,
    expected_local: Point,
) {
    let target = scene
        .hit_test(at.x, at.y)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("expected press on {expected_name}, hit nothing"));
    assert_target_press_near(&target, pressed, at, expected_name, expected_local);
}

fn assert_target_press_near(
    resolved: &impl HitTestTarget,
    pressed: &Presses,
    at: Point,
    expected_name: &'static str,
    expected_local: Point,
) {
    pressed.borrow_mut().clear();
    for kind in [PointerEventKind::Down, PointerEventKind::Up] {
        resolved.dispatch(PointerEvent::new(kind, at, at));
    }
    let hits = pressed.borrow();
    let Some(&(name, local)) = hits.first() else {
        panic!("expected press on {expected_name}, hit nothing");
    };
    assert_eq!(name, expected_name, "expected press on {expected_name}");
    assert!(
        (local.x - expected_local.x).abs() < 0.5 && (local.y - expected_local.y).abs() < 0.5,
        "expected {expected_name} at {expected_local:?}, got {local:?}"
    );
}

#[test]
fn nested_surface_restores_outer_surface_and_content_clip() {
    let after_node = Rc::new(Cell::new(None));
    let kept = Rc::clone(&after_node);
    let (mut scene, pressed) = wall_scene_with_sink(move |surface, sink| {
        let inner = surface((
            "inner",
            INNER,
            Mat4::scaling(Vec3::new(INNER.width, INNER.height, 1.0))
                .then(&Mat4::translation(Vec3::new(0.0, 0.0, INNER_AT.z))),
        ));
        let (sink, kept) = (Rc::clone(sink), Rc::clone(&kept));
        Box(
            Modifier::empty()
                .size(Size {
                    width: 560.0,
                    height: 360.0,
                })
                .clip_to_bounds(),
            BoxSpec::default(),
            move || {
                Box(
                    Modifier::empty()
                        .absolute_offset(INNER_AT.x, INNER_AT.y)
                        .then(inner.clone()),
                    BoxSpec::default(),
                    || {},
                );
                kept.set(Some(flat_button(
                    "after-inner",
                    (40.0, 40.0),
                    (80.0, 60.0),
                    &sink,
                )));
                flat_button("clipped-edge", (530.0, 40.0), (60.0, 60.0), &sink);
            },
        );
    });
    let after_id = after_node.get().expect("after-inner node built");

    for _ in 0..2 {
        assert_press_near(
            &scene,
            &pressed,
            wall_content_shown(INNER_AT.x + 25.0, INNER_AT.y + 15.0, INNER_AT.z),
            "inner",
            Point::new(25.0, 15.0),
        );
        assert_press_near(
            &scene,
            &pressed,
            wall_content_shown(55.0, 50.0, 0.0),
            "after-inner",
            Point::new(15.0, 10.0),
        );
        assert_press_near(
            &scene,
            &pressed,
            wall_content_shown(545.0, 55.0, 0.0),
            "clipped-edge",
            Point::new(15.0, 15.0),
        );
        // Past the outer surface's 560 px content clip: must fall back to the wall.
        assert_press_near(
            &scene,
            &pressed,
            wall_content_shown(575.0, 55.0, 0.0),
            "wall",
            Point::new(575.0, 55.0),
        );

        // Force stale single-target walk and subsequent full walk on reused HitWalk.
        scene.edit_store(|_| {});
        let resolved = scene.find_target(after_id).expect("stale find_target");
        assert_eq!(resolved.node_id(), after_id);
        assert_target_press_near(
            &resolved,
            &pressed,
            wall_content_shown(60.0, 52.0, 0.0),
            "after-inner",
            Point::new(20.0, 12.0),
        );
    }
}

#[test]
fn doorway_siblings_restore_outer_surface_across_walks() {
    let after_node = Rc::new(Cell::new(None));
    let kept = Rc::clone(&after_node);
    let (mut scene, pressed) = wall_scene_with_sink(move |surface, sink| {
        window_into_nested(surface);
        flat_button("between", (40.0, 40.0), (80.0, 60.0), sink);
        let second_panel = surface((
            "second-nested",
            INNER,
            Mat4::scaling(Vec3::new(INNER.width, INNER.height, 1.0)).then(&Mat4::translation(
                Vec3::new(-INNER.width * 0.5, -INNER.height * 0.5, NESTED.1),
            )),
        ));
        Box(
            Modifier::empty()
                .absolute_offset(40.0, 180.0)
                .size(Size {
                    width: 120.0,
                    height: 120.0,
                })
                .scene3d(|| {
                    Scene3d::new(Camera::look_at(
                        Vec3::new(0.0, 0.0, -NESTED.0),
                        Vec3::ZERO,
                        Vec3::new(0.0, 1.0, 0.0),
                        NESTED.0,
                    ))
                }),
            BoxSpec::default(),
            move || {
                Box(second_panel.clone(), BoxSpec::default(), || {});
            },
        );
        kept.set(Some(flat_button(
            "after",
            (440.0, 40.0),
            (80.0, 60.0),
            sink,
        )));
    });
    let after_id = after_node.get().expect("after node built");

    for _ in 0..2 {
        assert_press_near(
            &scene,
            &pressed,
            wall_content_shown(
                WALL.width * 0.5 - INNER.width * 0.5 + 30.0,
                WALL.height * 0.5 - INNER.height * 0.5 + 20.0,
                NESTED.0 + NESTED.1,
            ),
            "nested",
            Point::new(30.0, 20.0),
        );
        assert_press_near(
            &scene,
            &pressed,
            wall_content_shown(60.0, 55.0, 0.0),
            "between",
            Point::new(20.0, 15.0),
        );
        assert_press_near(
            &scene,
            &pressed,
            wall_content_shown(465.0, 52.0, 0.0),
            "after",
            Point::new(25.0, 12.0),
        );

        scene.edit_store(|_| {});
        let resolved = scene.find_target(after_id).expect("stale find_target");
        assert_eq!(resolved.node_id(), after_id);
        assert_target_press_near(
            &resolved,
            &pressed,
            wall_content_shown(465.0, 52.0, 0.0),
            "after",
            Point::new(25.0, 12.0),
        );
    }
}

struct CapturePathSink {
    paths: Vec<(NodeId, Vec<NodeId>)>,
}

impl HitGraphSink for CapturePathSink {
    fn push_hit(
        &mut self,
        node_id: NodeId,
        capture_path: &[NodeId],
        _geometry: HitGeometry<'_>,
        _hit: &HitTestNode,
    ) {
        self.paths.push((node_id, capture_path.to_vec()));
    }
}

fn nested_clickable_chain(remaining: usize, ids: &Rc<RefCell<Vec<NodeId>>>) {
    let inner_ids = Rc::clone(ids);
    let node_id = Box(
        Modifier::empty()
            .size(Size {
                width: 80.0,
                height: 80.0,
            })
            .clickable(|_| {}),
        BoxSpec::default(),
        move || {
            if remaining > 1 {
                nested_clickable_chain(remaining - 1, &inner_ids);
            }
        },
    );
    ids.borrow_mut().push(node_id);
}

fn assert_chain_paths(
    scene: &cranpose_render_common::graph_scene::Scene,
    chain: &[NodeId],
    sink: &mut CapturePathSink,
) {
    sink.paths.clear();
    collect_hits_from_graph(
        scene.root_layer().expect("scene root"),
        ProjectiveTransform::identity(),
        sink,
        None,
    );
    assert_eq!(
        sink.paths.len(),
        chain.len() + 1,
        "expected wall plus all nested chain hits"
    );
    let (wall_id, wall_path) = &sink.paths[0];
    assert_eq!(wall_path, &[*wall_id], "wall path should hold only wall id");
    for (depth, (node_id, path)) in sink.paths[1..].iter().enumerate() {
        let mut expected: Vec<NodeId> = chain[..=depth].iter().copied().rev().collect();
        expected.push(*wall_id);
        assert_eq!(*node_id, chain[depth], "chain hit node id at depth {depth}");
        assert_eq!(*path, expected, "chain capture path at depth {depth}");
    }
}

#[test]
fn public_collect_hits_keeps_inline_and_spilled_capture_paths_isolated() {
    let deep_ids = Rc::new(RefCell::new(Vec::new()));
    let deep_out = Rc::clone(&deep_ids);
    let (deep_scene, _) = wall_scene_with_sink(move |_, _| {
        nested_clickable_chain(10, &deep_out);
    });
    let mut deep_chain = deep_ids.borrow().clone();
    deep_chain.reverse();

    let shallow_ids = Rc::new(RefCell::new(Vec::new()));
    let shallow_out = Rc::clone(&shallow_ids);
    let (shallow_scene, _) = wall_scene_with_sink(move |_, _| {
        nested_clickable_chain(3, &shallow_out);
    });
    let mut shallow_chain = shallow_ids.borrow().clone();
    shallow_chain.reverse();

    let mut sink = CapturePathSink { paths: Vec::new() };
    for _ in 0..2 {
        assert_chain_paths(&deep_scene, &deep_chain, &mut sink);
        assert_chain_paths(&shallow_scene, &shallow_chain, &mut sink);
    }
}
