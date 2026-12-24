//! A scene's own shader on a GL device.

use std::sync::{Arc, OnceLock};

use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_ui::{
    Color, Modifier,
    space::{Camera, Mat4, Material, Mesh, MeshSurface, Multisample, Scene3d, Shaded, Vec3},
    widgets::{Box, BoxSpec},
};

use crate::support;

const SIZE: u32 = 64;

// An array of arrays, which GLSL ES 3.10 has and GLSL ES 3.00 lacks.
const GREEN_WGSL: &str = r"
fn shade(surface: ShadedSurface) -> vec4<f32> {
    var rows: array<array<f32, 2>, 2>;
    rows[1][0] = 1.0;
    return vec4<f32>(rows[0][1], rows[1][0], rows[0][0], 1.0);
}
";

fn green() -> Material {
    static SHADER: OnceLock<Arc<str>> = OnceLock::new();
    let shader = Arc::clone(SHADER.get_or_init(|| Arc::from(GREEN_WGSL)));
    Material::Shaded(Shaded::new(shader, [0.0; Shaded::PARAMS]))
}

#[expect(non_snake_case, reason = "a composable function")]
fn Wall() {
    let scene = Modifier::empty()
        .size_points(SIZE as f32, SIZE as f32)
        .scene3d(|| Scene3d {
            camera: Camera::look_at(
                Vec3::new(0.0, 0.0, -300.0),
                Vec3::ZERO,
                Vec3::new(0.0, 1.0, 0.0),
                300.0,
            ),
            light: None,
            eye: None,
            multisample: Multisample::Off,
        });
    Box(scene, BoxSpec::default(), || {
        let plane = Arc::new(Mesh::plane());
        Box(
            Modifier::empty()
                .size_points(SIZE as f32, SIZE as f32)
                .mesh_surface(move || MeshSurface {
                    mesh: Arc::clone(&plane),
                    transform: Mat4::translation(Vec3::new(-0.5, -0.5, 0.0))
                        .then(&Mat4::scaling(Vec3::new(SIZE as f32, SIZE as f32, 1.0))),
                    material: green(),
                    casts_shadow: false,
                    solid: true,
                })
                .background(Color(0.0, 0.0, 1.0, 1.0)),
            BoxSpec::default(),
            || {},
        );
    });
}

#[test]
fn a_scenes_shader_may_use_all_the_glsl_that_the_device_has() {
    let Ok((_lock, renderer)) = support::headless_renderer_parts_on(wgpu::Backends::GL) else {
        eprintln!("skipping: the machine has no GL device");
        return;
    };
    let mut shell = AppShell::new(renderer, location_key(file!(), line!(), column!()), Wall);
    shell.set_viewport(SIZE as f32, SIZE as f32);
    shell.set_buffer_size(SIZE, SIZE);
    let (frame, _) = support::warm_shell_frame(&mut shell, SIZE, SIZE);
    let middle = (SIZE as usize / 2 * SIZE as usize + SIZE as usize / 2) * 4;
    assert_eq!(
        frame.pixels[middle..middle + 4],
        [0, 255, 0, 255],
        "the wall takes its colour from its shader"
    );
}
