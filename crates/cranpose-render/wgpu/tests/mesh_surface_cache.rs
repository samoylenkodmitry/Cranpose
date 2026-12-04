use std::{cell::RefCell, rc::Rc, sync::Arc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, remember, rememberMutableStateOf};
use cranpose_ui::{
    Color, Modifier, TextStyle,
    space::{Camera, Light, Mat4, Material, Mesh, MeshSurface, Multisample, Scene3d, Vec3},
    widgets::{Box, BoxSpec, Column, ColumnSpec, Text},
};

use crate::support;

const WIDTH: u32 = 160;
const HEIGHT: u32 = 160;
const PANEL_SIZE: f32 = 120.0;

fn scene_modifier() -> Modifier {
    Modifier::empty()
        .size_points(WIDTH as f32, HEIGHT as f32)
        .background(Color::BLACK)
        .scene3d(move || Scene3d {
            camera: Camera::look_at(
                Vec3::new(0.0, 0.0, -400.0),
                Vec3::ZERO,
                Vec3::new(0.0, 1.0, 0.0),
                320.0,
            ),
            light: Some(Light {
                direction: Vec3::new(0.2, 0.3, 0.9),
                ambient: 0.35,
                shadows: false,
                size: 0.0,
            }),
            eye: None,
            multisample: Multisample::Off,
        })
}

fn plane_transform(turn_y: f32) -> Mat4 {
    Mat4::translation(Vec3::new(-0.5, -0.5, 0.0))
        .then(&Mat4::scaling(Vec3::new(PANEL_SIZE, PANEL_SIZE, 1.0)))
        .then(&Mat4::rotation_y(turn_y))
}

fn capture_solid_wall(add_redundant_same_fill: bool) -> (cranpose_render_wgpu::CapturedFrame, u32) {
    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    let fill = Color(0.25, 0.55, 0.85, 1.0);
    let mut shell = AppShell::new(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let plane = remember(|| Arc::new(Mesh::plane())).with(Arc::clone);
            Box(scene_modifier(), BoxSpec::default(), move || {
                let plane = Arc::clone(&plane);
                Box(
                    Modifier::empty()
                        .size_points(PANEL_SIZE, PANEL_SIZE)
                        .mesh_surface(move || MeshSurface {
                            mesh: Arc::clone(&plane),
                            transform: plane_transform(0.25),
                            material: Material::Lit,
                            casts_shadow: false,
                            solid: true,
                        })
                        .background(fill),
                    BoxSpec::default(),
                    move || {
                        if add_redundant_same_fill {
                            Box(
                                Modifier::empty().size_points(10.0, 10.0).background(fill),
                                BoxSpec::default(),
                                || {},
                            );
                        }
                    },
                );
            });
        },
    );
    shell.set_viewport(WIDTH as f32, HEIGHT as f32);
    shell.set_buffer_size(WIDTH, HEIGHT);
    shell.update();
    let frame = shell
        .renderer()
        .capture_frame(WIDTH, HEIGHT)
        .expect("capture should succeed");
    let renders = shell
        .renderer()
        .last_frame_stats()
        .expect("frame stats")
        .isolated_layer_renders;
    (frame, renders)
}

#[test]
fn solid_fill_mesh_surface_skips_offscreen_render_and_matches_rendered_pixels() {
    let (fast_frame, fast_renders) = capture_solid_wall(false);
    let (rendered_frame, rendered_renders) = capture_solid_wall(true);

    assert_eq!(
        fast_renders, 0,
        "a solid opaque mesh surface must use a cached 1x1 texel with zero isolated renders"
    );
    assert_eq!(
        rendered_renders, 1,
        "reference scene with a child must render through the offscreen surface pass"
    );
    assert_eq!(
        fast_frame.pixels, rendered_frame.pixels,
        "1x1 solid texel fast path must match rendered mesh surface pixels byte for byte"
    );
}

struct AnimatedMeshHarness {
    shell: AppShell<cranpose_render_wgpu::WgpuRenderer>,
    turn: Rc<RefCell<Option<MutableState<f32>>>>,
    label: Rc<RefCell<Option<MutableState<&'static str>>>>,
}

