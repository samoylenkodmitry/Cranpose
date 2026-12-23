// A wall of tiles on six rings, each half as wide as the one around it, that
// turn and grow into each other every frame while the tiles hold still. The
// pixel renderer paints each ring's triangles again and keeps its picture of
// the wall, so a renderer that draws the wall again, or that allocates for
// its meshes, shows it here. The framebuffer bench shows the screen with
// `SCREEN=falling_rings`.

use std::{f32::consts::TAU, sync::Arc};

use cranpose::prelude::*;
use cranpose_ui_graphics::space::{
    Camera, Mat4, Material, Mesh, MeshSurface, MeshSurfaces, Scene3d, TextureEdges, Vec3,
};

use super::frame_time::frame_time;

const WALL: f32 = 640.0;
const TILES: usize = 10;
const RINGS: i32 = 6;
const RING_STEP: f32 = 0.5;
// The time in which each ring takes the place of the one around it.
const FALL_MS: u64 = 1_600;

const BACKGROUND: Color = Color::from_rgb_u8(15, 18, 32);
const FILLS: [Color; 4] = [
    Color::from_rgb_u8(67, 97, 238),
    Color::from_rgb_u8(240, 238, 230),
    Color::from_rgb_u8(247, 37, 133),
    Color::from_rgb_u8(78, 205, 196),
];

// The part of the wall between two circles about its middle, `RING_STEP`
// apart.
fn ring() -> Mesh {
    const AROUND: u16 = 72;
    const ACROSS: u16 = 6;
    let (mut positions, mut uvs) = (Vec::new(), Vec::new());
    for across in 0..=ACROSS {
        let out = f32::from(across) / f32::from(ACROSS);
        let radius = 0.5 * WALL * (RING_STEP + out * (1.0 - RING_STEP));
        for around in 0..=AROUND {
            let (sine, cosine) = (f32::from(around) / f32::from(AROUND) * TAU).sin_cos();
            let at = [radius * cosine, radius * sine];
            positions.push([at[0], at[1], 0.0]);
            uvs.push(at.map(|along| along / WALL + 0.5));
        }
    }
    let row = u32::from(AROUND) + 1;
    let indices = (0..u32::from(ACROSS))
        .flat_map(|across| (0..u32::from(AROUND)).map(move |around| across * row + around))
        .flat_map(|first| [0, 1, row, row, 1, row + 1].map(|corner| first + corner))
        .collect();
    Mesh::new(positions, uvs, None, indices)
        .expect("a ring")
        .with_texture_edges(TextureEdges::Outline)
}

fn rings() -> MeshSurfaces {
    let mesh = Arc::new(ring());
    let surface = |inward: i32| {
        let scale = RING_STEP.powi(inward);
        MeshSurface {
            mesh: Arc::clone(&mesh),
            transform: Mat4::scaling(Vec3::new(scale, scale, 1.0)),
            material: Material::Unlit,
            casts_shadow: false,
            solid: false,
        }
    };
    MeshSurfaces::new(surface(0), (1..RINGS).map(surface).collect())
}

#[composable]
fn Tiles() {
    let side = WALL / TILES as f32;
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        for row in 0..TILES {
            Row(Modifier::empty(), RowSpec::default(), move || {
                for column in 0..TILES {
                    Box(
                        Modifier::empty()
                            .size(Size::new(side, side))
                            .background(FILLS[(row + 3 * column) % FILLS.len()]),
                        BoxSpec::default(),
                        || {},
                    );
                }
            });
        }
    });
}

#[composable]
pub fn FallingRings() {
    let time = frame_time(|_| {});
    let camera = Camera::look_at(
        Vec3::new(0.0, 0.0, -1_000.0),
        Vec3::ZERO,
        Vec3::new(0.0, 1.0, 0.0),
        1_000.0,
    );
    Box(
        Modifier::empty()
            .fill_max_size()
            .background(BACKGROUND)
            .scene3d(move || Scene3d::new(camera)),
        BoxSpec::default(),
        move || {
            Box(
                Modifier::empty().transform3d(move || {
                    let fallen = (time.get() % FALL_MS) as f32 / FALL_MS as f32;
                    let scale = RING_STEP.powf(-fallen);
                    Mat4::scaling(Vec3::new(scale, scale, 1.0))
                        .then(&Mat4::rotation_z(fallen * TAU))
                }),
                BoxSpec::default(),
                || {
                    Box(
                        Modifier::empty()
                            .required_size(Size::new(WALL, WALL))
                            .mesh_surfaces(rings),
                        BoxSpec::default(),
                        Tiles,
                    );
                },
            );
        },
    );
}
