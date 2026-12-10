use std::{cell::Cell, sync::Arc};

use cranpose_core::remember;
use cranpose_macros::composable;
use cranpose_ui::{
    Color, GraphicsLayer, Modifier, Size,
    space::{Camera, Light, Mat4, Material, Mesh, MeshSurface, Multisample, Scene3d, Shaded, Vec3},
    widgets::{Box, BoxSpec},
};

use crate::support;

const FRAME_WIDTH: u32 = 400;
const FRAME_HEIGHT: u32 = 300;
const FOCAL_LENGTH: f32 = 600.0;
const EYE_Z: f32 = -800.0;

#[derive(Clone, Copy)]
enum LightKind {
    Hard,
    Soft,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TiltedScene {
    Solo,
    ForegroundOnly,
    OverWall,
    WithCaster,
    SmallCloseCaster,
    AlphaCutoutOverlay,
    PhaseCollisionTranslucent,
    PhaseCollisionOpaqueEdge,
    TranslucentOnly,
}

thread_local! {
    static LIGHT_KIND: Cell<LightKind> = const { Cell::new(LightKind::Soft) };
    static SCENE: Cell<TiltedScene> = const { Cell::new(TiltedScene::Solo) };
}

fn camera() -> Camera {
    Camera::look_at(
        Vec3::new(0.0, 0.0, EYE_Z),
        Vec3::ZERO,
        Vec3::new(0.0, 1.0, 0.0),
        FOCAL_LENGTH,
    )
}

fn scene_light(kind: LightKind) -> Light {
    Light {
        direction: Vec3::new(0.42, 0.55, 0.72),
        ambient: 0.3,
        shadows: true,
        size: match kind {
            LightKind::Hard => 0.0,
            LightKind::Soft => 0.45,
        },
    }
}

fn tilted_transform(z_offset: f32, width: f32, height: f32) -> Mat4 {
    Mat4::translation(Vec3::new(-0.5, -0.5, 0.0))
        .then(&Mat4::scaling(Vec3::new(width, height, 1.0)))
        .then(&Mat4::rotation_y(0.55))
        .then(&Mat4::translation(Vec3::new(0.0, 0.0, z_offset)))
}

fn plane_transform(width: f32, height: f32, at: Vec3) -> Mat4 {
    Mat4::translation(Vec3::new(-0.5, -0.5, 0.0))
        .then(&Mat4::scaling(Vec3::new(width, height, 1.0)))
        .then(&Mat4::translation(at))
}

fn scene_planes(scene: TiltedScene) -> Vec<(Mat4, Color, bool)> {
    let red = Color(0.9, 0.2, 0.2, 1.0);
    let wall = Color(0.85, 0.85, 0.85, 1.0);
    let caster = Color(0.2, 0.2, 0.9, 1.0);
    match scene {
        TiltedScene::Solo => vec![(tilted_transform(120.0, 500.0, 400.0), red, true)],
        TiltedScene::ForegroundOnly => vec![(tilted_transform(0.0, 180.0, 180.0), red, true)],
        TiltedScene::OverWall => vec![
            (tilted_transform(0.0, 180.0, 180.0), red, true),
            (
                plane_transform(900.0, 700.0, Vec3::new(0.0, 0.0, 180.0)),
                wall,
                true,
            ),
        ],
        TiltedScene::WithCaster => vec![
            (tilted_transform(120.0, 500.0, 400.0), red, true),
            (
                plane_transform(150.0, 150.0, Vec3::new(-60.0, -80.0, 20.0)),
                caster,
                true,
            ),
        ],
        // A thin caster strip hovering above a wide receiver under a wide soft
        // light (like a curled stamp edge): coarse blocker rings jump over it.
        TiltedScene::SmallCloseCaster => vec![
            (
                plane_transform(500.0, 400.0, Vec3::new(0.0, 0.0, 20.0)),
                red,
                false,
            ),
            (
                plane_transform(24.0, 140.0, Vec3::new(-20.0, 0.0, -25.0)),
                caster,
                true,
            ),
        ],
        TiltedScene::AlphaCutoutOverlay => vec![
            (tilted_transform(120.0, 500.0, 400.0), red, true),
            (
                plane_transform(150.0, 150.0, Vec3::new(-60.0, -80.0, 20.0)),
                caster,
                true,
            ),
        ],
        TiltedScene::PhaseCollisionTranslucent | TiltedScene::PhaseCollisionOpaqueEdge => {
            let (back_z, front_z) = phase_collision_depths();
            let caster_z = front_z + 4.0;
            let mut planes = vec![
                (
                    plane_transform(700.0, 600.0, Vec3::new(0.0, 0.0, back_z)),
                    wall,
                    false,
                ),
                (
                    plane_transform(220.0, 220.0, Vec3::new(-100.0, -90.0, caster_z)),
                    caster,
                    true,
                ),
            ];
            if matches!(scene, TiltedScene::PhaseCollisionOpaqueEdge) {
                planes.push((
                    plane_transform(120.0, 220.0, Vec3::new(82.0, -20.0, front_z)),
                    Color(0.2, 0.9, 0.2, 1.0),
                    false,
                ));
            }
            planes
        }
        TiltedScene::TranslucentOnly => Vec::new(),
    }
}

// World z coordinates whose clip depths (0.99 and 0.9895359) differ by exactly
// one 2*pi period of `96 * log2(1 - clip_z)`.
fn phase_collision_depths() -> (f32, f32) {
    let near = camera().near();
    let back_z = EYE_Z + near / (1.0 - 0.99_f32);
    let front_z = EYE_Z + near / (1.0 - 0.989_535_9_f32);
    (back_z, front_z)
}

const TRANSPARENT_BAND_WGSL: &str = "
fn shade(surface: ShadedSurface) -> vec4<f32> {
    let inside = all(abs(surface.uv - vec2<f32>(0.5)) < vec2<f32>(0.15));
    if (!inside) {
        return vec4<f32>(0.0);
    }
    let lit = surface.ambient + (1.0 - surface.ambient) * surface.lit;
    return vec4<f32>(surface.color.rgb * lit, 1.0);
}
";

#[composable]
fn SoftShadowBiasScene() {
    let plane = remember(|| Arc::new(Mesh::plane())).with(Arc::clone);
    let kind = LIGHT_KIND.with(Cell::get);
    let scene = SCENE.with(Cell::get);
    let planes = scene_planes(scene);
    Box(
        Modifier::empty()
            .required_size(Size::new(FRAME_WIDTH as f32, FRAME_HEIGHT as f32))
            .scene3d(move || Scene3d {
                camera: camera(),
                light: Some(scene_light(kind)),
                eye: None,
                multisample: Multisample::Off,
            }),
        BoxSpec::default(),
        move || {
            for &(transform, color, casts_shadow) in &planes {
                let mesh = Arc::clone(&plane);
                Box(
                    Modifier::empty()
                        .required_size(Size::new(128.0, 128.0))
                        .mesh_surface(move || MeshSurface {
                            mesh: Arc::clone(&mesh),
                            transform,
                            material: Material::Lit,
                            casts_shadow,
                            solid: true,
                        })
                        .background(color),
                    BoxSpec::default(),
                    || {},
                );
            }
            ExtraSoftShadowSurfaces(scene, Arc::clone(&plane));
        },
    );
}

#[composable]
fn TranslucentLitPlane(
    plane: Arc<Mesh>,
    transform: Mat4,
    alpha: f32,
    color: Color,
    casts_shadow: bool,
) {
    Box(
        Modifier::empty()
            .required_size(Size::new(128.0, 128.0))
            .graphics_layer(move || GraphicsLayer {
                alpha,
                ..GraphicsLayer::default()
            })
            .mesh_surface(move || MeshSurface {
                mesh: Arc::clone(&plane),
                transform,
                material: Material::Lit,
                casts_shadow,
                solid: true,
            })
            .background(color),
        BoxSpec::default(),
        || {},
    );
}

#[composable]
fn ExtraSoftShadowSurfaces(scene: TiltedScene, plane: Arc<Mesh>) {
    match scene {
        TiltedScene::AlphaCutoutOverlay => {
            let shader: Arc<str> = Arc::from(TRANSPARENT_BAND_WGSL);
            Box(
                Modifier::empty()
                    .required_size(Size::new(128.0, 128.0))
                    .mesh_surface(move || MeshSurface {
                        mesh: Arc::clone(&plane),
                        transform: plane_transform(380.0, 280.0, Vec3::new(40.0, 20.0, 10.0)),
                        material: Material::Shaded(Shaded {
                            shader: Arc::clone(&shader),
                            params: [0.0; Shaded::PARAMS],
                        }),
                        casts_shadow: false,
                        solid: true,
                    })
                    .background(Color(0.2, 0.8, 0.2, 1.0)),
                BoxSpec::default(),
                || {},
            );
        }
        TiltedScene::PhaseCollisionTranslucent => {
            let (_, front_z) = phase_collision_depths();
            TranslucentLitPlane(
                plane,
                plane_transform(140.0, 220.0, Vec3::new(75.0, -20.0, front_z)),
                0.99,
                Color(0.2, 0.9, 0.2, 1.0),
                false,
            );
        }
        TiltedScene::TranslucentOnly => {
            TranslucentLitPlane(
                Arc::clone(&plane),
                plane_transform(500.0, 400.0, Vec3::new(0.0, 0.0, 120.0)),
                0.9,
                Color(0.9, 0.2, 0.2, 1.0),
                false,
            );
            TranslucentLitPlane(
                plane,
                plane_transform(150.0, 150.0, Vec3::new(-60.0, -80.0, 20.0)),
                0.9,
                Color(0.2, 0.2, 0.9, 1.0),
                true,
            );
        }
        _ => {}
    }
}

fn capture(scene: TiltedScene, kind: LightKind) -> Option<cranpose_render_wgpu::CapturedFrame> {
    SCENE.with(|slot| slot.set(scene));
    LIGHT_KIND.with(|slot| slot.set(kind));
    let (_lock, mut shell) = support::app_shell_for(
        SoftShadowBiasScene,
        FRAME_WIDTH,
        FRAME_HEIGHT,
        wgpu::TextureFormat::Rgba8Unorm,
        |_| {},
    )?;
    Some(support::warm_shell_frame(&mut shell, FRAME_WIDTH, FRAME_HEIGHT).0)
}

fn pixel(frame: &cranpose_render_wgpu::CapturedFrame, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * frame.width + x) * 4) as usize;
    [
        frame.pixels[idx],
        frame.pixels[idx + 1],
        frame.pixels[idx + 2],
        frame.pixels[idx + 3],
    ]
}

