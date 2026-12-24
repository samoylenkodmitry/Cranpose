// `BlendMode.Plus` adds a shape's light to what lies below it and stops at
// full light, as in Compose and in the wgpu renderer.

use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_render_pixels::{Picture, PixelRect, PixelsRenderer};
use cranpose_ui::{Box, BoxSpec, Modifier};
use cranpose_ui_graphics::{BlendMode, Brush, Color, CornerRadii, Rect};

const WIDTH: u32 = 96;
const HEIGHT: u32 = 24;
const LIGHT: Color = Color::from_rgba_u8(255, 255, 255, 28);

fn third(index: f32) -> Rect {
    Rect {
        x: index * 32.0,
        y: 0.0,
        width: 32.0,
        height: 24.0,
    }
}

// The page is dark, then light, then half transparent, under a capsule that
// spans all three.
fn pixels() -> Vec<[u8; 4]> {
    let mut shell = AppShell::new_with_size_and_density(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        || {
            Box(
                Modifier::empty()
                    .fill_max_size()
                    .background(Color::from_rgb_u8(32, 100, 140))
                    .draw_behind(|scope| {
                        let light = Brush::solid(Color::from_rgb_u8(200, 240, 255));
                        scope.draw_rect_at(third(1.0), light);
                        let half_blue = Brush::solid(Color::from_rgba_u8(0, 0, 255, 128));
                        scope.draw_rect_at_blend(third(2.0), half_blue, BlendMode::Src);
                    }),
                BoxSpec::default(),
                || {
                    Box(
                        Modifier::empty()
                            .padding(4.0)
                            .fill_max_size()
                            .draw_behind(|scope| {
                                scope.draw_round_rect_blend(
                                    Brush::solid(LIGHT),
                                    CornerRadii::uniform(8.0),
                                    BlendMode::Plus,
                                );
                            }),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
        },
        (WIDTH, HEIGHT),
        (WIDTH as f32, HEIGHT as f32),
        1.0,
    );
    shell.update();
    let page = PixelRect {
        x: 0,
        y: 0,
        width: WIDTH,
        height: HEIGHT,
    };
    let mut rgba = vec![0; (WIDTH * HEIGHT * 4) as usize];
    shell.primary().with_renderer(|renderer| {
        let mut picture = Picture::default();
        renderer.update_picture(&mut picture, WIDTH, HEIGHT, 1.0, &mut Vec::new());
        renderer.draw_picture_area(&picture, page, &mut rgba);
    });
    rgba.as_chunks::<4>().0.to_vec()
}

#[test]
fn a_shape_adds_its_light_and_stops_at_full_light() {
    let pixels = pixels();
    let at = |x: usize, y: usize| pixels[y * WIDTH as usize + x];
    assert_eq!(at(1, 12), [32, 100, 140, 255], "the page beside the shape");
    assert_eq!(at(20, 12), [60, 128, 168, 255], "28 levels over the dark");
    assert_eq!(at(48, 12), [228, 255, 255, 255], "28 levels or full light");
    assert_eq!(at(94, 12), [0, 0, 128, 128], "half a blue beside the shape");
    assert_eq!(at(80, 12), [28, 28, 156, 156], "the opacity grows as well");
}
