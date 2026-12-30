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
const COLUMNS: u16 = 6;
const CELLS: u16 = 24;
const CELL: u16 = 36;
const SIDE: u16 = 24;
const COLOURS: [[u8; 4]; 3] = [[200, 60, 40, 255], [30, 90, 220, 255], [20, 160, 80, 255]];

fn colour_of(cell: u16) -> [u8; 4] {
    COLOURS[usize::from(cell) % COLOURS.len()]
}

/// The first cells are square, so the rounded ones follow images without a
/// rounded clip.
fn rounded(cell: u16) -> bool {
    cell >= CELLS / 2 && cell.is_multiple_of(2)
}

fn cell_origin(cell: u16) -> [u16; 2] {
    [6 + cell % COLUMNS * CELL, 6 + cell / COLUMNS * CELL]
}

#[composable]
fn Picture([x, y, side]: [u16; 3], rgba: [u8; 4], rounded: bool) {
    let rect = [x, y, side, side].map(f32::from);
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
            Picture([x, y, SIDE], colour_of(cell), rounded(cell));
        }
    });
}

/// Three images, each over the right half of the one before: the first and
/// the last show the same bitmap.
#[composable]
fn StackPage() {
    FramePage(FRAME_WIDTH, FRAME_HEIGHT, PAGE, || {
        for (x, colour) in [(20, COLOURS[0]), (40, COLOURS[1]), (60, COLOURS[0])] {
            Picture([x, 20, 40], colour, false);
        }
    });
}

fn capture(page: fn()) -> Option<(impl Fn(u16, u16) -> [u8; 4], u32)> {
    let (_lock, mut shell) = support::app_shell_for(
        page,
        FRAME_WIDTH,
        FRAME_HEIGHT,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        |_| {},
    )?;
    let (frame, stats) = support::warm_shell_frame(&mut shell, FRAME_WIDTH, FRAME_HEIGHT);
    let pixel = move |x: u16, y: u16| {
        let at = usize::from(y) * FRAME_WIDTH as usize + usize::from(x);
        frame.pixels.as_chunks().0[at]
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
        let middle = pixel(x + SIDE / 2, y + SIDE / 2);
        assert_eq!(middle, colour_of(cell), "the middle of image {cell}");
        let corner = if rounded(cell) {
            [255; 4]
        } else {
            colour_of(cell)
        };
        for x in [x, x + SIDE - 1] {
            for y in [y, y + SIDE - 1] {
                assert_eq!(pixel(x, y), corner, "image {cell} at {x}, {y}");
            }
        }
    }
    // The page, and each texture with a rounded clip and without one.
    assert!(draws <= 1 + 2 * 3, "{CELLS} images took {draws} draws");
}

#[test]
fn images_that_overlap_draw_in_their_order() {
    let Some((pixel, _)) = capture(StackPage) else {
        return;
    };
    assert_eq!(pixel(30, 40), COLOURS[0], "the first image alone");
    assert_eq!(pixel(50, 40), COLOURS[1], "the second over the first");
    assert_eq!(pixel(70, 40), COLOURS[0], "the third over the second");
    assert_eq!(pixel(90, 40), COLOURS[0], "the third image alone");
}
