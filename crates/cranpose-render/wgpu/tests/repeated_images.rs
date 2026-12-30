//! Images that share a texture take one draw wherever no image lies over
//! another: a list that shows one avatar on many cards draws in as many calls
//! as it has different avatars. Each image still shows its own picture under
//! its own rounded clip, and images that overlap keep their order.

use cranpose_ui::{Alignment, ContentScale, Image};
use cranpose_ui_graphics::{GraphicsLayer, ImageBitmap, LayerShape, RoundedCornerShape};
use support::page::*;

use crate::support;

const FRAME_WIDTH: u32 = 240;
const FRAME_HEIGHT: u32 = 160;
const PAGE: Color = Color(1.0, 1.0, 1.0, 1.0);
const COLUMNS: usize = 6;
const CELLS: usize = 24;
const CELL: f32 = 36.0;
const SIDE: f32 = 24.0;
const COLOURS: [[u8; 4]; 3] = [[200, 60, 40, 255], [30, 90, 220, 255], [20, 160, 80, 255]];

fn colour_of(cell: usize) -> [u8; 4] {
    COLOURS[cell % COLOURS.len()]
}

/// The first cells are square, so the rounded ones follow images without a
/// rounded clip.
fn rounded(cell: usize) -> bool {
    cell >= CELLS / 2 && cell.is_multiple_of(2)
}

fn cell_origin(cell: usize) -> [f32; 2] {
    [
        6.0 + (cell % COLUMNS) as f32 * CELL,
        6.0 + (cell / COLUMNS) as f32 * CELL,
    ]
}

#[composable]
fn Picture(rect: [f32; 4], rgba: [u8; 4], rounded: bool) {
    let mut place = rect_modifier(rect);
    if rounded {
        place = place.graphics_layer_value(GraphicsLayer {
            shape: LayerShape::Rounded(RoundedCornerShape::uniform(rect[2] / 2.0)),
            clip: true,
            ..Default::default()
        });
    }
    Image(
        ImageBitmap::from_rgba8(2, 2, rgba.repeat(4)).expect("a solid image"),
        None,
        place,
        Alignment::CENTER,
        ContentScale::FillBounds,
        1.0,
        None,
    );
}

#[composable]
fn GridPage() {
    FramePage(FRAME_WIDTH, FRAME_HEIGHT, PAGE, || {
        for cell in 0..CELLS {
            let [x, y] = cell_origin(cell);
            Picture([x, y, SIDE, SIDE], colour_of(cell), rounded(cell));
        }
    });
}

/// Three images, each over the right half of the one before: the first and
/// the last show the same bitmap.
#[composable]
fn StackPage() {
    FramePage(FRAME_WIDTH, FRAME_HEIGHT, PAGE, || {
        for (at, colour) in [COLOURS[0], COLOURS[1], COLOURS[0]].into_iter().enumerate() {
            Picture([20.0 + 20.0 * at as f32, 20.0, 40.0, 40.0], colour, false);
        }
    });
}

fn capture(page: fn()) -> Option<(impl Fn(f32, f32) -> [u8; 4], u32)> {
    let (_lock, mut shell) = support::app_shell_for(
        page,
        FRAME_WIDTH,
        FRAME_HEIGHT,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        |_| {},
    )?;
    let (frame, stats) = support::warm_shell_frame(&mut shell, FRAME_WIDTH, FRAME_HEIGHT);
    let pixel = move |x: f32, y: f32| {
        let at = ((y as u32 * frame.width + x as u32) * 4) as usize;
        [0, 1, 2, 3].map(|channel| frame.pixels[at + channel])
    };
    Some((pixel, stats.draw_calls))
}

#[test]
fn images_of_one_texture_share_a_draw_and_keep_their_pictures() {
    let Some((pixel, draws)) = capture(GridPage) else {
        return;
    };
    for cell in 0..CELLS {
        let [x, y] = cell_origin(cell);
        let middle = pixel(x + SIDE / 2.0, y + SIDE / 2.0);
        assert_eq!(middle, colour_of(cell), "the middle of image {cell}");
        let corner = if rounded(cell) {
            [255; 4]
        } else {
            colour_of(cell)
        };
        for [right, down] in [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]] {
            let at = [
                x + 1.0 + right * (SIDE - 2.0),
                y + 1.0 + down * (SIDE - 2.0),
            ];
            let at = [at[0].min(x + SIDE - 1.0), at[1].min(y + SIDE - 1.0)];
            assert_eq!(pixel(at[0], at[1]), corner, "image {cell} at {at:?}");
        }
    }
    // The page, and each texture with a rounded clip and without one.
    let most = 1 + 2 * COLOURS.len() as u32;
    assert!(
        draws <= most,
        "{CELLS} images took {draws} draws, not {most}"
    );
}

#[test]
fn images_that_overlap_draw_in_their_order() {
    let Some((pixel, _)) = capture(StackPage) else {
        return;
    };
    assert_eq!(pixel(30.0, 40.0), COLOURS[0], "the first image alone");
    assert_eq!(pixel(50.0, 40.0), COLOURS[1], "the second over the first");
    assert_eq!(pixel(70.0, 40.0), COLOURS[0], "the third over the second");
    assert_eq!(pixel(90.0, 40.0), COLOURS[0], "the third image alone");
}