#[test]
fn unobstructed_tilted_plane_does_not_self_shadow_under_soft_light() {
    let Some(hard) = capture(TiltedScene::Solo, LightKind::Hard) else {
        return;
    };
    let Some(soft) = capture(TiltedScene::Solo, LightKind::Soft) else {
        return;
    };
    let mut max_diff = 0u8;
    let mut sampled = 0usize;
    for y in (90..210).step_by(6) {
        for x in (110..290).step_by(6) {
            let h = pixel(&hard, x, y);
            let s = pixel(&soft, x, y);
            assert!(h[0] > 100, "tilted red plane covers ({x}, {y}): {h:?}");
            let diff = h[0].abs_diff(s[0]);
            max_diff = max_diff.max(diff);
            sampled += 1;
        }
    }
    assert!(sampled > 100);
    assert!(
        max_diff <= 2,
        "unobstructed tilted plane self-shadowed under soft light: max red diff {max_diff}"
    );
}

#[test]
fn tilted_foreground_plane_is_not_shadowed_by_the_wall_behind_it() {
    let Some(without_wall) = capture(TiltedScene::ForegroundOnly, LightKind::Soft) else {
        return;
    };
    let Some(with_wall) = capture(TiltedScene::OverWall, LightKind::Soft) else {
        return;
    };
    let mut max_diff = 0u8;
    let mut sampled = 0usize;
    for y in (115..185).step_by(5) {
        for x in (155..245).step_by(5) {
            let base = pixel(&without_wall, x, y);
            let over = pixel(&with_wall, x, y);
            assert!(
                base[0] > 40 && base[1] < 60,
                "foreground red plane covers ({x}, {y}): {base:?}"
            );
            max_diff = max_diff.max(base[0].abs_diff(over[0]));
            sampled += 1;
        }
    }
    assert!(sampled > 100);
    assert!(
        max_diff <= 2,
        "wall behind tilted foreground plane falsely shadowed it: max red diff {max_diff}"
    );
    // The foreground plane still casts a shadow onto the wall to its lower right.
    let lit_wall = pixel(&with_wall, 60, 60);
    let shadowed_wall = pixel(&with_wall, 265, 225);
    assert!(
        lit_wall[0] > shadowed_wall[0] + 25,
        "tilted foreground plane should still shadow the back wall: lit={lit_wall:?} shadow={shadowed_wall:?}"
    );
}

