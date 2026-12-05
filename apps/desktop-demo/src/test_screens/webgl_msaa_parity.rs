// Deterministic parity screens for verifying multisampled default-framebuffer
// rendering against single-sampled captures and CPU output across 2D draws,
// `Multisample::Off` scenes, overlapping `Multisample::X4` scenes, shifted
// glass reads, direct 4x scenes with 2D overlays, and shifted prefix copies.

use std::sync::Arc;

use cranpose_core::{remember, rememberMutableStateOf};
use cranpose_ui::{
    composable,
    space::{Camera, Glass, Mat4, Material, Mesh, MeshSurface, Multisample, Scene3d, Vec3},
    Alignment, Box, BoxSpec, Brush, Canvas, Color, CornerRadii, Indication, Modifier, Point, Rect,
    RenderEffect, Size, Stroke, StrokeCap, Text, TextStyle,
};

pub const PARITY_WIDTH: u32 = 320;
pub const PARITY_HEIGHT: u32 = 240;

const BG: Color = Color(0.08, 0.10, 0.18, 1.0);
const RED: Color = Color(0.92, 0.16, 0.14, 1.0);
const BLUE: Color = Color(0.12, 0.42, 0.96, 1.0);
const GOLD: Color = Color(0.96, 0.78, 0.18, 1.0);
const TEAL: Color = Color(0.10, 0.74, 0.66, 1.0);
const PILL: Color = Color(0.07, 0.08, 0.16, 0.92);

/// Deterministic screen case rendered at [`PARITY_WIDTH`] x [`PARITY_HEIGHT`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebglMsaaCase {
    Ordinary2d,
    SceneOff,
    OverlappingX4,
    ShiftedGlass,
    DirectX4Overlay,
    ShiftedDirectCopy,
}

impl WebglMsaaCase {
    pub fn from_tab_name(name: &str) -> Option<Self> {
        match name {
            "webgl_msaa_2d" => Some(Self::Ordinary2d),
            "webgl_msaa_off" => Some(Self::SceneOff),
            "webgl_msaa_overlap" => Some(Self::OverlappingX4),
            "webgl_msaa_glass" => Some(Self::ShiftedGlass),
            "webgl_msaa_direct" => Some(Self::DirectX4Overlay),
            "webgl_msaa_prefix" => Some(Self::ShiftedDirectCopy),
            _ => None,
        }
    }
}

fn parity_camera(size: Size) -> Camera {
    let focal = Camera::focal_length_for(size.height.max(1.0), 0.42);
    let (cx, cy) = (size.width * 0.5, size.height * 0.5);
    Camera::look_at(
        Vec3::new(cx, cy, -focal),
        Vec3::new(cx, cy, 0.0),
        Vec3::new(0.0, 1.0, 0.0),
        focal,
    )
}

#[composable]
pub fn WebglMsaaParityScreen(case: WebglMsaaCase) {
    match case {
        WebglMsaaCase::Ordinary2d => Ordinary2dScreen(),
        WebglMsaaCase::SceneOff => SceneOffScreen(),
        WebglMsaaCase::OverlappingX4 => OverlappingX4Screen(),
        WebglMsaaCase::ShiftedGlass => ShiftedGlassScreen(),
        WebglMsaaCase::DirectX4Overlay => DirectX4OverlayScreen(),
        WebglMsaaCase::ShiftedDirectCopy => ShiftedDirectCopyScreen(),
    }
}

