// A layer drawn on two meshes takes input on both, and its owner, the first
// mesh, places it for the window: the bounds of its content are where the
// owner shows it, whichever mesh a pointer found it on.

use std::sync::Arc;

use cranpose_core::NodeId;
use cranpose_render_common::{HitTestTarget, RenderScene, graph_scene::Scene};
use cranpose_ui::{
    Color, LayoutEngine, Modifier, Point, Rect,
    space::{Material, Mesh, MeshSurface, MeshSurfaces, Scene3d, Vec3},
    widgets::{Box, BoxSpec},
};

use crate::mesh_surface_hits::{PANEL, VIEWPORT, camera, centered, shown, with_scene};

const OWNER_AT: Vec3 = Vec3::new(-200.0, 0.0, 0.0);
const OTHER_AT: Vec3 = Vec3::new(200.0, 60.0, 0.0);

// The window rect where a panel whose middle stands at `middle` on the
// plane z = 0 shows.
fn shown_at(middle: Vec3) -> Rect {
    let corner = |x: f32, y: f32| {
        camera()
            .project(
                centered(PANEL, middle).transform_point(Vec3::new(x, y, 0.0)),
                VIEWPORT,
            )
            .expect("the panel is in front of the eye")
    };
    let (low, high) = (corner(0.0, 0.0), corner(1.0, 1.0));
    Rect {
        x: low.x,
        y: low.y,
        width: high.x - low.x,
        height: high.y - low.y,
    }
}

#[test]
fn the_owner_places_the_content_of_a_layer_on_two_meshes() {
    let mut composition = cranpose_ui::run_test_composition(move || {
        let plane = Arc::new(Mesh::plane());
        Box(
            Modifier::empty()
                .fill_max_size()
                .scene3d(|| Scene3d::new(camera())),
            BoxSpec::default(),
            move || {
                let plane = Arc::clone(&plane);
                Box(
                    Modifier::empty()
                        .required_size(PANEL)
                        .mesh_surfaces(move || {
                            let placed = |middle| MeshSurface {
                                mesh: Arc::clone(&plane),
                                transform: centered(PANEL, middle),
                                material: Material::Unlit,
                                casts_shadow: false,
                                solid: true,
                            };
                            MeshSurfaces::new(placed(OWNER_AT), vec![placed(OTHER_AT)])
                        }),
                    BoxSpec::default(),
                    || {
                        Box(
                            Modifier::empty().fill_max_size().clickable(|_| {}),
                            BoxSpec::default(),
                            || {},
                        );
                    },
                );
            },
        );
    });
    let (owner, other) = (shown_at(OWNER_AT), shown_at(OTHER_AT));
    let bounds = with_scene(&mut composition, |scene, _, _| {
        [owner, other].map(|shown| {
            let (x, y) = (shown.x + shown.width * 0.5, shown.y + shown.height * 0.5);
            let target = scene
                .hit_test(x, y)
                .into_iter()
                .next()
                .expect("the content takes a press on each mesh");
            let node = target.node_id();
            let mut node_bounds = None;
            scene.node_window_bounds(&mut |visited, rect| {
                if visited == node {
                    node_bounds = Some(rect);
                }
            });
            [scene.surface_window_bounds(node), node_bounds]
        })
    });
    for found in bounds.into_iter().flatten() {
        let found = found.expect("the content has window bounds");
        let off = (found.x - owner.x).abs()
            + (found.y - owner.y).abs()
            + (found.width - owner.width).abs()
            + (found.height - owner.height).abs();
        assert!(
            off < 1.0,
            "the content's window bounds {found:?} are where the owner shows it, {owner:?}"
        );
    }
}

