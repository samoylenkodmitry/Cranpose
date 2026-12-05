use std::{cell::Cell, sync::Arc};

use cranpose_core::remember;
use cranpose_macros::composable;
use cranpose_render_wgpu::CapturedFrame;
use cranpose_ui::{
    Color, GraphicsLayer, Modifier, Size,
    space::{
        Camera, Glass, Light, Mat4, Material, Mesh, MeshSurface, Multisample, Scene3d, Shaded, Vec3,
    },
    widgets::{Box, BoxSpec, Column, ColumnSpec},
};

use crate::support;

const FRAME_W: u32 = 320;
const FRAME_H: u32 = 280;
const HEADER_H_PX: u32 = 40;
const HEADER_H: f32 = HEADER_H_PX as f32;
const STAGE_H: f32 = 240.0;

#[derive(Clone, Copy, PartialEq)]
struct Case {
    frame_h: u32,
    scroll_y: f32,
    scene_height: f32,
    multisample: Multisample,
    shaded: bool,
    glass: bool,
}

thread_local! {
    static CASE: Cell<Case> = const {
        Cell::new(Case {
            frame_h: FRAME_H,
            scroll_y: 20.0,
            scene_height: STAGE_H,
            multisample: Multisample::X4,
            shaded: false,
            glass: false,
        })
    };
}