#[test]
fn real_caster_still_casts_soft_shadow_onto_tilted_receiver() {
    let Some(unlit_caster) = capture(TiltedScene::Solo, LightKind::Soft) else {
        return;
    };
    let Some(with_caster) = capture(TiltedScene::WithCaster, LightKind::Soft) else {
        return;
    };
    let mut darkest_drop = 0u8;
    for y in (120..220).step_by(4) {
        for x in (170..270).step_by(4) {
            let base = pixel(&unlit_caster, x, y);
            let cast = pixel(&with_caster, x, y);
            if base[0] > 100 && cast[2] < 80 {
                darkest_drop = darkest_drop.max(base[0].saturating_sub(cast[0]));
            }
        }
    }
    assert!(
        darkest_drop > 30,
        "real caster must still darken the tilted receiver under soft light: darkest drop {darkest_drop}"
    );
}

#[test]
fn small_close_caster_shadow_has_no_salt_and_pepper_dropouts() {
    let Some(hard) = capture(TiltedScene::SmallCloseCaster, LightKind::Hard) else {
        return;
    };
    let Some(soft) = capture(TiltedScene::SmallCloseCaster, LightKind::Soft) else {
        return;
    };
    // Measure horizontal neighbor jumps across the shadow cast to the lower-right
    // of the small close caster: salt-and-pepper blocker-search dropouts jump
    // abruptly between fully lit and fully shadowed on adjacent pixels.
    let mut max_neighbor_jump = 0u8;
    let mut shadowed_pixels = 0usize;
    let mut dropouts = 0usize;
    let lit_ref = pixel(&soft, 40, 40)[0];
    // Sample along the strip's middle span (away from its top/bottom end caps)
    // where a real soft shadow stays continuous and smooth.
    for y in 130..190 {
        for x in 190..260 {
            let h = pixel(&hard, x, y);
            let s = pixel(&soft, x, y);
            if h[2] < 80 && s[2] < 80 && lit_ref > h[0] + 25 {
                shadowed_pixels += 1;
                if lit_ref.saturating_sub(s[0]) < 8 {
                    dropouts += 1;
                }
                let next = pixel(&soft, x + 1, y);
                if next[2] < 80 {
                    max_neighbor_jump = max_neighbor_jump.max(s[0].abs_diff(next[0]));
                }
            }
        }
    }
    eprintln!(
        "[small_close_caster] lit_ref={lit_ref} shadowed={shadowed_pixels} dropouts={dropouts} umbra_jump={max_neighbor_jump}"
    );
    assert!(
        shadowed_pixels > 50,
        "expected hard shadow pixels: {shadowed_pixels}"
    );
    assert_eq!(
        dropouts, 0,
        "thin caster shadow had {dropouts}/{shadowed_pixels} lit dropouts (umbra_jump={max_neighbor_jump})"
    );
    assert!(
        max_neighbor_jump <= 20,
        "thin caster shadow had sharp salt-and-pepper noise: umbra_jump={max_neighbor_jump}"
    );
}

