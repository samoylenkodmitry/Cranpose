// A layer on meshes of any shape shows its picture wherever a ray from the
// scene's eye meets them, while they move and while the picture changes.

#[path = "support/kept_frames.rs"]
mod kept_frames;

use std::{cell::Cell, rc::Rc, sync::Arc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, mutableStateOf, remember};
use cranpose_macros::composable;
use cranpose_render_pixels::{
    PixelsRenderer,
    sprites::{SPRITE_FLOATS, SpriteFrame, SpriteKind, field},
};
use cranpose_ui::{Box, BoxSpec, Column, ColumnSpec, Modifier, Row, RowSpec};
use cranpose_ui_graphics::{
    Color, Point, Size,
    space::{Camera, Mat4, Material, Mesh, MeshSurface, MeshSurfaces, Scene3d, TextureEdges, Vec3},
    whole,
};
use kept_frames::KeptFrames;

const WINDOW: Size = Size {
    width: 360.0,
    height: 240.0,
};
const CONTENT: Size = Size {
    width: 96.0,
    height: 64.0,
};
const COLORS: [[u8; 3]; 4] = [[220, 20, 30], [20, 180, 40], [30, 60, 230], [240, 210, 20]];

fn camera() -> Camera {
    Camera::look_at(
        Vec3::new(40.0, -60.0, -500.0),
        Vec3::ZERO,
        Vec3::new(0.0, 1.0, 0.0),
        480.0,
    )
}

// An open sheet, bent so little that no part of it hides another.
fn bent_sheet() -> Mesh {
    const ACROSS: u32 = 8;
    let (mut positions, mut uvs) = (Vec::new(), Vec::new());
    for column in 0..=ACROSS {
        let u = column as f32 / ACROSS as f32;
        let (sine, cosine) = ((u - 0.5) * 1.2).sin_cos();
        for v in [0.0, 1.0] {
            positions.push([sine, v - 0.5, cosine - 1.0]);
            uvs.push([u, v]);
        }
    }
    let indices = (0..ACROSS)
        .flat_map(|column| [0, 2, 1, 1, 2, 3].map(|corner| column * 2 + corner))
        .collect();
    Mesh::new(positions, uvs, None, indices)
        .expect("a bent sheet")
        .with_texture_edges(TextureEdges::Outline)
}

// The meshes of the layer before the space around them turns.
fn meshes() -> [MeshSurface; 3] {
    let placed = |mesh: Mesh, unit: f32, x: f32, lean: f32| MeshSurface {
        mesh: Arc::new(mesh),
        transform: Mat4::scaling(Vec3::new(unit, unit, unit))
            .then(&Mat4::rotation_x(lean))
            .then(&Mat4::translation(Vec3::new(x, 0.0, 0.0))),
        material: Material::Unlit,
        casts_shadow: false,
        solid: false,
    };
    [
        placed(Mesh::cylinder(16), 42.0, -100.0, 0.5),
        placed(Mesh::sphere(16, 10), 48.0, 0.0, -0.3),
        placed(bent_sheet(), 80.0, 100.0, 0.2),
    ]
}

// The step that brings the meshes to the eye.
const NEAR: u32 = 8;

fn turn(step: u32) -> Mat4 {
    let nearer = if step == NEAR { -430.0 } else { 0.0 };
    Mat4::rotation_y((step as f32 - 4.0) * 0.17)
        .then(&Mat4::translation(Vec3::new(0.0, 0.0, nearer)))
}

#[derive(Clone, Copy, PartialEq)]
struct Shown {
    step: MutableState<u32>,
    first_color: MutableState<usize>,
}

#[composable]
fn Quarter(color: [u8; 3]) {
    let [red, green, blue] = color;
    Box(
        Modifier::empty()
            .size(Size::new(CONTENT.width * 0.5, CONTENT.height * 0.5))
            .background(Color::from_rgb_u8(red, green, blue)),
        BoxSpec::default(),
        || {},
    );
}