#[composable]
fn Ordinary2dScreen() {
    Box(
        Modifier::empty().fill_max_size().background(BG),
        BoxSpec::default(),
        || {
            Canvas(Modifier::empty().fill_max_size(), |scope| {
                // Integer fill rect, fractional rounded rect, diagonal chevron lines
                // (all match CPU PixelsRenderer and GPU captures), plus fractional
                // unturned fill rects (expose unpadded MSAA coverage bugs vs captures).
                scope.draw_rect_at(
                    Rect {
                        x: 20.0,
                        y: 16.0,
                        width: 68.0,
                        height: 36.0,
                    },
                    Brush::solid(RED),
                );
                scope.draw_rect_at(
                    Rect {
                        x: 20.25,
                        y: 64.25,
                        width: 68.5,
                        height: 18.5,
                    },
                    Brush::solid(RED),
                );
                scope.draw_rect_at(
                    Rect {
                        x: 28.75,
                        y: 92.25,
                        width: 64.25,
                        height: 3.5,
                    },
                    Brush::solid(GOLD),
                );
                scope.draw_round_rect_at_stroked(
                    Rect {
                        x: 118.0,
                        y: 26.0,
                        width: 84.0,
                        height: 52.0,
                    },
                    Brush::solid(TEAL),
                    CornerRadii::uniform(14.0),
                    Stroke::new(2.0),
                );
                scope.draw_round_rect_at(
                    Rect {
                        x: 118.3,
                        y: 90.4,
                        width: 84.6,
                        height: 26.2,
                    },
                    Brush::solid(BLUE),
                    CornerRadii::uniform(8.0),
                );
                // Diagonal round-cap chevron lines like Explainer's ScrollPill.
                let stroke = Stroke::new(2.0).with_cap(StrokeCap::Round);
                let brush = Brush::solid(Color::WHITE);
                scope.draw_line(
                    brush.clone(),
                    Point::new(228.3, 42.2),
                    Point::new(244.7, 59.6),
                    stroke,
                );
                scope.draw_line(
                    brush,
                    Point::new(244.7, 59.6),
                    Point::new(261.1, 42.2),
                    stroke,
                );
            });
            Box(
                Modifier::empty()
                    .offset(24.0, 128.0)
                    .background(PILL)
                    .padding_symmetric(14.0, 8.0),
                BoxSpec::default(),
                || {
                    Text("Parity 2D", Modifier::empty(), TextStyle::default());
                },
            );
            Box(
                Modifier::empty()
                    .offset(176.0, 128.0)
                    .rounded_corners(12.0)
                    .background(PILL)
                    .padding_symmetric(14.0, 8.0),
                BoxSpec::default(),
                || {
                    Text("Pill", Modifier::empty(), TextStyle::default());
                },
            );
        },
    );
}