#[test]
fn alpha_lowering_shaded_overlay_preserves_soft_shadow_behind_transparent_band() {
    let Some(base) = capture(TiltedScene::WithCaster, LightKind::Soft) else {
        return;
    };
    let Some(overlay) = capture(TiltedScene::AlphaCutoutOverlay, LightKind::Soft) else {
        return;
    };
    let mut compared = 0usize;
    let mut max_diff = 0u8;
    // Sample inside the overlay's transparent outer band where the caster's soft
    // shadow falls on the red tilted receiver behind it.
    for y in (120..210).step_by(4) {
        for x in (170..235).step_by(4) {
            let b = pixel(&base, x, y);
            let o = pixel(&overlay, x, y);
            // Skip pixels covered by the opaque green center of the overlay or the blue caster.
            if o[1] > 100 || b[2] > 80 {
                continue;
            }
            compared += 1;
            max_diff = max_diff.max(b[0].abs_diff(o[0]));
        }
    }
    assert!(
        compared > 50,
        "expected shadowed background samples under transparent band: {compared}"
    );
    assert!(
        max_diff <= 2,
        "transparent band of alpha-lowering shader erased soft shadow behind it: max red diff {max_diff}"
    );
}

fn assert_lit_green_matches_hard(scene: TiltedScene, (min_green, max_rb): (u8, u8), label: &str) {
    let Some(hard) = capture(scene, LightKind::Hard) else {
        return;
    };
    let Some(soft) = capture(scene, LightKind::Soft) else {
        return;
    };
    let mut max_diff = 0u8;
    let mut sampled = 0usize;
    let mut worst = (0u32, 0u32, [0u8; 4], [0u8; 4]);
    for y in 90..210 {
        for x in 200..280 {
            let h = pixel(&hard, x, y);
            let s = pixel(&soft, x, y);
            if h[1] > min_green && h[0] < max_rb && h[2] < max_rb {
                sampled += 1;
                let diff = h[1].abs_diff(s[1]);
                if diff > max_diff {
                    max_diff = diff;
                    worst = (x, y, h, s);
                }
            }
        }
    }
    assert!(
        sampled > 200,
        "{label}: expected lit green samples: {sampled}"
    );
    assert!(
        max_diff <= 4,
        "{label}: clip_z=0.9895359 took shadow from clip_z=0.99: max green diff {max_diff} at {worst:?}"
    );
}