#[composable]
fn QuarteredLayer(shown: Shown) {
    let surfaces = remember(meshes);
    let modifier = Modifier::empty()
        .required_size(CONTENT)
        .mesh_surfaces(move || {
            surfaces.with(|[owner, more @ ..]| MeshSurfaces::new(owner.clone(), more.to_vec()))
        });
    Column(modifier, ColumnSpec::default(), move || {
        let first = shown.first_color.value();
        for row in 0..2 {
            Row(Modifier::empty(), RowSpec::default(), move || {
                for column in 0..2 {
                    Quarter(COLORS[(first + row * 2 + column) % COLORS.len()]);
                }
            });
        }
    });
}

#[composable]
fn TurningScene(shown: Rc<Cell<Option<Shown>>>) {
    let state = remember(|| Shown {
        step: mutableStateOf(0),
        first_color: mutableStateOf(0),
    })
    .with(|state| *state);
    shown.set(Some(state));
    Box(
        Modifier::empty()
            .fill_max_size()
            .scene3d(|| Scene3d::new(camera())),
        BoxSpec::default(),
        move || {
            Box(
                Modifier::empty().transform3d(move || turn(state.step.value())),
                BoxSpec::default(),
                move || QuarteredLayer(state),
            );
        },
    );
}

fn pixel(value: f32) -> u32 {
    whole::to_i32(value).unsigned_abs()
}

fn window_pixels(scale: f32) -> (u32, u32) {
    (pixel(WINDOW.width * scale), pixel(WINDOW.height * scale))
}

fn shell(scale: f32) -> (AppShell<PixelsRenderer>, Shown, (u32, u32)) {
    let shown = Rc::new(Cell::new(None));
    let in_ui = Rc::clone(&shown);
    let pixels = window_pixels(scale);
    let mut shell = AppShell::new_with_size_and_density(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        move || TurningScene(Rc::clone(&in_ui)),
        pixels,
        (WINDOW.width, WINDOW.height),
        scale,
    );
    shell.update();
    let shown = shown.get().expect("the scene composed");
    (shell, shown, pixels)
}

fn drawn(shell: &mut AppShell<PixelsRenderer>, scale: f32) -> Vec<u8> {
    let (width, height) = window_pixels(scale);
    let mut frame = vec![0u8; (width * height * 4) as usize];
    shell
        .primary()
        .with_renderer(|renderer| renderer.draw_scaled(&mut frame, width, height, scale));
    frame
}

// The point of the layer that the ray through `at` meets first: `None` where
// it meets no mesh.
fn point_at(surfaces: &[MeshSurface], at: Point) -> Option<Point> {
    let ray = camera().ray(at, WINDOW).expect("a ray");
    surfaces
        .iter()
        .filter_map(|surface| surface.cast(ray, CONTENT))
        .min_by(|a, b| a.distance.total_cmp(&b.distance))
        .map(|hit| hit.point)
}

fn quarter_of(point: Point) -> usize {
    let right = usize::from(point.x > CONTENT.width * 0.5);
    let lower = usize::from(point.y > CONTENT.height * 0.5);
    lower * 2 + right
}

// Whether `point` lies where the picture blends one quarter into the next,
// which a near mesh shows many pixels wide.
fn blends(point: Point) -> bool {
    (point.x - CONTENT.width * 0.5).abs() < 1.0 || (point.y - CONTENT.height * 0.5).abs() < 1.0
}

// Checks the picture where a ray and those around it meet the same quarter,
// and returns how many such points show each.
fn check_against_rays(shell: &mut AppShell<PixelsRenderer>, shown: Shown, scale: f32) -> [u32; 5] {
    let frame = drawn(shell, scale);
    let (step, first) = (shown.step.value(), shown.first_color.value());
    let surfaces = meshes().map(|surface| surface.placed_by(&turn(step)));
    let nothing = [frame[0], frame[1], frame[2]];
    let mut points = [0; 5];
    let (width, height) = window_pixels(1.0);
    for y in (4..height - 4).step_by(6) {
        for x in (4..width - 4).step_by(6) {
            let at = |dx: f32, dy: f32| Point::new(x as f32 + dx, y as f32 + dy);
            let point = point_at(&surfaces, at(0.5 / scale, 0.5 / scale));
            let quarter = point.map(quarter_of);
            const AROUND: f32 = 2.5;
            let clear = [(-AROUND, 0.0), (AROUND, 0.0), (0.0, -AROUND), (0.0, AROUND)]
                .into_iter()
                .all(|(dx, dy)| point_at(&surfaces, at(dx, dy)).map(quarter_of) == quarter);
            if !clear || point.is_some_and(blends) {
                continue;
            }
            let row = pixel(y as f32 * scale) * window_pixels(scale).0;
            let first_byte = (row + pixel(x as f32 * scale)) as usize * 4;
            let expected =
                quarter.map_or(nothing, |quarter| COLORS[(first + quarter) % COLORS.len()]);
            assert_eq!(
                frame[first_byte..first_byte + 3],
                expected,
                "step {step}, scale {scale}: at ({x}, {y}) the ray meets {quarter:?}"
            );
            points[quarter.unwrap_or(4)] += 1;
        }
    }
    points
}