fn animated_mesh_shell(
    renderer: cranpose_render_wgpu::WgpuRenderer,
    initial_turn: f32,
    initial_label: &'static str,
) -> AnimatedMeshHarness {
    let turn_cell: Rc<RefCell<Option<MutableState<f32>>>> = Rc::new(RefCell::new(None));
    let label_cell: Rc<RefCell<Option<MutableState<&'static str>>>> = Rc::new(RefCell::new(None));
    let turn_for_app = Rc::clone(&turn_cell);
    let label_for_app = Rc::clone(&label_cell);
    let mut shell = AppShell::new(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let turn = rememberMutableStateOf(|| initial_turn);
            let label = rememberMutableStateOf(|| initial_label);
            *turn_for_app.borrow_mut() = Some(turn);
            *label_for_app.borrow_mut() = Some(label);
            let plane = remember(|| Arc::new(Mesh::plane())).with(Arc::clone);
            Box(scene_modifier(), BoxSpec::default(), move || {
                let plane = Arc::clone(&plane);
                Column(
                    Modifier::empty()
                        .size_points(PANEL_SIZE, PANEL_SIZE)
                        .mesh_surface(move || MeshSurface {
                            mesh: Arc::clone(&plane),
                            transform: plane_transform(turn.value()),
                            material: Material::Lit,
                            casts_shadow: false,
                            solid: true,
                        })
                        .background(Color(0.85, 0.22, 0.28, 1.0)),
                    ColumnSpec::default(),
                    move || {
                        Box(
                            Modifier::empty()
                                .size_points(40.0, 20.0)
                                .background(Color(0.95, 0.85, 0.25, 1.0)),
                            BoxSpec::default(),
                            || {},
                        );
                        Text(label.value(), Modifier::empty(), TextStyle::default());
                    },
                );
            });
        },
    );
    shell.set_viewport(WIDTH as f32, HEIGHT as f32);
    shell.set_buffer_size(WIDTH, HEIGHT);
    shell.update();
    AnimatedMeshHarness {
        shell,
        turn: turn_cell,
        label: label_cell,
    }
}

#[test]
fn animating_mesh_reuses_cached_2d_surface_until_content_changes() {
    let (moved_frame, updated_frame) = {
        let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
        let mut harness = animated_mesh_shell(renderer, 0.1, "Before");

        let first = harness
            .shell
            .renderer()
            .capture_frame(WIDTH, HEIGHT)
            .expect("first capture");
        let first_stats = harness
            .shell
            .renderer()
            .last_frame_stats()
            .expect("first stats");
        assert_eq!(first_stats.isolated_layer_renders, 1);

        // Rotate the 3D mesh without changing its 2D content.
        harness.turn.borrow().expect("turn state").set(0.45);
        harness.shell.update();
        let moved = harness
            .shell
            .renderer()
            .capture_frame(WIDTH, HEIGHT)
            .expect("moved capture");
        let moved_stats = harness
            .shell
            .renderer()
            .last_frame_stats()
            .expect("moved stats");
        assert_eq!(
            moved_stats.isolated_layer_renders, 0,
            "animating a mesh without changing 2D content must reuse the cached surface texture"
        );
        assert!(
            moved_stats.layer_cache_hits > 0,
            "animating a mesh must hit layer_cache for its unchanged 2D surface"
        );
        assert_ne!(
            first.pixels, moved.pixels,
            "rotating the mesh must update the presented pixels"
        );

        // Now change the 2D content on the mesh and confirm it re-renders.
        harness.label.borrow().expect("label state").set("After");
        harness.shell.update();
        let updated = harness
            .shell
            .renderer()
            .capture_frame(WIDTH, HEIGHT)
            .expect("updated capture");
        let updated_stats = harness
            .shell
            .renderer()
            .last_frame_stats()
            .expect("updated stats");
        assert_eq!(
            updated_stats.isolated_layer_renders, 1,
            "changing 2D content on a mesh must re-render its surface texture"
        );
        assert_ne!(
            moved.pixels, updated.pixels,
            "changing 2D content on a mesh must update the presented pixels"
        );
        (moved, updated)
    };

    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    let mut cold_moved = animated_mesh_shell(renderer, 0.45, "Before");
    let cold_moved_frame = cold_moved
        .shell
        .renderer()
        .capture_frame(WIDTH, HEIGHT)
        .expect("cold moved capture");
    assert_eq!(
        moved_frame.pixels, cold_moved_frame.pixels,
        "cached rotated mesh frame must match a cold render byte for byte"
    );
    drop(cold_moved);
    drop(_lock);

    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    let mut cold_updated = animated_mesh_shell(renderer, 0.45, "After");
    let cold_updated_frame = cold_updated
        .shell
        .renderer()
        .capture_frame(WIDTH, HEIGHT)
        .expect("cold updated capture");
    assert_eq!(
        updated_frame.pixels, cold_updated_frame.pixels,
        "updated mesh content frame must match a cold render byte for byte"
    );
}