#[test]
fn translucent_receiver_at_wrapped_depth_does_not_inherit_back_wall_shadow() {
    assert_lit_green_matches_hard(
        TiltedScene::PhaseCollisionTranslucent,
        (150, 80),
        "phase_collision_translucent",
    );
}

#[test]
fn opaque_edge_at_wrapped_depth_does_not_bleed_back_wall_shadow() {
    // Exclude the 1px anti-aliased edge blended with the back wall; keep the
    // first fully opaque pixel whose half-res neighborhood spans the wall.
    assert_lit_green_matches_hard(
        TiltedScene::PhaseCollisionOpaqueEdge,
        (175, 60),
        "phase_collision_opaque_edge",
    );
}

#[test]
fn translucent_only_soft_scene_skips_half_mask_pass_and_keeps_shadow() {
    let can_time = {
        let _lock = support::gpu_test_lock();
        let Ok(adapter) = support::device::headless_adapter(wgpu::Backends::all()) else {
            return;
        };
        adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY)
    };

    SCENE.with(|slot| slot.set(TiltedScene::TranslucentOnly));
    LIGHT_KIND.with(|slot| slot.set(LightKind::Soft));
    let _lock = support::lock_gpu_test();
    let _toggle = support::GpuPassTimingGuard::set();
    let Ok(renderer) = support::compiling_renderer(support::device::Pipelines::Inline) else {
        return;
    };
    let root_key = cranpose_core::location_key(file!(), line!(), column!());
    let mut shell = cranpose_app_shell::AppShell::new(renderer, root_key, SoftShadowBiasScene);
    shell.set_viewport(FRAME_WIDTH as f32, FRAME_HEIGHT as f32);
    shell.set_buffer_size(FRAME_WIDTH, FRAME_HEIGHT);
    shell.update();
    let mut frame = support::warm_shell_frame(&mut shell, FRAME_WIDTH, FRAME_HEIGHT).0;
    for _ in 0..16 {
        shell.update();
        frame = shell
            .renderer()
            .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
            .expect("capture translucent-only soft scene");
    }
    let report = shell.renderer().gpu_pass_timings();

    let lit = pixel(&frame, 320, 80);
    let mut darkest_drop = 0u8;
    for y in (120..220).step_by(4) {
        for x in (170..270).step_by(4) {
            let p = pixel(&frame, x, y);
            if p[2] < 80 {
                darkest_drop = darkest_drop.max(lit[0].saturating_sub(p[0]));
            }
        }
    }
    assert!(
        darkest_drop > 25,
        "translucent-only soft scene must still render soft shadow: lit={lit:?} darkest_drop={darkest_drop}"
    );
    if can_time {
        assert!(
            report.frames > 0,
            "adapters with TIMESTAMP_QUERY must record timed frames: {report:?}"
        );
        assert_eq!(
            report.invalid_frames, 0,
            "empty clear passes must not invalidate frame timestamps: {report:?}"
        );
        let clear_passes = report
            .entries
            .iter()
            .find(|entry| entry.label == "Clear Pass")
            .map_or(0, |entry| entry.passes);
        assert_eq!(
            clear_passes, 0,
            "zero-draw clear passes must not be timed: {report:?}"
        );
        let mask_passes = report
            .entries
            .iter()
            .find(|entry| entry.label == "Scene Half Shadow Mask")
            .map_or(0, |entry| entry.passes);
        assert_eq!(
            mask_passes, 0,
            "translucent-only soft scene must skip the half-resolution mask pass: {report:?}"
        );
    }
}