fn grid_mesh(steps: u16, warp_uv: impl Fn(f32, f32) -> [f32; 2]) -> Mesh {
    let side = usize::from(steps) + 1;
    let mut positions = Vec::with_capacity(side * side);
    let mut uvs = Vec::with_capacity(side * side);
    let mut indices = Vec::with_capacity(usize::from(steps) * usize::from(steps) * 6);
    for row in 0..=steps {
        let y = f32::from(row) / f32::from(steps);
        for column in 0..=steps {
            let x = f32::from(column) / f32::from(steps);
            positions.push([x, y, 0.0]);
            uvs.push(warp_uv(x, y));
        }
    }
    let stride = u32::from(steps) + 1;
    for row in 0..u32::from(steps) {
        for column in 0..u32::from(steps) {
            let a = row * stride + column;
            let b = a + stride;
            indices.extend([a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    Mesh::new(positions, uvs, None, indices).expect("grid mesh is valid")
}

fn child_bounds_on_mesh(
    mesh: Arc<Mesh>,
    offset: Point,
    size: (f32, f32),
) -> (NodeId, Option<Rect>, Rect) {
    let transform = centered(PANEL, Vec3::ZERO);
    let composition = cranpose_ui::run_test_composition(move || {
        let mesh = Arc::clone(&mesh);
        Box(
            Modifier::empty()
                .fill_max_size()
                .scene3d(|| Scene3d::new(camera())),
            BoxSpec::default(),
            move || {
                let mesh = Arc::clone(&mesh);
                Box(
                    Modifier::empty()
                        .required_size(PANEL)
                        .mesh_surface(move || MeshSurface {
                            mesh: Arc::clone(&mesh),
                            transform,
                            material: Material::Unlit,
                            casts_shadow: false,
                            solid: true,
                        }),
                    BoxSpec::default(),
                    move || {
                        Box(
                            Modifier::empty()
                                .fill_max_size()
                                .padding_each(offset.x, offset.y, 0.0, 0.0),
                            BoxSpec::default(),
                            move || {
                                Box(
                                    Modifier::empty()
                                        .size_points(size.0, size.1)
                                        .background(Color::WHITE),
                                    BoxSpec::default(),
                                    || {},
                                );
                            },
                        );
                    },
                );
            },
        );
    });
    let root = composition.root().expect("a root");
    let handle = composition.runtime_handle();
    let applier = composition.applier_handle();
    applier.borrow().set_runtime_handle(handle);
    let tree = applier.compute_layout(root, VIEWPORT).expect("layout");
    let mut cursor = tree.root();
    while let Some(next) = cursor.children.first() {
        cursor = next;
    }
    let child = cursor.node_id;
    let mut scene = Scene::default();
    scene.rebuild_from_applier(&mut applier.borrow(), root);
    let mut found = None;
    scene.node_window_bounds(&mut |visited, rect| {
        if visited == child {
            found = Some(rect);
        }
    });
    let hit_bounds = scene.surface_window_bounds(child);
    applier.borrow().clear_runtime_handle();
    (
        child,
        hit_bounds,
        found.expect("non-interactive child has window bounds"),
    )
}

#[test]
fn a_rippled_mesh_places_non_interactive_child_at_its_own_uv_bounds() {
    let mesh = Arc::new(grid_mesh(32, |x, y| {
        let dx = x - 0.47;
        let dy = y - 0.5;
        let sigma = 0.06_f32;
        let shift = 0.03 * (dx / sigma) * (-(dx * dx + dy * dy) / (2.0 * sigma * sigma)).exp();
        [(x + shift).clamp(0.0, 1.0), y]
    }));
    let offset = Point::new(18.0, 40.0);
    let size = (60.0, 40.0);
    let (_, hit_bounds, actual) = child_bounds_on_mesh(mesh, offset, size);
    assert!(
        hit_bounds.is_none(),
        "test must exercise node_window_bounds without a hit target"
    );
    let transform = centered(PANEL, Vec3::ZERO);
    let top_left = shown(transform, offset);
    let bottom_right = shown(transform, Point::new(offset.x + size.0, offset.y + size.1));
    let expected = Rect {
        x: top_left.x,
        y: top_left.y,
        width: bottom_right.x - top_left.x,
        height: bottom_right.y - top_left.y,
    };
    let off = (actual.x - expected.x).abs()
        + (actual.y - expected.y).abs()
        + (actual.width - expected.width).abs()
        + (actual.height - expected.height).abs();
    assert!(
        off < 1.0,
        "child bounds {actual:?} should ignore center ripple slope and match {expected:?}"
    );
}

#[test]
fn a_local_warp_away_from_mesh_probes_still_places_child_on_mesh() {
    let mesh = Arc::new(grid_mesh(40, |x, y| {
        let dx = x - 0.15;
        let dy = y - 0.25;
        let sigma = 0.045_f32;
        let shift = -0.025 * (-(dx * dx + dy * dy) / (2.0 * sigma * sigma)).exp();
        [(x + shift).clamp(0.0, 1.0), y]
    }));
    let transform = centered(PANEL, Vec3::ZERO);
    let offset = Point::new(45.0, 50.0);
    let size = (1.0, 1.0);
    let surface_point = mesh
        .point_at([offset.x / PANEL.width, offset.y / PANEL.height])
        .expect("warped mesh covers child coordinate");
    let expected = camera()
        .project(transform.transform_point(surface_point), VIEWPORT)
        .expect("child lies in front of camera");
    let flat_point = shown(transform, offset);
    assert!(
        (expected.x - flat_point.x).abs() > 2.5,
        "test warp must move the child visibly off the corner plane ({expected:?} vs {flat_point:?})"
    );
    let (_, _, actual) = child_bounds_on_mesh(mesh, offset, size);
    assert!(
        (actual.x - expected.x).abs() < 1.0 && (actual.y - expected.y).abs() < 1.0,
        "child bounds {actual:?} should follow local warp to {expected:?}"
    );
}