#[test]
fn a_layer_on_curved_meshes_shows_where_the_rays_of_the_eye_meet_them() {
    for scale in [1.0, 2.0] {
        let (mut shell, shown, _) = shell(scale);
        for step in [0, 5, 8] {
            shown.step.set(step);
            shown.first_color.set(step as usize);
            shell.update();
            let points = check_against_rays(&mut shell, shown, scale);
            assert!(
                step == NEAR || points.iter().all(|&seen| seen > 5),
                "step {step}: every quarter and the space around show: {points:?}"
            );
        }
    }
}

#[test]
fn turning_meshes_and_a_changed_picture_redraw_all_they_change() {
    for scale in [1.0, 2.0] {
        let (mut shell, shown, pixels) = shell(scale);
        KeptFrames::new(pixels, scale).check(&mut shell, (12, 1), |step| {
            if step % 4 == 3 {
                shown.first_color.set(step as usize);
            } else {
                shown.step.set(step);
            }
        });
    }
}

// `frame`'s textures over `nothing`, as a compositor blends them.
fn composed(sprites: &SpriteFrame, nothing: [u8; 4], (width, height): (usize, usize)) -> Vec<u8> {
    let mut pixels = nothing.repeat(width * height);
    for sprite in sprites.sprites().as_chunks::<SPRITE_FLOATS>().0 {
        if pixel(sprite[field::KIND]) != SpriteKind::Texture as u32 {
            continue;
        }
        let id = pixel(sprite[field::KIND + 1]);
        let upload = sprites
            .uploads()
            .iter()
            .find(|upload| upload.id == id)
            .expect("the first frame uploads each texture");
        assert!(
            upload.width as usize <= width && upload.height as usize <= height,
            "a texture holds what shows of its mesh"
        );
        let [left, top] = [0, 1].map(|at| pixel(sprite[field::GEOMETRY + at]) as usize);
        for (row, texels) in upload
            .pixels
            .chunks_exact(upload.width as usize * 4)
            .enumerate()
        {
            let start = ((top + row) * width + left) * 4;
            for (under, texel) in pixels[start..start + texels.len()]
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(texels.as_chunks::<4>().0)
            {
                let left_over = 255 - u32::from(texel[3]);
                for (under, over) in under.iter_mut().zip(texel) {
                    let [kept, ..] = ((u32::from(*under) * left_over + 127) / 255).to_le_bytes();
                    *under = over + kept;
                }
            }
        }
    }
    pixels
}

#[test]
fn the_sprites_of_meshes_show_what_the_frame_does() {
    for step in [2, NEAR] {
        let (mut shell, shown, (width, height)) = shell(1.0);
        shown.step.set(step);
        shell.update();
        let frame = drawn(&mut shell, 1.0);
        let mut sprites = SpriteFrame::default();
        shell
            .primary()
            .with_renderer(|renderer| renderer.compose_sprites(&mut sprites, width, height, 1.0));
        let nothing = [frame[0], frame[1], frame[2], frame[3]];
        let shown = composed(&sprites, nothing, (width as usize, height as usize));
        assert_eq!(
            frame
                .iter()
                .zip(&shown)
                .position(|(a, b)| a.abs_diff(*b) > 1),
            None,
            "step {step}: the sprites differ from the frame"
        );
    }
}
