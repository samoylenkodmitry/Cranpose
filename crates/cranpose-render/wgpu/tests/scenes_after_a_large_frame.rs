// The scenes a renderer keeps for its next frames give back the room a
// frame of many layers or many blurred shadows took, as smaller frames go
// on and at rest.

use std::{cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_render_common::Renderer;
use cranpose_render_wgpu::WgpuRenderer;
use cranpose_ui::{
    Box, BoxSpec, Brush, Color, Column, ColumnSpec, GraphicsLayer, LayerShape, Modifier,
    RoundedCornerShape, Row, RowSpec, composable,
};

use crate::support;

const WIDTH: u32 = 160;
const HEIGHT: u32 = 120;
// A tile a layer of its own, 40 to a row.
const COLUMNS: usize = 40;
// The tiles of the large frame, each a layer: 30 rows of 40.
const MANY: usize = 1_200;
// The tiles of the frame of a burst of shadows, each casting one.
const SHADOWS: usize = 400;
// Frames of one tile after the large frame before a rest, fewer than the
// frames after which the scenes give back room that frames leave unused.
const FRAMES_BEFORE_REST: usize = 2;
// Frames of one tile after the large frame, past those frames.
const SMALL_FRAMES: usize = 16;
// The shadows a gradient paints, which go on after a burst of plain ones.
const GRADIENTS: usize = 6;
// Frames of the gradient shadows after the burst, past the frames after
// which the scenes give back room.
const GRADIENT_FRAMES: usize = 16;

type Count = Rc<RefCell<Option<MutableState<usize>>>>;

// What makes a tile cost the scenes room.
#[derive(Clone, Copy, PartialEq)]
enum Tile {
    // A layer of its own, turned a degree.
    Turned,
    // A blurred drop shadow, which a recorder of its own records.
    Shadowed,
    // A blurred drop shadow a gradient paints, whose recorder keeps room for
    // the gradient's colours.
    Gradient,
}

// A tile of `kind`, its fill's shade picked by `index`.
#[composable]
fn TileOf(kind: Tile, index: usize) {
    let shade = (index % 7) as f32 / 7.0;
    let fill = Color(shade, 1.0 - shade, 0.5, 1.0);
    let tile = Modifier::empty().size_points(4.0, 4.0);
    if kind != Tile::Turned {
        Box(
            tile.drop_shadow(
                LayerShape::Rounded(RoundedCornerShape::uniform(1.0)),
                move |shadow| {
                    shadow.radius = 2.0;
                    shadow.color = Color(0.0, 0.0, 0.0, 0.5);
                    if kind == Tile::Gradient {
                        shadow.brush = Some(Brush::linear_gradient(vec![
                            Color(0.0, 0.0, 0.0, 0.5),
                            Color(shade, 0.0, 0.0, 0.5),
                        ]));
                    }
                },
            )
            .background(fill),
            BoxSpec::default(),
            || {},
        );
        return;
    }
    Box(
        tile.graphics_layer(|| GraphicsLayer {
            rotation_z: 1.0,
            ..Default::default()
        }),
        BoxSpec::default(),
        move || {
            Box(
                Modifier::empty().size_points(3.0, 3.0).background(fill),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

// `count` tiles of `kind` in rows of `COLUMNS`, `first` of them at first.
#[composable]
fn Tiles(count: Count, first: usize, kind: Tile) {
    let tiles = rememberMutableStateOf(|| first);
    *count.borrow_mut() = Some(tiles);
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        let tiles = tiles.get();
        for row in 0..tiles.div_ceil(COLUMNS) {
            Row(Modifier::empty(), RowSpec::default(), move || {
                for column in 0..COLUMNS.min(tiles - row * COLUMNS) {
                    TileOf(kind, row * COLUMNS + column);
                }
            });
        }
    });
}

// Sets the composed count to `value` and draws a frame.
fn frame(shell: &mut AppShell<WgpuRenderer>, count: &Count, value: usize) {
    let state = (*count.borrow()).expect("the tiles are composed");
    shell.debug_enter_app_context(|| state.set(value));
    shell.update();
    shell
        .renderer()
        .capture_frame(WIDTH, HEIGHT)
        .expect("the frame draws");
}

fn scene_bytes(shell: &mut AppShell<WgpuRenderer>) -> usize {
    shell
        .renderer()
        .debug_cpu_allocation_stats()
        .frame_scenes_bytes
}

// The bytes the kept scenes hold after a frame of `first` tiles of `kind`,
// after `FRAMES_BEFORE_REST` frames of `after` tiles and the renderer's trim
// at rest, and after another frame of `first` tiles and `SMALL_FRAMES`
// frames of `after` tiles; `None` without a renderer.
fn scene_bytes_after(first: usize, kind: Tile, after: usize) -> Option<[usize; 3]> {
    let (_lock, renderer) = match support::headless_renderer_parts() {
        Ok(parts) => parts,
        Err(err) => {
            eprintln!("skipping the scenes after a large frame: {err}");
            return None;
        }
    };
    let count: Count = Rc::new(RefCell::new(None));
    let mut shell = AppShell::new(renderer, location_key(file!(), line!(), column!()), {
        let count = Rc::clone(&count);
        move || Tiles(Rc::clone(&count), first, kind)
    });
    shell.set_viewport(WIDTH as f32, HEIGHT as f32);
    shell.set_buffer_size(WIDTH, HEIGHT);
    frame(&mut shell, &count, first);
    let first_bytes = scene_bytes(&mut shell);
    for _ in 0..FRAMES_BEFORE_REST {
        frame(&mut shell, &count, after);
    }
    shell.renderer().trim();
    let rest = scene_bytes(&mut shell);
    frame(&mut shell, &count, first);
    for _ in 0..SMALL_FRAMES {
        frame(&mut shell, &count, after);
    }
    Some([first_bytes, rest, scene_bytes(&mut shell)])
}

// A frame of many layers takes room in the scenes the renderer keeps for
// its next frames. A few frames of one tile after it hold at rest, and many
// hold while frames go on, about the room of the scenes of a renderer that
// drew one tile only.
#[test]
fn scenes_give_back_the_room_of_a_large_frame() {
    assert_room_given_back(MANY, Tile::Turned, 1);
}

// The same for a frame of many blurred shadows, whose recorders the scenes
// keep for the shadows of later frames.
#[test]
fn scenes_give_back_the_room_of_a_burst_of_shadows() {
    assert_room_given_back(SHADOWS, Tile::Shadowed, 1);
}

// The same once no shadow draws while frames go on: the recorders kept for
// the shadows go.
#[test]
fn scenes_give_back_the_room_of_shadows_once_none_draw() {
    assert_room_given_back(SHADOWS, Tile::Shadowed, 0);
}

// A frame of `many` tiles of `kind` takes room in the scenes the renderer
// keeps for its next frames. A few frames of `after` tiles after it hold at
// rest, and many hold while frames go on, about the room of the scenes of
// a renderer that drew one tile, then `after` tiles.
fn assert_room_given_back(many: usize, kind: Tile, after: usize) {
    let (Some(shown), Some(never)) = (
        scene_bytes_after(many, kind, after),
        scene_bytes_after(1, kind, after),
    ) else {
        return;
    };
    let [large, rest, going] = shown;
    assert!(
        large >= 16 * never[0],
        "the frame of {many} tiles takes room: {large} bytes, a frame of one {}",
        never[0]
    );
    for (when, shown, never) in [("at rest", rest, never[1]), ("going on", going, never[2])] {
        assert!(
            shown * 10 <= never * 11,
            "{when}, the scenes after the frame of {many} tiles hold {shown} bytes, those that \
             drew one tile only {never}"
        );
    }
}

// At step 0 a burst of `SHADOWS` plain shadows and `GRADIENTS` shadows a
// gradient paints; at each later step the gradient shadows only, whose
// shade the step moves.
#[composable]
fn BurstThenGradients(count: Count) {
    let step = rememberMutableStateOf(|| 0);
    *count.borrow_mut() = Some(step);
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        let step = step.get();
        let plain = if step == 0 { SHADOWS } else { 0 };
        let tiles = plain + GRADIENTS;
        for row in 0..tiles.div_ceil(COLUMNS) {
            Row(Modifier::empty(), RowSpec::default(), move || {
                for index in row * COLUMNS..tiles.min((row + 1) * COLUMNS) {
                    let kind = if index < plain {
                        Tile::Shadowed
                    } else {
                        Tile::Gradient
                    };
                    TileOf(kind, index + step);
                }
            });
        }
    });
}

// Gradient shadows that change every frame after a burst of plain shadows
// draw with the recorders they grew: once the scenes give back the burst's
// room, no later frame takes room again.
#[test]
fn gradient_shadows_after_a_burst_keep_their_grown_recorders() {
    let (_lock, renderer) = match support::headless_renderer_parts() {
        Ok(parts) => parts,
        Err(err) => {
            eprintln!("skipping the gradient shadows after a burst: {err}");
            return;
        }
    };
    let count: Count = Rc::new(RefCell::new(None));
    let mut shell = AppShell::new(renderer, location_key(file!(), line!(), column!()), {
        let count = Rc::clone(&count);
        move || BurstThenGradients(Rc::clone(&count))
    });
    shell.set_viewport(WIDTH as f32, HEIGHT as f32);
    shell.set_buffer_size(WIDTH, HEIGHT);
    let bytes: Vec<usize> = (0..=GRADIENT_FRAMES)
        .map(|step| {
            frame(&mut shell, &count, step);
            scene_bytes(&mut shell)
        })
        .collect();
    let fell = bytes
        .iter()
        .position(|&held| held * 4 <= bytes[0])
        .unwrap_or_else(|| panic!("the scenes give back the burst's room: {bytes:?}"));
    for (frame, pair) in bytes.windows(2).enumerate().skip(fell) {
        assert!(
            pair[1] <= pair[0],
            "frame {} after the burst takes room again, {} bytes after {}: {bytes:?}",
            frame + 1,
            pair[1],
            pair[0]
        );
    }
}
