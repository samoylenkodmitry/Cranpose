use std::{cell::Cell, sync::Arc};

use cranpose_core::remember;
use cranpose_macros::composable;
use cranpose_ui::{
    Color, Modifier, Size,
    space::{Camera, Light, Mat4, Material, Mesh, MeshSurface, Multisample, Scene3d, Vec3},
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

#[derive(Clone, Copy)]
enum TiltedScene {
    Solo,
    ForegroundOnly,
    OverWall,
    WithCaster,
    SmallCloseCaster,
    WideUmbraCaster,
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
        // A wide caster close to a flat receiver produces both a deep full-umbra
        // core (early-out via max-depth mip) and a soft penumbra border.
        TiltedScene::WideUmbraCaster => vec![
            (
                plane_transform(600.0, 450.0, Vec3::new(0.0, 0.0, 25.0)),
                red,
                false,
            ),
            (
                plane_transform(240.0, 200.0, Vec3::new(-110.0, -95.0, -15.0)),
                caster,
                true,
            ),
        ],
    }
}

#[composable]
fn SoftShadowBiasScene() {
    let plane = remember(|| Arc::new(Mesh::plane())).with(Arc::clone);
    let kind = LIGHT_KIND.with(Cell::get);
    let planes = scene_planes(SCENE.with(Cell::get));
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
        },
    );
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
fn wide_caster_deep_umbra_matches_hard_shadow_and_softens_its_border() {
    let Some(hard) = capture(TiltedScene::WideUmbraCaster, LightKind::Hard) else {
        return;
    };
    let Some(soft) = capture(TiltedScene::WideUmbraCaster, LightKind::Soft) else {
        return;
    };
    let lit_ref = pixel(&soft, 340, 45)[0];
    assert!(lit_ref > 150, "lit corner should be bright red: {lit_ref}");
    let mut umbra_pixels = 0usize;
    let mut max_umbra_diff = 0u8;
    let mut penumbra_pixels = 0usize;
    for y in 40..260 {
        for x in 40..360 {
            let h = pixel(&hard, x, y);
            let s = pixel(&soft, x, y);
            if h[2] >= 80 || s[2] >= 80 {
                continue;
            }
            if lit_ref > h[0] + 50 && h[0].abs_diff(s[0]) <= 2 {
                umbra_pixels += 1;
                max_umbra_diff = max_umbra_diff.max(h[0].abs_diff(s[0]));
            } else if h[0].abs_diff(s[0]) >= 12 {
                penumbra_pixels += 1;
            }
        }
    }
    assert!(
        umbra_pixels > 200 && max_umbra_diff <= 2,
        "wide caster should keep a deep full-umbra core matching hard shadow: umbra={umbra_pixels} diff={max_umbra_diff}"
    );
    assert!(
        penumbra_pixels > 100,
        "wide caster should still soften its shadow border: penumbra={penumbra_pixels}"
    );
}