#[composable]
fn TiltedQuadScene(
    size: Size,
    multisample: Multisample,
    color: Color,
    angle: f32,
    depth: f32,
    center: (f32, f32),
    extent: f32,
) {
    let plane = remember(|| Arc::new(Mesh::plane())).with(Arc::clone);
    Box(
        Modifier::empty()
            .required_size(size)
            .scene3d(move || Scene3d {
                camera: parity_camera(size),
                light: None,
                eye: None,
                multisample,
            }),
        BoxSpec::default(),
        move || {
            let plane = Arc::clone(&plane);
            Box(
                Modifier::empty()
                    .required_size(Size::new(extent, extent))
                    .mesh_surface(move || {
                        let half = Vec3::new(-extent * 0.5, -extent * 0.5, 0.0);
                        let transform = Mat4::scaling(Vec3::new(extent, extent, 1.0))
                            .then(&Mat4::translation(half))
                            .then(&Mat4::rotation_z(angle))
                            .then(&Mat4::translation(Vec3::new(center.0, center.1, depth)));
                        MeshSurface {
                            mesh: Arc::clone(&plane),
                            transform,
                            material: Material::Unlit,
                            casts_shadow: false,
                            solid: true,
                        }
                    })
                    .background(color),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

#[composable]
fn SceneOffScreen() {
    let size = Size::new(PARITY_WIDTH as f32, PARITY_HEIGHT as f32);
    Box(
        Modifier::empty().fill_max_size().background(BG),
        BoxSpec::default(),
        move || {
            TiltedQuadScene(
                size,
                Multisample::Off,
                GOLD,
                0.42,
                0.0,
                (size.width * 0.5, size.height * 0.5),
                120.0,
            );
        },
    );
}

#[composable]
fn OverlappingX4Screen() {
    let size = Size::new(PARITY_WIDTH as f32, PARITY_HEIGHT as f32);
    Box(
        Modifier::empty().fill_max_size().background(BG),
        BoxSpec::default(),
        move || {
            // Two separate X4 scenes with identical tilted edges: separate
            // resolves blend the half-covered edge of blue over red into purple,
            // whereas sharing MSAA subsamples overwrites red with blue.
            TiltedQuadScene(
                size,
                Multisample::X4,
                RED,
                0.45,
                0.0,
                (size.width * 0.5, size.height * 0.5),
                120.0,
            );
            TiltedQuadScene(
                size,
                Multisample::X4,
                BLUE,
                0.45,
                0.0,
                (size.width * 0.5, size.height * 0.5),
                120.0,
            );
        },
    );
}

#[composable]
fn ShiftedGlassScreen() {
    let size = Size::new(PARITY_WIDTH as f32, PARITY_HEIGHT as f32);
    let plane = remember(|| Arc::new(Mesh::plane())).with(Arc::clone);
    let sphere = remember(|| Arc::new(Mesh::sphere(24, 16))).with(Arc::clone);
    Box(
        Modifier::empty().fill_max_size().background(BG),
        BoxSpec::default(),
        move || {
            let plane = Arc::clone(&plane);
            let sphere = Arc::clone(&sphere);
            // Striped high-contrast backdrop behind both the shifted 3D glass and 2D blur.
            Canvas(Modifier::empty().fill_max_size(), |scope| {
                for i in 0..8u32 {
                    let color = if i % 2 == 0 { RED } else { GOLD };
                    scope.draw_rect_at(
                        Rect {
                            x: (i * 40) as f32,
                            y: 0.0,
                            width: 40.0,
                            height: PARITY_HEIGHT as f32,
                        },
                        Brush::solid(color),
                    );
                }
            });
            Box(
                Modifier::empty()
                    .required_size(size)
                    .scene3d(move || Scene3d {
                        camera: parity_camera(size),
                        light: None,
                        eye: None,
                        multisample: Multisample::X4,
                    }),
                BoxSpec::default(),
                move || {
                    let plane = Arc::clone(&plane);
                    let sphere = Arc::clone(&sphere);
                    Box(
                        Modifier::empty()
                            .required_size(Size::new(90.0, 90.0))
                            .mesh_surface(move || MeshSurface {
                                mesh: Arc::clone(&plane),
                                transform: Mat4::scaling(Vec3::new(90.0, 90.0, 1.0))
                                    .then(&Mat4::translation(Vec3::new(148.0, 48.0, 0.0))),
                                material: Material::Unlit,
                                casts_shadow: false,
                                solid: true,
                            })
                            .background(TEAL),
                        BoxSpec::default(),
                        || {},
                    );
                    // Shifted glass lens at (192, 92) forcing a non-zero backdrop read origin.
                    Box(
                        Modifier::empty()
                            .required_size(Size::new(64.0, 64.0))
                            .mesh_surface(move || MeshSurface {
                                mesh: Arc::clone(&sphere),
                                transform: Mat4::scaling(Vec3::new(36.0, 36.0, 36.0))
                                    .then(&Mat4::translation(Vec3::new(192.0, 92.0, -30.0))),
                                material: Material::Glass(Glass::clear(24.0)),
                                casts_shadow: false,
                                solid: false,
                            }),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
            // Shifted 2D backdrop blur pane at (24, 148).
            Box(
                Modifier::empty()
                    .offset(24.0, 148.0)
                    .size(Size::new(120.0, 64.0))
                    .backdrop_effect(RenderEffect::blur(6.0))
                    .background(Color(1.0, 1.0, 1.0, 0.22))
                    .rounded_corners(12.0),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

#[composable]
fn DirectX4OverlayScreen() {
    let size = Size::new(PARITY_WIDTH as f32, PARITY_HEIGHT as f32);
    Box(
        Modifier::empty().fill_max_size().background(BG),
        BoxSpec {
            content_alignment: Alignment::TOP_START,
            ..BoxSpec::default()
        },
        move || {
            // Header drawn before the scene, disjoint from the 3D quad.
            Box(
                Modifier::empty()
                    .offset(12.0, 8.0)
                    .rounded_corners(10.0)
                    .background(PILL)
                    .padding_symmetric(10.0, 4.0),
                BoxSpec::default(),
                || {
                    Text("Header", Modifier::empty(), TextStyle::default());
                },
            );
            // Single X4 scene without glass: eligible for direct multisampled surface.
            TiltedQuadScene(
                size,
                Multisample::X4,
                RED,
                0.48,
                0.0,
                (size.width * 0.5, 98.0),
                96.0,
            );
            // 2D overlay after the scene: fractional unturned fill + half-integer right/bottom
            // fill + rounded pill + chevron + text.
            Canvas(Modifier::empty().fill_max_size(), |scope| {
                scope.draw_rect_at(
                    Rect {
                        x: 18.25,
                        y: 188.75,
                        width: 56.5,
                        height: 22.25,
                    },
                    Brush::solid(GOLD),
                );
                scope.draw_rect_at(
                    Rect {
                        x: 244.0,
                        y: 188.0,
                        width: 20.5,
                        height: 16.5,
                    },
                    Brush::solid(TEAL),
                );
                let stroke = Stroke::new(2.0).with_cap(StrokeCap::Round);
                let brush = Brush::solid(Color::WHITE);
                scope.draw_line(
                    brush.clone(),
                    Point::new(212.3, 198.2),
                    Point::new(220.7, 206.6),
                    stroke,
                );
                scope.draw_line(
                    brush,
                    Point::new(220.7, 206.6),
                    Point::new(229.1, 198.2),
                    stroke,
                );
            });
            Box(
                Modifier::empty()
                    .offset(110.0, 186.0)
                    .rounded_corners(14.0)
                    .background(PILL)
                    .padding_symmetric(14.0, 6.0),
                BoxSpec::default(),
                || {
                    Text("Scroll", Modifier::empty(), TextStyle::default());
                },
            );
        },
    );
}

#[composable]
fn ShiftedDirectCopyScreen() {
    let size = Size::new(PARITY_WIDTH as f32, PARITY_HEIGHT as f32);
    let tick = rememberMutableStateOf(|| 0u32);
    Box(
        Modifier::empty()
            .fill_max_size()
            .clickable_with_indication(Indication::NONE, move |_| {
                tick.set(tick.get().wrapping_add(1));
            }),
        BoxSpec::default(),
        move || {
            // Shifted opaque linear-gradient rectangle as the first draw op on the
            // page: once admitted by `opaque_prefix_cache`, it copies `(48, 24)`
            // out of the direct multisampled surface to `(0, 0)` of a texture,
            // exercising shifted `CopyCanvasToTexture` on WebGL2 `antialias: true`.
            Box(
                Modifier::empty()
                    .offset(48.0, 24.0)
                    .size(Size::new(180.0, 56.0))
                    .draw_behind(|scope| {
                        let size = scope.size();
                        scope.draw_rect_at(
                            Rect {
                                x: 0.0,
                                y: 0.0,
                                width: size.width,
                                height: size.height,
                            },
                            Brush::horizontal_gradient(vec![RED, GOLD, TEAL], 0.0, size.width),
                        );
                    }),
                BoxSpec::default(),
                || {},
            );
            // Direct-eligible X4 scene below the shifted gradient card.
            let angle = 0.35 + (tick.get() as f32) * 0.02;
            TiltedQuadScene(
                size,
                Multisample::X4,
                BLUE,
                angle,
                0.0,
                (size.width * 0.5, 174.0),
                96.0,
            );
        },
    );
}
