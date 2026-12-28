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

struct SolidGridHarness {
    shell: AppShell<cranpose_render_wgpu::WgpuRenderer>,
    turn: Rc<RefCell<Option<MutableState<f32>>>>,
}

fn solid_grid_shell(
    renderer: cranpose_render_wgpu::WgpuRenderer,
    colors: usize,
) -> SolidGridHarness {
    let turn_cell: Rc<RefCell<Option<MutableState<f32>>>> = Rc::new(RefCell::new(None));
    let turn_for_app = Rc::clone(&turn_cell);
    let mut shell = AppShell::new(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let turn = rememberMutableStateOf(|| 0.1f32);
            *turn_for_app.borrow_mut() = Some(turn);
            let plane = remember(|| Arc::new(Mesh::plane())).with(Arc::clone);
            Box(scene_modifier(), BoxSpec::default(), move || {
                for index in 0..colors {
                    let plane = Arc::clone(&plane);
                    let fill = Color(
                        ((index * 7 + 13) % 251) as f32 / 255.0,
                        ((index * 17 + 41) % 251) as f32 / 255.0,
                        ((index * 29 + 73) % 251) as f32 / 255.0,
                        1.0,
                    );
                    let offset_x = (index as f32 % 6.0 - 2.5) * 20.0;
                    let offset_y = ((index / 6) as f32 - 2.5) * 20.0;
                    Box(
                        Modifier::empty()
                            .size_points(18.0, 18.0)
                            .mesh_surface(move || MeshSurface {
                                mesh: Arc::clone(&plane),
                                transform: Mat4::translation(Vec3::new(-0.5, -0.5, 0.0))
                                    .then(&Mat4::scaling(Vec3::new(18.0, 18.0, 1.0)))
                                    .then(&Mat4::rotation_y(turn.value()))
                                    .then(&Mat4::translation(Vec3::new(
                                        offset_x,
                                        offset_y,
                                        index as f32 * 0.5,
                                    ))),
                                material: Material::Lit,
                                casts_shadow: false,
                                solid: true,
                            })
                            .background(fill),
                        BoxSpec::default(),
                        || {},
                    );
                }
            });
        },
    );
    shell.set_viewport(WIDTH as f32, HEIGHT as f32);
    shell.set_buffer_size(WIDTH, HEIGHT);
    shell.update();
    SolidGridHarness {
        shell,
        turn: turn_cell,
    }
}

#[test]
fn solid_texel_cache_overflow_falls_back_to_surface_cache_without_thrashing() {
    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    let SolidGridHarness {
        mut shell,
        turn: turn_cell,
    } = solid_grid_shell(renderer, 33);

    let _warmup = shell
        .renderer()
        .capture_frame(WIDTH, HEIGHT)
        .expect("warmup capture");
    let warmup_stats = shell.renderer().last_frame_stats().expect("warmup stats");
    assert_eq!(
        warmup_stats.isolated_layer_renders, 1,
        "the 33rd solid colour past the 32-texel bound must fall back to one cached surface render"
    );

    let turn = turn_cell.borrow().expect("turn state");
    let mut steady = Vec::new();
    for step in 1..=3 {
        turn.set(0.1 + step as f32 * 0.08);
        shell.update();
        let _frame = shell
            .renderer()
            .capture_frame(WIDTH, HEIGHT)
            .expect("steady capture");
        let stats = shell.renderer().last_frame_stats().expect("steady stats");
        assert_eq!(
            stats.isolated_layer_renders, 0,
            "steady frame {step} with 33 solid colours must not re-render any surface"
        );
        assert!(
            stats.layer_cache_hits >= 1,
            "steady frame {step} must serve the 33rd colour from the surface cache"
        );
        assert_eq!(
            stats.offscreen_news, 0,
            "steady frame {step} must create zero new textures"
        );
        steady.push(stats);
    }

    assert_eq!(
        steady[0].upload_writes, steady[1].upload_writes,
        "steady frames must not upload new solid texels"
    );
    assert_eq!(
        steady[1].upload_writes, steady[2].upload_writes,
        "steady frames must keep upload counts flat"
    );
    assert!(
        warmup_stats.upload_writes >= steady[0].upload_writes + 32,
        "warmup frame must record all 32 new solid texel upload writes (warmup={}, steady={})",
        warmup_stats.upload_writes,
        steady[0].upload_writes,
    );
    assert!(
        warmup_stats.upload_bytes >= steady[0].upload_bytes + 32 * 4,
        "warmup frame must record all 32 solid texel upload bytes (warmup={}, steady={})",
        warmup_stats.upload_bytes,
        steady[0].upload_bytes,
    );
}

