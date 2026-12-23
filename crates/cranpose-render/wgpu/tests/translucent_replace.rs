//! `BlendMode.Src` replaces what lies below. The colour of a translucent
//! source counts by its alpha, as in Compose.

use cranpose_ui_graphics::{
    BlendMode, Brush, Color, CornerRadii, DrawPrimitive, ImageBitmap, ImageSampling, Rect,
};

use crate::support;

const SIZE: u32 = 32;
const HALF_RED: Color = Color(1.0, 0.0, 0.0, 0.5);

const fn square(x: f32, y: f32, side: f32) -> Rect {
    Rect {
        x,
        y,
        width: side,
        height: side,
    }
}

// The pixel at the centre of a blue page that `primitive` replaced.
fn replaced(primitive: DrawPrimitive) -> [u8; 4] {
    let mut renderer = support::headless_renderer().expect("GPU required");
    let blend = DrawPrimitive::Blend {
        primitive: Box::new(primitive),
        blend_mode: BlendMode::Src,
    };
    let page = support::page_graph(
        SIZE,
        SIZE,
        vec![
            support::solid_rect(square(0.0, 0.0, SIZE as f32), Color(0.0, 0.0, 1.0, 1.0)),
            support::draw_node(blend, None),
        ],
    );
    let frame = support::capture_graph_settled(&mut renderer, &page, SIZE, SIZE);
    drop(renderer);
    let middle = SIZE as usize / 2;
    let at = (middle * SIZE as usize + middle) * 4;
    frame.pixels[at..at + 4].try_into().expect("a pixel")
}

fn assert_half_red(what: &str, pixel: [u8; 4]) {
    let near = pixel
        .iter()
        .zip([128_u8, 0, 0, 128])
        .all(|(is, wanted)| is.abs_diff(wanted) <= 1);
    assert!(near, "{what} replaces the page by half red: {pixel:?}");
}

#[test]
fn a_translucent_source_replaces_by_its_alpha() {
    let rect = square(8.0, 8.0, 16.0);
    let brush = Brush::solid(HALF_RED);
    assert_half_red(
        "a rect",
        replaced(DrawPrimitive::Rect {
            rect,
            brush: brush.clone(),
            stroke: None,
        }),
    );
    assert_half_red(
        "a round rect",
        replaced(DrawPrimitive::RoundRect {
            rect,
            brush,
            radii: CornerRadii::uniform(4.0),
            stroke: None,
        }),
    );
    assert_half_red(
        "an image",
        replaced(DrawPrimitive::Image {
            rect,
            image: ImageBitmap::from_rgba8(1, 1, vec![255, 0, 0, 128]).expect("a texel"),
            alpha: 1.0,
            color_filter: None,
            sampling: ImageSampling::Nearest,
            src_rect: None,
        }),
    );
}