#[test]
fn alternating_soft_scene_sizes_render_cleanly_across_cached_masks() {
    SCENE.with(|slot| slot.set(TiltedScene::WithCaster));
    LIGHT_KIND.with(|slot| slot.set(LightKind::Soft));
    let Some((_lock, mut shell)) = support::app_shell_for(
        SoftShadowBiasScene,
        FRAME_WIDTH,
        FRAME_HEIGHT,
        wgpu::TextureFormat::Rgba8Unorm,
        |_| {},
    ) else {
        return;
    };
    let small = (280u32, 210u32);
    let large = (FRAME_WIDTH, FRAME_HEIGHT);
    let mut last_small = None;
    let mut last_large = None;
    for _ in 0..4 {
        shell.set_viewport(large.0 as f32, large.1 as f32);
        shell.set_buffer_size(large.0, large.1);
        last_large = Some(support::warm_shell_frame(&mut shell, large.0, large.1).0);

        shell.set_viewport(small.0 as f32, small.1 as f32);
        shell.set_buffer_size(small.0, small.1);
        last_small = Some(support::warm_shell_frame(&mut shell, small.0, small.1).0);
    }
    for (label, frame) in [
        ("large", last_large.expect("large frame")),
        ("small", last_small.expect("small frame")),
    ] {
        let lit = pixel(&frame, frame.width * 4 / 5, frame.height / 4);
        let mut darkest_drop = 0u8;
        for y in ((frame.height / 3)..(frame.height * 3 / 4)).step_by(4) {
            for x in ((frame.width * 2 / 5)..(frame.width * 7 / 10)).step_by(4) {
                let p = pixel(&frame, x, y);
                if p[2] < 80 {
                    darkest_drop = darkest_drop.max(lit[0].saturating_sub(p[0]));
                }
            }
        }
        assert!(
            darkest_drop > 25,
            "alternating soft scene {label} lost soft shadow: lit={lit:?} darkest_drop={darkest_drop}"
        );
    }
}