#[test]
fn animated_solid_texel_upload_records_frame_upload_bytes() {
    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    let color_cell: Rc<RefCell<Option<MutableState<Color>>>> = Rc::new(RefCell::new(None));
    let color_for_app = Rc::clone(&color_cell);
    let turn_cell: Rc<RefCell<Option<MutableState<f32>>>> = Rc::new(RefCell::new(None));
    let turn_for_app = Rc::clone(&turn_cell);
    let mut shell = AppShell::new(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let color = rememberMutableStateOf(|| Color(0.2, 0.4, 0.6, 1.0));
            let turn = rememberMutableStateOf(|| 0.1f32);
            *color_for_app.borrow_mut() = Some(color);
            *turn_for_app.borrow_mut() = Some(turn);
            let plane = remember(|| Arc::new(Mesh::plane())).with(Arc::clone);
            Box(scene_modifier(), BoxSpec::default(), move || {
                let plane = Arc::clone(&plane);
                Box(
                    Modifier::empty()
                        .size_points(PANEL_SIZE, PANEL_SIZE)
                        .mesh_surface(move || MeshSurface {
                            mesh: Arc::clone(&plane),
                            transform: plane_transform(turn.value()),
                            material: Material::Lit,
                            casts_shadow: false,
                            solid: true,
                        })
                        .background(color.value()),
                    BoxSpec::default(),
                    || {},
                );
            });
        },
    );
    shell.set_viewport(WIDTH as f32, HEIGHT as f32);
    shell.set_buffer_size(WIDTH, HEIGHT);
    shell.update();
    assert!(
        !shell
            .renderer()
            .capture_frame(WIDTH, HEIGHT)
            .expect("warmup")
            .pixels
            .is_empty()
    );

    let turn = turn_cell.borrow().expect("turn");
    let color = color_cell.borrow().expect("color");

    turn.set(0.2);
    shell.update();
    assert!(
        !shell
            .renderer()
            .capture_frame(WIDTH, HEIGHT)
            .expect("steady")
            .pixels
            .is_empty()
    );
    let steady_stats = shell.renderer().last_frame_stats().expect("steady stats");

    turn.set(0.3);
    color.set(Color(0.8, 0.3, 0.2, 1.0));
    shell.update();
    assert!(
        !shell
            .renderer()
            .capture_frame(WIDTH, HEIGHT)
            .expect("animated")
            .pixels
            .is_empty()
    );
    let animated_stats = shell.renderer().last_frame_stats().expect("animated stats");

    assert_eq!(
        animated_stats.upload_writes,
        steady_stats.upload_writes + 1,
        "a new animated solid colour must record one texel upload write"
    );
    assert_eq!(
        animated_stats.upload_bytes,
        steady_stats.upload_bytes + 4,
        "a new animated solid colour must record four uploaded RGBA bytes"
    );
}

fn deformed_sphere_positions(base: &Mesh, scale_z: f32) -> Vec<[f32; 3]> {
    base.positions()
        .iter()
        .map(|&[x, y, z]| [x * 0.5 + 0.5, y * 0.5 + 0.5, z * scale_z])
        .collect()
}

struct DeformingMeshHarness {
    shell: AppShell<cranpose_render_wgpu::WgpuRenderer>,
    mesh: Rc<RefCell<Option<MutableState<Arc<Mesh>>>>>,
}

fn deforming_mesh_shell(
    renderer: cranpose_render_wgpu::WgpuRenderer,
    initial: Arc<Mesh>,
) -> DeformingMeshHarness {
    let mesh_cell: Rc<RefCell<Option<MutableState<Arc<Mesh>>>>> = Rc::new(RefCell::new(None));
    let mesh_for_app = Rc::clone(&mesh_cell);
    let mut shell = AppShell::new(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let initial = Arc::clone(&initial);
            let mesh = rememberMutableStateOf(move || Arc::clone(&initial));
            *mesh_for_app.borrow_mut() = Some(mesh);
            Box(scene_modifier(), BoxSpec::default(), move || {
                Box(
                    Modifier::empty()
                        .size_points(PANEL_SIZE, PANEL_SIZE)
                        .mesh_surface(move || MeshSurface {
                            mesh: mesh.get(),
                            transform: plane_transform(0.35),
                            material: Material::Lit,
                            casts_shadow: false,
                            solid: true,
                        })
                        .background(Color(0.75, 0.25, 0.2, 1.0)),
                    BoxSpec::default(),
                    || {},
                );
            });
        },
    );
    shell.set_viewport(WIDTH as f32, HEIGHT as f32);
    shell.set_buffer_size(WIDTH, HEIGHT);
    shell.update();
    DeformingMeshHarness {
        shell,
        mesh: mesh_cell,
    }
}