// Exercises both `fwidth` (quad parity) and integer-straddling `hash(floor(pos * 2.0))`
// (1-ULP viewport-Y float sensitivity, like Explainer's `floor.wgsl`) plus soft shadow `surface.lit`.
const STRESS_SHADED_WGSL: &str = "
fn hash2(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);
}
fn shade(surface: ShadedSurface) -> vec4<f32> {
    let q = surface.uv * vec2<f32>(320.0, 240.0);
    let fw = fwidth(q);
    let stripe = smoothstep(0.45 - fw.y * 0.5, 0.45 + fw.y * 0.5, fract(q.y * 0.08));
    let grain = hash2(floor(surface.position.xy * 2.0)) * 0.15;
    let lit = surface.ambient + (1.0 - surface.ambient) * surface.lit;
    let base = mix(vec3<f32>(0.85, 0.35, 0.25), vec3<f32>(0.25, 0.55, 0.78), stripe) + vec3<f32>(grain);
    return vec4<f32>(clamp(base * lit, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
";

fn scene_camera(height: f32) -> Camera {
    let focal = Camera::focal_length_for(height, 0.42);
    let mid = Vec3::new(FRAME_W as f32 * 0.5, height * 0.5, 0.0);
    Camera::look_at(
        mid - Vec3::new(0.0, 0.0, focal),
        mid,
        Vec3::new(0.0, 1.0, 0.0),
        focal,
    )
}

fn soft_light() -> Light {
    Light {
        direction: Vec3::new(0.42, 0.55, 0.72),
        ambient: 0.35,
        shadows: true,
        size: 0.45,
    }
}

#[composable]
fn SceneSurfaces(case: Case, stage: Size, plane: Arc<Mesh>, sphere: Arc<Mesh>) {
    let wall_mesh = Arc::clone(&plane);
    let wall_mat = if case.shaded {
        Material::Shaded(Shaded {
            shader: Arc::from(STRESS_SHADED_WGSL),
            params: [0.0; Shaded::PARAMS],
        })
    } else {
        Material::Lit
    };
    Box(
        Modifier::empty()
            .required_size(stage)
            .mesh_surface(move || MeshSurface {
                mesh: Arc::clone(&wall_mesh),
                transform: Mat4::scaling(Vec3::new(stage.width, stage.height, 1.0)),
                material: wall_mat.clone(),
                casts_shadow: false,
                solid: true,
            })
            .background(Color(0.84, 0.82, 0.78, 1.0)),
        BoxSpec::default(),
        || {},
    );
    let caster_mesh = Arc::clone(&plane);
    Box(
        Modifier::empty()
            .required_size(Size::new(90.0, 90.0))
            .mesh_surface(move || MeshSurface {
                mesh: Arc::clone(&caster_mesh),
                transform: Mat4::translation(Vec3::new(-0.5, -0.5, 0.0))
                    .then(&Mat4::scaling(Vec3::new(90.0, 90.0, 1.0)))
                    .then(&Mat4::rotation_y(0.45))
                    .then(&Mat4::translation(Vec3::new(120.0, 110.0, -32.0))),
                material: Material::Lit,
                casts_shadow: true,
                solid: true,
            })
            .background(Color(0.75, 0.16, 0.18, 1.0)),
        BoxSpec::default(),
        || {},
    );
    if case.glass {
        let glass_mesh = Arc::clone(&sphere);
        Box(
            Modifier::empty()
                .required_size(Size::new(80.0, 80.0))
                .mesh_surface(move || MeshSurface {
                    mesh: Arc::clone(&glass_mesh),
                    transform: Mat4::scaling(Vec3::new(32.0, 32.0, 32.0))
                        .then(&Mat4::translation(Vec3::new(210.0, 130.0, -40.0))),
                    material: Material::Glass(Glass::clear(18.0)),
                    casts_shadow: false,
                    solid: false,
                }),
            BoxSpec::default(),
            || {},
        );
    }
}

#[composable]
fn Scrolled3dScene() {
    let case = CASE.with(Cell::get);
    let plane = remember(|| Arc::new(Mesh::plane())).with(Arc::clone);
    let sphere = remember(|| Arc::new(Mesh::sphere(24, 14))).with(Arc::clone);
    let stage = Size::new(FRAME_W as f32, case.scene_height);
    let stage_clip_h = case.frame_h as f32 - HEADER_H;
    Column(
        Modifier::empty()
            .required_size(Size::new(FRAME_W as f32, case.frame_h as f32))
            .background(Color(0.08, 0.09, 0.12, 1.0)),
        ColumnSpec::default(),
        move || {
            Box(
                Modifier::empty()
                    .required_size(Size::new(FRAME_W as f32, HEADER_H))
                    .background(Color(0.12, 0.13, 0.18, 1.0)),
                BoxSpec::default(),
                || {},
            );
            let plane = Arc::clone(&plane);
            let sphere = Arc::clone(&sphere);
            Box(
                Modifier::empty()
                    .required_size(Size::new(FRAME_W as f32, stage_clip_h))
                    .clip_to_bounds(),
                BoxSpec::default(),
                move || {
                    let plane = Arc::clone(&plane);
                    let sphere = Arc::clone(&sphere);
                    Box(
                        Modifier::empty()
                            .required_size(stage)
                            .graphics_layer(move || GraphicsLayer {
                                translation_y: -case.scroll_y,
                                ..GraphicsLayer::default()
                            })
                            .scene3d(move || Scene3d {
                                camera: scene_camera(case.scene_height),
                                light: Some(soft_light()),
                                eye: None,
                                multisample: case.multisample,
                            }),
                        BoxSpec::default(),
                        move || SceneSurfaces(case, stage, Arc::clone(&plane), Arc::clone(&sphere)),
                    );
                },
            );
        },
    );
}

fn capture_case(case: Case) -> Option<CapturedFrame> {
    CASE.with(|slot| slot.set(case));
    let (_lock, mut shell) = support::app_shell_for(
        Scrolled3dScene,
        FRAME_W,
        case.frame_h,
        wgpu::TextureFormat::Rgba8Unorm,
        |_| {},
    )?;
    Some(support::warm_shell_frame(&mut shell, FRAME_W, case.frame_h).0)
}

fn diff_scrolled_1px(
    a: &CapturedFrame,
    b: &CapturedFrame,
    y_start: u32,
    y_end: u32,
) -> (usize, u8) {
    let mut diff_px = 0usize;
    let mut max_diff = 0u8;
    for y in y_start..y_end {
        let yb = y - 1;
        for x in 0..FRAME_W {
            let ia = ((y * FRAME_W + x) * 4) as usize;
            let ib = ((yb * FRAME_W + x) * 4) as usize;
            let d = a.pixels[ia]
                .abs_diff(b.pixels[ib])
                .max(a.pixels[ia + 1].abs_diff(b.pixels[ib + 1]))
                .max(a.pixels[ia + 2].abs_diff(b.pixels[ib + 2]));
            if d > 0 {
                diff_px += 1;
                max_diff = max_diff.max(d);
            }
        }
    }
    (diff_px, max_diff)
}

#[test]
fn multisampled_stage_scene_scroll_y_and_y_plus_1_are_equal() {
    for shaded in [false, true] {
        let Some(f20) = capture_case(Case {
            frame_h: FRAME_H,
            scroll_y: 20.0,
            scene_height: STAGE_H,
            multisample: Multisample::X4,
            shaded,
            glass: false,
        }) else {
            return;
        };
        let f21 = capture_case(Case {
            frame_h: FRAME_H,
            scroll_y: 21.0,
            scene_height: STAGE_H,
            multisample: Multisample::X4,
            shaded,
            glass: false,
        })
        .expect("capture y=21");
        let f22 = capture_case(Case {
            frame_h: FRAME_H,
            scroll_y: 22.0,
            scene_height: STAGE_H,
            multisample: Multisample::X4,
            shaded,
            glass: false,
        })
        .expect("capture y=22");
        let (d01, m01) = diff_scrolled_1px(&f20, &f21, HEADER_H_PX + 1, FRAME_H - 22);
        let (d12, m12) = diff_scrolled_1px(&f21, &f22, HEADER_H_PX + 1, FRAME_H - 23);
        assert_eq!(
            (d01, m01, d12, m12),
            (0, 0, 0, 0),
            "X4 stage scene (shaded={shaded}) crawled on 1px scroll: 20->21=({d01} px, max {m01}), 21->22=({d12} px, max {m12})"
        );
    }
}

#[test]
fn multisampled_oversized_scene_scroll_y_and_y_plus_1_are_equal() {
    let Some(f20) = capture_case(Case {
        frame_h: FRAME_H,
        scroll_y: 20.0,
        scene_height: 460.0,
        multisample: Multisample::X4,
        shaded: false,
        glass: false,
    }) else {
        return;
    };
    let f21 = capture_case(Case {
        frame_h: FRAME_H,
        scroll_y: 21.0,
        scene_height: 460.0,
        multisample: Multisample::X4,
        shaded: false,
        glass: false,
    })
    .expect("capture oversized y=21");
    let f22 = capture_case(Case {
        frame_h: FRAME_H,
        scroll_y: 22.0,
        scene_height: 460.0,
        multisample: Multisample::X4,
        shaded: false,
        glass: false,
    })
    .expect("capture oversized y=22");
    let (d01, m01) = diff_scrolled_1px(&f20, &f21, HEADER_H_PX + 1, FRAME_H - 1);
    let (d12, m12) = diff_scrolled_1px(&f21, &f22, HEADER_H_PX + 1, FRAME_H - 1);
    assert_eq!(
        (d01, m01),
        (0, 0),
        "X4 oversized scene crawled within sliding window: 20->21=({d01} px, max {m01})"
    );
    // Sliding the bounded even window by 2px shifts NDC by 4/282 (1 ULP in f32
    // for non-power-of-two target heights), so boundary pixels in the soft
    // penumbra may round by at most 1/255 (main crawled by 3704 px, max 9).
    assert!(
        m12 <= 1 && d12 <= 32,
        "X4 oversized scene crawled across 2px window step: 21->22=({d12} px, max {m12})"
    );
}

#[test]
fn multisampled_glass_scene_scroll_y_and_y_plus_1_are_equal() {
    let Some(f20) = capture_case(Case {
        frame_h: FRAME_H,
        scroll_y: 20.0,
        scene_height: STAGE_H,
        multisample: Multisample::X4,
        shaded: false,
        glass: true,
    }) else {
        return;
    };
    let f21 = capture_case(Case {
        frame_h: FRAME_H,
        scroll_y: 21.0,
        scene_height: STAGE_H,
        multisample: Multisample::X4,
        shaded: false,
        glass: true,
    })
    .expect("capture glass y=21");
    let (d01, m01) = diff_scrolled_1px(&f20, &f21, HEADER_H_PX + 1, FRAME_H - 22);
    assert_eq!(
        (d01, m01),
        (0, 0),
        "X4 glass scene crawled on 1px scroll: 20->21=({d01} px, max {m01})"
    );
}

#[test]
fn single_sampled_soft_shadow_scene_scroll_y_and_y_plus_1_are_equal() {
    for frame_h in [FRAME_H, FRAME_H + 1] {
        let Some(f20) = capture_case(Case {
            frame_h,
            scroll_y: 20.0,
            scene_height: STAGE_H,
            multisample: Multisample::Off,
            shaded: false,
            glass: false,
        }) else {
            return;
        };
        let f21 = capture_case(Case {
            frame_h,
            scroll_y: 21.0,
            scene_height: STAGE_H,
            multisample: Multisample::Off,
            shaded: false,
            glass: false,
        })
        .expect("capture Off y=21");
        let f22 = capture_case(Case {
            frame_h,
            scroll_y: 22.0,
            scene_height: STAGE_H,
            multisample: Multisample::Off,
            shaded: false,
            glass: false,
        })
        .expect("capture Off y=22");
        let (d01, m01) = diff_scrolled_1px(&f20, &f21, HEADER_H_PX + 1, FRAME_H - 22);
        let (d12, m12) = diff_scrolled_1px(&f21, &f22, HEADER_H_PX + 1, FRAME_H - 23);
        assert_eq!(
            (d01, m01, d12, m12),
            (0, 0, 0, 0),
            "Off soft-shadow scene (frame_h={frame_h}) crawled on 1px scroll: 20->21=({d01} px, max {m01}), 21->22=({d12} px, max {m12})"
        );
    }
}
