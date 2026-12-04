use std::{cell::RefCell, rc::Rc, sync::Arc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, remember, rememberMutableStateOf};
use cranpose_render_common::Renderer;
use cranpose_ui::{
    Color, Modifier, SceneWarmUp, Size, request_scene_warm_ups,
    space::{
        Camera, Light, Mat4, Material, Mesh, MeshSurface, Multisample, Scene3d, Shaded, Vec3,
        Volume,
    },
    widgets::{Box, BoxSpec},
};

use crate::support;

const WIDTH: u32 = 160;
const HEIGHT: u32 = 160;

const SOFT_LIGHT: Light = Light {
    direction: Vec3::new(0.42, 0.55, 0.72),
    ambient: 0.4,
    shadows: true,
    size: 0.45,
};

const OPAQUE_SHADED_WGSL: &str = "
fn shade(surface: ShadedSurface) -> vec4<f32> {
    let alpha = surface.color.a;
    return vec4<f32>(vec3<f32>(0.82, 0.24, 0.18) * (0.4 + 0.6 * surface.lit) * alpha, alpha);
}
";

const ALPHA_LOWERING_SHADED_WGSL: &str = "
fn shade(surface: ShadedSurface) -> vec4<f32> {
    let alpha = 0.55;
    return vec4<f32>(vec3<f32>(0.18, 0.68, 0.36) * alpha, alpha);
}
";

const VOLUME_WGSL: &str = "
fn volume(eye: vec3<f32>, direction: vec3<f32>, entry: f32, exit: f32, footprint: f32) -> VolumeHit {
    var hit: VolumeHit;
    hit.color = vec4<f32>(0.0);
    hit.at = eye;
    let b = dot(eye, direction);
    let h = b * b - dot(eye, eye) + 0.16;
    if (h < 0.0) {
        return hit;
    }
    let t = -b - sqrt(h);
    if (t < entry || t > exit) {
        return hit;
    }
    hit.at = eye + direction * t;
    hit.color = vec4<f32>(0.12, 0.42, 0.88, 1.0);
    return hit;
}
";

fn camera() -> Camera {
    Camera::look_at(
        Vec3::new(0.0, 0.0, -400.0),
        Vec3::ZERO,
        Vec3::new(0.0, 1.0, 0.0),
        320.0,
    )
}

fn plane_at(size: (f32, f32), at: Vec3) -> Mat4 {
    Mat4::translation(Vec3::new(-0.5, -0.5, 0.0))
        .then(&Mat4::scaling(Vec3::new(size.0, size.1, 1.0)))
        .then(&Mat4::translation(at))
}

type ShowHandle = Rc<RefCell<Option<MutableState<bool>>>>;

#[derive(Clone, Copy)]
enum InitialView {
    Hidden,
    Shown,
}