#[test]
fn deforming_mesh_with_shared_indices_skips_index_reupload_and_renders_new_shape() {
    let sphere = Mesh::sphere(12, 8);
    let base = Arc::new(
        sphere
            .with_vertices(deformed_sphere_positions(&sphere, 0.1), None)
            .expect("initial deformed sphere"),
    );
    let index_bytes = size_of_val(base.indices()) as u64;

    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    let DeformingMeshHarness {
        mut shell,
        mesh: mesh_cell,
    } = deforming_mesh_shell(renderer, Arc::clone(&base));
    let frame0 = shell
        .renderer()
        .capture_frame(WIDTH, HEIGHT)
        .expect("frame 0");

    let mesh_state = mesh_cell.borrow().expect("mesh state");
    mesh_state.set(Arc::new(
        base.with_vertices(deformed_sphere_positions(&sphere, 0.25), None)
            .expect("step 1"),
    ));
    shell.update();
    let _frame1 = shell
        .renderer()
        .capture_frame(WIDTH, HEIGHT)
        .expect("frame 1");

    // Step 2 reuses step 1's freed GPU buffers and shares `indices_id`, skipping index upload.
    let step2_positions = deformed_sphere_positions(&sphere, 0.5);
    mesh_state.set(Arc::new(
        base.with_vertices(step2_positions.clone(), None)
            .expect("step 2"),
    ));
    shell.update();
    let frame2 = shell
        .renderer()
        .capture_frame(WIDTH, HEIGHT)
        .expect("frame 2");
    let shared_stats = shell.renderer().last_frame_stats().expect("shared stats");

    // Step 3 uses a fresh `Mesh::new` with the same geometry (new `indices_id`), uploading indices.
    let fresh = Mesh::new(
        step2_positions,
        base.uvs().to_vec(),
        None,
        base.indices().to_vec(),
    )
    .expect("step 3");
    mesh_state.set(Arc::new(fresh));
    shell.update();
    let frame3 = shell
        .renderer()
        .capture_frame(WIDTH, HEIGHT)
        .expect("frame 3");
    let fresh_stats = shell.renderer().last_frame_stats().expect("fresh stats");

    assert_ne!(frame0.pixels, frame2.pixels);
    assert_eq!(
        frame2.pixels, frame3.pixels,
        "shared-index mesh deformation must match a freshly constructed mesh byte for byte"
    );
    assert_eq!(
        fresh_stats.upload_writes,
        shared_stats.upload_writes + 1,
        "reusing indices via Mesh::with_vertices must save one index buffer upload write"
    );
    assert_eq!(
        fresh_stats.upload_bytes,
        shared_stats.upload_bytes + index_bytes,
        "reusing indices via Mesh::with_vertices must skip uploading the {index_bytes}-byte index buffer"
    );
}

#[test]
fn a_scene_of_many_meshes_uploads_each_mesh_once() {
    const MESHES: usize = 80;
    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    let turn_cell: Rc<RefCell<Option<MutableState<f32>>>> = Rc::new(RefCell::new(None));
    let turn_for_app = Rc::clone(&turn_cell);
    let mut shell = AppShell::new(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let turn = rememberMutableStateOf(|| 0.0_f32);
            *turn_for_app.borrow_mut() = Some(turn);
            let meshes = remember(|| {
                (0..MESHES)
                    .map(|_| Arc::new(Mesh::sphere(32, 32)))
                    .collect::<Rc<[_]>>()
            })
            .with(Rc::clone);
            Box(scene_modifier(), BoxSpec::default(), move || {
                for mesh in meshes.iter() {
                    let mesh = Arc::clone(mesh);
                    Box(
                        Modifier::empty()
                            .size_points(8.0, 8.0)
                            .mesh_surface(move || MeshSurface {
                                mesh: Arc::clone(&mesh),
                                transform: plane_transform(turn.value()),
                                material: Material::Lit,
                                casts_shadow: false,
                                solid: true,
                            })
                            .background(Color::WHITE),
                        BoxSpec::default(),
                        || {},
                    );
                }
            });
        },
    );
    shell.set_viewport(WIDTH as f32, HEIGHT as f32);
    shell.set_buffer_size(WIDTH, HEIGHT);
    let mut upload_at = |turn: f32| {
        turn_cell.borrow().expect("turn state").set(turn);
        shell.update();
        shell
            .renderer()
            .capture_frame(WIDTH, HEIGHT)
            .expect("capture");
        shell
            .renderer()
            .last_frame_stats()
            .expect("frame stats")
            .upload_bytes
    };

    let first = upload_at(0.1);
    upload_at(0.2);
    let moved = upload_at(0.3);

    let vertices = (MESHES * Mesh::sphere(32, 32).positions().len() * 32) as u64;
    assert!(
        first >= vertices,
        "the first frame uploads every mesh: {first} of {vertices} bytes"
    );
    assert!(
        moved * 20 < vertices,
        "a frame that only turns the meshes must not send their {vertices} bytes again, sent {moved}"
    );
}
