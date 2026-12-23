// `BlendMode.Src` replaces what lies below. The colour of a translucent source
// counts by its alpha, as in Compose and in the wgpu renderer.

use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_render_pixels::{Picture, PixelRect, PixelsRenderer};
use cranpose_ui::{Box, BoxSpec, Modifier};
use cranpose_ui_graphics::{
    BlendMode, Brush, Color, CornerRadii, DrawScope, ImageBitmap, LayerShape, Point, Rect, Size,
    Stroke,
};

const SIDE: u32 = 32;
const HALF_RED: Color = Color(1.0, 0.0, 0.0, 0.5);

const MIDDLE: Rect = Rect {
    x: 8.0,
    y: 8.0,
    width: 16.0,
    height: 16.0,
};

// The pixels of a blue page after `draw`.
fn over_blue(draw: impl Fn(&mut dyn DrawScope) + Clone + 'static) -> Vec<[u8; 4]> {
    over_blue_box(move || {
        let draw = draw.clone();
        Modifier::empty()
            .fill_max_size()
            .draw_behind(move |scope| draw(scope))
    })
}

// The pixels of a blue page that holds a box of `modifier`.
fn over_blue_box(modifier: impl Fn() -> Modifier + Clone + 'static) -> Vec<[u8; 4]> {
    let mut shell = AppShell::new_with_size_and_density(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        move || {
            let modifier = modifier.clone();
            Box(
                Modifier::empty()
                    .fill_max_size()
                    .background(Color(0.0, 0.0, 1.0, 1.0)),
                BoxSpec::default(),
                move || {
                    Box(modifier(), BoxSpec::default(), || {});
                },
            );
        },
        (SIDE, SIDE),
        (SIDE as f32, SIDE as f32),
        1.0,
    );
    shell.update();
    let page = PixelRect {
        x: 0,
        y: 0,
        width: SIDE,
        height: SIDE,
    };
    let mut rgba = vec![0; (SIDE * SIDE * 4) as usize];
    shell.primary().with_renderer(|renderer| {
        let mut picture = Picture::default();
        renderer.update_picture(&mut picture, SIDE, SIDE, 1.0, &mut Vec::new());
        renderer.draw_picture_area(&picture, page, &mut rgba);
    });
    rgba.as_chunks::<4>().0.to_vec()
}

fn assert_half_red(what: &str, pixels: &[[u8; 4]]) {
    let middle = SIDE as usize / 2;
    let pixel = pixels[middle * SIDE as usize + middle];
    let near = pixel
        .iter()
        .zip([128_u8, 0, 0, 128])
        .all(|(is, wanted)| is.abs_diff(wanted) <= 1);
    assert!(near, "{what} replaces the page by half red: {pixel:?}");
}

#[test]
fn a_translucent_source_replaces_by_its_alpha() {
    assert_half_red(
        "a rect",
        &over_blue(|scope| {
            scope.draw_rect_at_blend(MIDDLE, Brush::solid(HALF_RED), BlendMode::Src);
        }),
    );
    assert_half_red(
        "a round rect",
        &over_blue(|scope| {
            scope.draw_round_rect_blend(
                Brush::solid(HALF_RED),
                CornerRadii::uniform(4.0),
                BlendMode::Src,
            );
        }),
    );
    assert_half_red(
        "a gradient",
        &over_blue(|scope| {
            scope.draw_rect_at_blend(
                MIDDLE,
                Brush::horizontal_gradient(vec![HALF_RED, HALF_RED], 0.0, SIDE as f32),
                BlendMode::Src,
            );
        }),
    );
    assert_half_red(
        "an image",
        &over_blue(|scope| {
            scope.draw_image_at_blend(
                MIDDLE,
                ImageBitmap::from_rgba8(1, 1, vec![255, 0, 0, 128]).expect("a texel"),
                1.0,
                None,
                BlendMode::Src,
            );
        }),
    );
}

// A source that covers a part of a pixel replaces that part alone.
#[test]
fn the_edge_of_an_opaque_source_keeps_the_page_beside_it() {
    let ring = |blend_mode| {
        over_blue(move |scope| {
            scope.draw_circle_stroked_blend(
                Brush::solid(Color(1.0, 0.0, 0.0, 1.0)),
                Point::new(16.0, 16.0),
                9.5,
                Stroke::new(4.0),
                blend_mode,
            );
        })
    };
    let replaced = ring(BlendMode::Src);
    assert!(
        replaced
            .iter()
            .any(|&[red, _, blue, _]| red > 0 && blue > 0)
    );
    assert_eq!(replaced, ring(BlendMode::SrcOver));
}

// The rows of a wide shadow cover their pixels evenly, so each of them blends
// as one run.
#[test]
fn a_wide_opaque_shadow_that_replaces_keeps_the_page_beside_it() {
    let shadow = |blend_mode| {
        over_blue_box(move || {
            Modifier::empty()
                .offset(-100.0, -8.0)
                .required_size(Size::new(232.0, 16.0))
                .drop_shadow(LayerShape::Rectangle, move |shadow| {
                    shadow.radius = 12.0;
                    shadow.color = Color(1.0, 0.0, 0.0, 1.0);
                    shadow.blend_mode = blend_mode;
                })
        })
    };
    let replaced = shadow(BlendMode::Src);
    assert!(
        replaced
            .iter()
            .any(|&[red, _, blue, _]| red > 0 && blue > 0),
        "the shadow falls off over the page"
    );
    assert_eq!(replaced, shadow(BlendMode::SrcOver));
}