fn scene_content(opaque: Arc<str>, translucent: Arc<str>, volume: Arc<str>) {
    let plane = remember(|| Arc::new(Mesh::plane())).with(Arc::clone);
    let cube = remember(|| Arc::new(Mesh::cuboid())).with(Arc::clone);
    Box(
        Modifier::empty()
            .size_points(WIDTH as f32, HEIGHT as f32)
            .background(Color::BLACK)
            .scene3d(move || Scene3d {
                camera: camera(),
                light: Some(SOFT_LIGHT),
                eye: None,
                multisample: Multisample::X4,
            }),
        BoxSpec::default(),
        move || {
            let back = Arc::clone(&plane);
            let opaque = Arc::clone(&opaque);
            Box(
                Modifier::empty()
                    .required_size(Size::new(128.0, 128.0))
                    .mesh_surface(move || MeshSurface {
                        mesh: Arc::clone(&back),
                        transform: plane_at((180.0, 180.0), Vec3::new(0.0, 0.0, 60.0)),
                        material: Material::Shaded(Shaded {
                            shader: Arc::clone(&opaque),
                            params: [0.0; Shaded::PARAMS],
                        }),
                        casts_shadow: false,
                        solid: true,
                    })
                    .background(Color(0.8, 0.2, 0.2, 1.0)),
                BoxSpec::default(),
                || {},
            );
            let mid = Arc::clone(&plane);
            let translucent = Arc::clone(&translucent);
            Box(
                Modifier::empty()
                    .required_size(Size::new(128.0, 128.0))
                    .mesh_surface(move || MeshSurface {
                        mesh: Arc::clone(&mid),
                        transform: plane_at((90.0, 90.0), Vec3::new(-18.0, -10.0, 10.0)),
                        material: Material::Shaded(Shaded {
                            shader: Arc::clone(&translucent),
                            params: [0.0; Shaded::PARAMS],
                        }),
                        casts_shadow: true,
                        solid: true,
                    })
                    .background(Color(0.2, 0.7, 0.3, 1.0)),
                BoxSpec::default(),
                || {},
            );
            let front = Arc::clone(&cube);
            let volume = Arc::clone(&volume);
            Box(
                Modifier::empty()
                    .required_size(Size::new(128.0, 128.0))
                    .mesh_surface(move || MeshSurface {
                        mesh: Arc::clone(&front),
                        transform: Mat4::scaling(Vec3::new(80.0, 80.0, 80.0))
                            .then(&Mat4::translation(Vec3::new(24.0, 16.0, -20.0))),
                        material: Material::Volume(Volume {
                            shader: Arc::clone(&volume),
                            params: [0.0; Volume::PARAMS],
                        }),
                        casts_shadow: false,
                        solid: false,
                    })
                    .background(Color(0.1, 0.4, 0.9, 1.0)),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

fn build_scene_shell(
    renderer: cranpose_render_wgpu::WgpuRenderer,
    opaque: Arc<str>,
    translucent: Arc<str>,
    volume: Arc<str>,
    initial: InitialView,
) -> (AppShell<cranpose_render_wgpu::WgpuRenderer>, ShowHandle) {
    let handle: ShowHandle = Rc::new(RefCell::new(None));
    let capture_handle = Rc::clone(&handle);
    let mut shell = AppShell::new(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let show = rememberMutableStateOf(|| matches!(initial, InitialView::Shown));
            *capture_handle.borrow_mut() = Some(show);
            if !show.get() {
                Box(
                    Modifier::empty()
                        .size_points(WIDTH as f32, HEIGHT as f32)
                        .background(Color::WHITE),
                    BoxSpec::default(),
                    || {},
                );
                return;
            }
            scene_content(
                Arc::clone(&opaque),
                Arc::clone(&translucent),
                Arc::clone(&volume),
            );
        },
    );
    shell.set_viewport(WIDTH as f32, HEIGHT as f32);
    shell.set_buffer_size(WIDTH, HEIGHT);
    (shell, handle)
}

#[test]
fn requested_scene_warm_ups_draw_without_waiting_and_match_ready_pixels() {
    let opaque: Arc<str> = Arc::from(format!("// scene_warm_ups opaque\n{OPAQUE_SHADED_WGSL}"));
    let translucent: Arc<str> = Arc::from(format!(
        "// scene_warm_ups translucent\n{ALPHA_LOWERING_SHADED_WGSL}"
    ));
    let volume: Arc<str> = Arc::from(format!("// scene_warm_ups volume\n{VOLUME_WGSL}"));

    request_scene_warm_ups([
        SceneWarmUp::Stage {
            light: Some(SOFT_LIGHT),
            multisample: Multisample::X4,
        },
        SceneWarmUp::Shaded {
            shader: Arc::clone(&opaque),
            light: Some(SOFT_LIGHT),
            multisample: Multisample::X4,
            solid: true,
        },
        SceneWarmUp::Shaded {
            shader: Arc::clone(&translucent),
            light: Some(SOFT_LIGHT),
            multisample: Multisample::X4,
            solid: true,
        },
        SceneWarmUp::Volume {
            shader: Arc::clone(&volume),
            multisample: Multisample::X4,
        },
    ]);

    let (_lock, renderer) =
        support::headless_renderer_parts_compiling_in_background().expect("GPU required");
    let (mut shell, show_handle) = build_scene_shell(
        renderer,
        Arc::clone(&opaque),
        Arc::clone(&translucent),
        Arc::clone(&volume),
        InitialView::Hidden,
    );
    // Draw one unrelated blank frame so the renderer drains scene warm-ups
    // before the 3D scene becomes visible.
    shell.update();
    drop(
        shell
            .renderer()
            .capture_frame(WIDTH, HEIGHT)
            .expect("blank frame"),
    );
    support::wait_for_background_compiler_idle();

    // Now reveal the 3D scene: every stage, shaded (both alpha-preserving and
    // alpha-lowering), and volume pipeline must already be ready on frame 1.
    show_handle.borrow().expect("show state").set(true);
    shell.update();
    let before = cranpose_render_wgpu::pipelines_created();
    let first = shell
        .renderer()
        .capture_frame(WIDTH, HEIGHT)
        .expect("first visible scene frame");
    let created = cranpose_render_wgpu::pipelines_created() - before;
    let first_stats = shell.renderer().last_frame_stats().expect("frame stats");
    support::wait_for_background_compiler_idle();
    let ready = shell
        .renderer()
        .capture_frame(WIDTH, HEIGHT)
        .expect("ready scene frame");

    assert_eq!(
        created, 0,
        "warmed scene must create zero new pipelines on its first visible frame"
    );
    assert_eq!(
        first_stats.placeholder_draws, 0,
        "warmed scene must draw zero placeholders on its first visible frame"
    );
    assert!(
        support::distinct_colors(&first.pixels) >= 6,
        "scene must render visible shaded and volume surfaces"
    );
    support::assert_same_bytes(
        "first visible vs ready scene",
        WIDTH,
        &first.pixels,
        &ready.pixels,
    );
    drop(shell);
    drop(_lock);

    // Cross-check against a fresh cold synchronous renderer to prove warmed
    // pixels match the synchronous reference byte for byte.
    let (_sync_lock, sync_renderer) = support::headless_renderer_parts().expect("GPU required");
    let (mut sync_shell, _) = build_scene_shell(
        sync_renderer,
        opaque,
        translucent,
        volume,
        InitialView::Shown,
    );
    sync_shell.update();
    let reference = sync_shell
        .renderer()
        .capture_frame(WIDTH, HEIGHT)
        .expect("synchronous reference frame");
    support::assert_same_bytes(
        "warmed vs synchronous reference",
        WIDTH,
        &first.pixels,
        &reference.pixels,
    );
}

#[test]
fn cold_scene_reveal_never_draws_intermediate_pixels_and_matches_ready_pixels() {
    let opaque: Arc<str> = Arc::from(format!("// cold_scene_reveal opaque\n{OPAQUE_SHADED_WGSL}"));
    let translucent: Arc<str> = Arc::from(format!(
        "// cold_scene_reveal translucent\n{ALPHA_LOWERING_SHADED_WGSL}"
    ));
    let volume: Arc<str> = Arc::from(format!("// cold_scene_reveal volume\n{VOLUME_WGSL}"));

    let (_sync_lock, sync_renderer) = support::headless_renderer_parts().expect("GPU required");
    let (mut sync_shell, _) = build_scene_shell(
        sync_renderer,
        Arc::clone(&opaque),
        Arc::clone(&translucent),
        Arc::clone(&volume),
        InitialView::Shown,
    );
    sync_shell.update();
    let reference = sync_shell
        .renderer()
        .capture_frame(WIDTH, HEIGHT)
        .expect("synchronous reference frame");
    drop(sync_shell);
    drop(_sync_lock);

    // Reveal the 3D scene immediately without warming or waiting for background
    // compilation. Every captured frame from the first cold frame through
    // completion must match either the intact prior frame or the final ready
    // scene byte for byte: never matte shaded fallbacks or vanished volumes.
    let (_lock, renderer) =
        support::headless_renderer_parts_compiling_in_background().expect("GPU required");
    let (mut shell, show_handle) =
        build_scene_shell(renderer, opaque, translucent, volume, InitialView::Hidden);
    shell.update();
    let hidden = shell
        .renderer()
        .capture_frame(WIDTH, HEIGHT)
        .expect("initial hidden frame");

    show_handle.borrow().expect("show state").set(true);
    shell.update();
    let deadline = web_time::Instant::now() + std::time::Duration::from_secs(15);
    let mut saw_scene = false;
    let mut final_pixels = Vec::new();
    loop {
        let frame = shell
            .renderer()
            .capture_frame(WIDTH, HEIGHT)
            .expect("cold reveal frame");
        let is_hidden = frame.pixels == hidden.pixels;
        let is_ready = frame.pixels == reference.pixels;
        assert!(
            is_hidden || is_ready,
            "cold reveal drew intermediate pixels during compilation"
        );
        if is_ready {
            saw_scene = true;
            final_pixels = frame.pixels;
        }
        if saw_scene
            && !shell.renderer().awaits_pipelines()
            && !shell.renderer().needs_frame_warmup()
        {
            break;
        }
        assert!(
            web_time::Instant::now() < deadline,
            "cold 3D scene did not finish compiling and reveal in time"
        );
        std::thread::yield_now();
        shell.update();
    }
    assert!(saw_scene, "cold 3D scene must eventually reveal");
    support::assert_same_bytes(
        "cold reveal final vs synchronous reference",
        WIDTH,
        &final_pixels,
        &reference.pixels,
    );
}
