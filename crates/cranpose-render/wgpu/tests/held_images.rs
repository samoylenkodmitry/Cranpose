//! A pass holds src-over images beside the held glyphs while the shapes
//! after them fill one arena chunk: a list of cards draws in a number of
//! calls that grows only by each new image. Images of one texture that
//! cover no other draw together. Held images keep their order against every
//! draw they share a pixel with.

use std::sync::atomic::{AtomicUsize, Ordering};

use cranpose_render_common::graph::{DrawRunNode, PrimitivePhase, ProjectiveTransform, RenderNode};
use cranpose_render_wgpu::{CapturedFrame, RenderStatsSnapshot};
use cranpose_ui::{
    Alignment, ContentScale, Image,
    text::{SpanStyle, TextUnit},
};
use cranpose_ui_graphics::{
    BlendMode, Brush, DrawPrimitive, GraphicsLayer, ImageBitmap, ImageSampling, LayerShape, Rect,
    RoundedCornerShape,
};
use support::page::*;

use crate::{shared_test_support, support};

const FRAME_WIDTH: u32 = 480;
const FRAME_HEIGHT: u32 = 240;
const CARD: [f32; 2] = [96.0, 84.0];
const GAP: f32 = 24.0;
const COLUMNS: usize = 4;
const PAGE: Color = Color(0.86, 0.88, 0.9, 1.0);
const INK: Color = Color(0.1, 0.12, 0.2, 1.0);
const COVER: Color = Color(0.0, 0.0, 1.0, 1.0);
const CHIP: Color = Color(0.85, 0.93, 0.86, 1.0);
const NO_INTERIORS_FIRST: &str = "CRANPOSE_NO_INTERIORS_FIRST";
/// The draws a list of cards takes past those of their images: the page
/// and cards' shapes, their opaque interiors and their glyphs.
const LIST_DRAWS: u32 = 3;

/// How many cards [`CardsPage`] composes.
static CARDS: AtomicUsize = AtomicUsize::new(0);

fn card_origin(index: usize) -> [f32; 2] {
    [
        GAP + (index % COLUMNS) as f32 * (CARD[0] + GAP),
        GAP + (index / COLUMNS) as f32 * (CARD[1] + GAP),
    ]
}

fn label(color: Color, size: f32) -> TextStyle {
    TextStyle::from_span_style(SpanStyle {
        color: Some(color),
        font_size: TextUnit::Sp(size),
        ..Default::default()
    })
}

fn solid_image(rgba: [u8; 4]) -> ImageBitmap {
    ImageBitmap::from_rgba8(2, 2, rgba.repeat(4)).expect("a solid image")
}

#[composable]
fn Avatar(rect: [f32; 4], rgba: [u8; 4]) {
    Image(
        solid_image(rgba),
        None,
        rect_modifier(rect),
        Alignment::CENTER,
        ContentScale::FillBounds,
        1.0,
        None,
    );
}

/// A card as a list shows it: its background, an avatar, a title and a chip.
#[composable]
fn Card(index: usize) {
    let [x, y] = card_origin(index);
    Box(
        rect_modifier([x, y, CARD[0], CARD[1]]).background(Color::WHITE),
        BoxSpec::default(),
        move || {
            Avatar([6.0, 6.0, 14.0, 14.0], [200, 60, 40, 255]);
            Text(
                format!("card {index}"),
                rect_modifier([26.0, 6.0, 64.0, 14.0]),
                label(INK, 10.0),
            );
            Box(
                rect_modifier([6.0, 62.0, 36.0, 16.0]).background(CHIP),
                BoxSpec::default(),
                || {
                    Text("tag", Modifier::empty(), label(INK, 10.0));
                },
            );
        },
    );
}

#[composable]
fn CardsPage() {
    FramePage(FRAME_WIDTH, FRAME_HEIGHT, PAGE, || {
        for index in 0..CARDS.load(Ordering::Relaxed) {
            Card(index);
        }
    });
}

/// An image with a text drawn over its left part and an opaque cover over
/// its right part.
#[composable]
fn CoveredImagePage() {
    FramePage(FRAME_WIDTH, FRAME_HEIGHT, Color::WHITE, || {
        Avatar([10.0, 10.0, 120.0, 60.0], [255, 0, 0, 255]);
        Text(
            "MMM",
            rect_modifier([12.0, 12.0, 60.0, 40.0]),
            label(Color::WHITE, 24.0),
        );
        Box(
            rect_modifier([80.0, 10.0, 50.0, 60.0]).background(COVER),
            BoxSpec::default(),
            || {},
        );
    });
}

thread_local! {
    static AVATAR: ImageBitmap = solid_image([200, 60, 40, 255]);
}

/// Images of one texture: under a text, clear of both texts and over one.
#[composable]
fn ImagesAndTextPage() {
    FramePage(FRAME_WIDTH, FRAME_HEIGHT, Color(0.0, 0.0, 0.3, 1.0), || {
        let image = |rect| {
            Image(
                AVATAR.with(ImageBitmap::clone),
                None,
                rect_modifier(rect),
                Alignment::CENTER,
                ContentScale::FillBounds,
                1.0,
                None,
            );
        };
        let text = |rect| Text("MMM", rect_modifier(rect), label(Color::WHITE, 24.0));
        image([10.0, 10.0, 120.0, 60.0]);
        text([12.0, 12.0, 60.0, 40.0]);
        image([10.0, 100.0, 60.0, 60.0]);
        text([200.0, 12.0, 60.0, 40.0]);
        image([190.0, 5.0, 90.0, 70.0]);
    });
}

/// `page` captured warm with `cards` cards, its opaque interiors laid down
/// first or not.
fn capture(
    page: fn(),
    cards: usize,
    interiors_first: bool,
) -> Option<(CapturedFrame, RenderStatsSnapshot)> {
    let (_lock, mut shell) = support::app_shell_for(
        page,
        FRAME_WIDTH,
        FRAME_HEIGHT,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        |_| {
            CARDS.store(cards, Ordering::Relaxed);
            cranpose_core::debug_toggles::set_debug_toggle(
                NO_INTERIORS_FIRST,
                (!interiors_first).then_some("1"),
            );
        },
    )?;
    let captured = support::warm_shell_frame(&mut shell, FRAME_WIDTH, FRAME_HEIGHT);
    cranpose_core::debug_toggles::set_debug_toggle(NO_INTERIORS_FIRST, None);
    Some(captured)
}

fn pixel(frame: &CapturedFrame, x: u32, y: u32) -> [u8; 4] {
    let at = ((y * frame.width + x) * 4) as usize;
    [
        frame.pixels[at],
        frame.pixels[at + 1],
        frame.pixels[at + 2],
        frame.pixels[at + 3],
    ]
}

#[test]
fn a_list_of_cards_draws_in_the_calls_its_images_need() {
    let Some((first, _)) = capture(CardsPage, 8, true) else {
        return;
    };
    for interiors_first in [true, false] {
        for cards in [2, 8] {
            let (_, stats) = capture(CardsPage, cards, interiors_first).expect("headless WGPU");
            assert_eq!(stats.isolated_layer_renders, 0, "the cards draw in place");
            assert!(
                stats.draw_calls <= LIST_DRAWS + cards as u32,
                "{cards} cards, interiors first {interiors_first}: {} draws",
                stats.draw_calls
            );
        }
    }
    let (without, _) = capture(CardsPage, 8, false).expect("headless WGPU");
    let differing = support::differing_pixels(FRAME_WIDTH, &first.pixels, &without.pixels);
    assert!(
        differing.is_empty(),
        "the pre-pass changed pixels: {}",
        support::describe_differing(&differing)
    );
}

// The images of the pages below: two that a page shows many times.
const SHOWN: [[u8; 4]; 2] = [[200, 60, 40, 255], [30, 120, 220, 160]];

// How the pages below take their images: each once from `shared`, or a copy
// with a texture of its own for each time it shows.
#[derive(Clone)]
struct Shown {
    shared: Option<[ImageBitmap; 2]>,
}

impl Shown {
    fn image(&self, index: usize) -> ImageBitmap {
        self.shared
            .as_ref()
            .map_or_else(|| photo(index), |shared| shared[index % 2].clone())
    }
}

// An image whose texels all differ, so a quad that shows a part of another
// changes pixels.
fn photo(index: usize) -> ImageBitmap {
    let [red, green, blue, alpha] = SHOWN[index % 2];
    let texels =
        (0..64_u8).flat_map(|at| [red - at % 8 * 3, green - at / 8 * 4, blue + at / 2, alpha]);
    ImageBitmap::from_rgba8(8, 8, texels.collect::<Vec<_>>()).expect("a photo")
}

fn image_at(image: ImageBitmap, [x, y, width, height]: [f32; 4]) -> DrawPrimitive {
    DrawPrimitive::Image {
        rect: Rect {
            x,
            y,
            width,
            height,
        },
        image,
        alpha: 1.0,
        color_filter: None,
        sampling: ImageSampling::Linear,
        src_rect: None,
    }
}

fn fill(rect: Rect, color: Color) -> DrawPrimitive {
    DrawPrimitive::Rect {
        rect,
        brush: Brush::solid(color),
        stroke: None,
    }
}

const AREA: Rect = Rect {
    x: 0.0,
    y: 0.0,
    width: FRAME_WIDTH as f32,
    height: FRAME_HEIGHT as f32,
};

fn drawn(primitives: Vec<DrawPrimitive>) -> RenderNode {
    RenderNode::DrawRun(DrawRunNode::new(PrimitivePhase::BeforeChildren, primitives))
}

// `children` in a layer at (`x`, `y`) of `size`, cut to `radius` when it has
// one.
fn placed(
    [x, y]: [f32; 2],
    size: [f32; 2],
    radius: Option<f32>,
    child: DrawPrimitive,
) -> RenderNode {
    RenderNode::Layer(Box::new(shared_test_support::layer_node(
        Rect {
            x: 0.0,
            y: 0.0,
            width: size[0],
            height: size[1],
        },
        ProjectiveTransform::translation(x, y),
        GraphicsLayer {
            clip: radius.is_some(),
            shape: LayerShape::Rounded(RoundedCornerShape::uniform(radius.unwrap_or(0.0))),
            ..GraphicsLayer::default()
        },
        vec![drawn(vec![child])],
    )))
}

// The frame of `page` drawn with shared images and with a copy for each time
// one shows, and the draws of the first.
fn shared_and_copied(
    page: impl Fn(&Shown) -> Vec<RenderNode>,
) -> Option<([CapturedFrame; 2], u32)> {
    let mut renderer = support::headless_renderer().ok()?;
    let mut draws = 0;
    let frames = [Some([photo(0), photo(1)]), None].map(|shared| {
        let shown = Shown { shared };
        let mut children = vec![drawn(vec![fill(AREA, Color::WHITE)])];
        children.extend(page(&shown));
        let graph = support::layer_node(None, AREA.width, AREA.height, children);
        support::capture_graph(&mut renderer, &graph, FRAME_WIDTH, FRAME_HEIGHT);
        let frame = support::capture_graph(&mut renderer, &graph, FRAME_WIDTH, FRAME_HEIGHT);
        if shown.shared.is_some() {
            draws = renderer
                .last_frame_stats()
                .expect("frame statistics")
                .draw_calls;
        }
        frame
    });
    Some((frames, draws))
}

fn assert_same(label: &str, [shared, copied]: &[CapturedFrame; 2]) {
    let differing = support::differing_pixels(FRAME_WIDTH, &shared.pixels, &copied.pixels);
    assert!(
        differing.is_empty(),
        "{label}: images that share a texture draw as their copies do: {}",
        support::describe_differing(&differing)
    );
}

#[test]
fn images_that_cover_no_other_take_a_draw_for_each_texture() {
    for radius in [None, Some(9.0)] {
        let page = |count: usize| {
            move |shown: &Shown| {
                (0..count)
                    .map(|index| {
                        let at = [
                            8.25 + (index % 12) as f32 * 38.5,
                            6.5 + (index / 12) as f32 * 38.0,
                        ];
                        let image = image_at(shown.image(index), [0.0, 0.0, 18.0, 18.0]);
                        placed(at, [18.0, 18.0], radius, image)
                    })
                    .collect()
            }
        };
        let Some((few, few_draws)) = shared_and_copied(page(2)) else {
            return;
        };
        let (many, many_draws) = shared_and_copied(page(60)).expect("headless WGPU");
        assert_eq!(
            few_draws, many_draws,
            "radius {radius:?}: a draw for each of two textures"
        );
        assert_same("two images", &few);
        assert_same("sixty images", &many);
    }
}

#[test]
fn images_that_cover_another_keep_the_order_of_the_page() {
    // Two of one texture with one of another between them, which the last
    // covers in part; then the same on the side with the last clear of it.
    let page = |shown: &Shown| {
        let at = |index: usize, x: f32, y: f32| image_at(shown.image(index), [x, y, 60.0, 60.0]);
        vec![drawn(vec![
            at(0, 10.0, 10.0),
            at(1, 40.0, 30.0),
            at(0, 70.0, 50.0),
            at(1, 200.5, 10.5),
            at(0, 230.5, 30.5),
            at(1, 330.0, 100.0),
            at(0, 100.0, 80.0),
        ])]
    };
    let Some((frames, _)) = shared_and_copied(page) else {
        return;
    };
    assert_same("overlapping images", &frames);
    let [red, blue] = [photo(0), photo(1)].map(|image| image.rgba8_pixel(0));
    assert!(red[0] > red[2] && blue[2] > blue[0], "the two tell apart");
    let [r, _, b, _] = pixel(&frames[0], 85, 70);
    assert!(r > b, "the last image covers the second: {r} {b}");
}

#[test]
fn an_image_cut_by_its_clip_shows_no_more_than_the_clip_lets_through() {
    // Images half out of the layer that clips them, among whole ones of the
    // same texture.
    let page = |shown: &Shown| {
        (0..12)
            .map(|index| {
                let past = if index % 3 == 1 { 12.0 } else { 0.0 };
                let image = image_at(shown.image(index), [past, -past, 30.0, 30.0]);
                let at = [10.0 + index as f32 * 38.0, 40.0 + (index % 4) as f32 * 22.0];
                placed(at, [30.0, 30.0], Some(0.0), image)
            })
            .collect()
    };
    let Some((frames, _)) = shared_and_copied(page) else {
        return;
    };
    assert_same("cut images", &frames);
    assert_eq!(
        pixel(&frames[0], 82, 70),
        [255; 4],
        "right of a clip that cuts its image"
    );
}

#[test]
fn an_image_under_a_text_stays_under_it_beside_others_of_its_texture() {
    for interiors_first in [true, false] {
        let Some((frame, _)) = capture(ImagesAndTextPage, 0, interiors_first) else {
            return;
        };
        let light = |x: std::ops::Range<u32>| {
            x.flat_map(|x| (12..52).map(move |y| (x, y)))
                .filter(|(x, y)| pixel(&frame, *x, *y)[1] > 200)
                .count()
        };
        assert!(light(12..72) > 50, "the text shows over the image below it");
        assert_eq!(
            light(200..260),
            0,
            "the image after the second text hides it"
        );
    }
}

#[test]
fn a_held_image_keeps_its_place_under_a_text_and_a_shape() {
    for interiors_first in [true, false] {
        let Some((frame, _)) = capture(CoveredImagePage, 0, interiors_first) else {
            return;
        };
        assert_eq!(pixel(&frame, 76, 60), [255, 0, 0, 255], "the image shows");
        assert_eq!(
            pixel(&frame, 100, 40),
            [0, 0, 255, 255],
            "interiors first {interiors_first}: the cover hides the image"
        );
        let text = (12..72)
            .flat_map(|x| (12..52).map(move |y| (x, y)))
            .filter(|(x, y)| pixel(&frame, *x, *y)[1] > 200)
            .count();
        assert!(
            text > 50,
            "interiors first {interiors_first}: the text shows over the image, {text} pixels"
        );
    }
}

#[test]
fn an_image_of_another_blend_mode_draws_after_the_held_image_below_it() {
    const SIZE: u32 = 80;
    let image = |x: f32| DrawPrimitive::Image {
        rect: Rect {
            x,
            y: 10.0,
            width: 40.0,
            height: 40.0,
        },
        image: solid_image([255, 0, 0, 255]),
        alpha: 1.0,
        color_filter: None,
        sampling: ImageSampling::Nearest,
        src_rect: None,
    };
    let graph = support::layer_node(
        None,
        SIZE as f32,
        SIZE as f32,
        vec![RenderNode::DrawRun(DrawRunNode::new(
            PrimitivePhase::BeforeChildren,
            vec![
                DrawPrimitive::Rect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: SIZE as f32,
                        height: SIZE as f32,
                    },
                    brush: Brush::solid(Color::WHITE),
                    stroke: None,
                },
                image(10.0),
                DrawPrimitive::Blend {
                    blend_mode: BlendMode::DstOut,
                    primitive: Box::new(image(30.0)),
                },
            ],
        ))],
    );
    for interiors_first in [true, false] {
        let Ok(mut renderer) = support::headless_renderer() else {
            return;
        };
        cranpose_core::debug_toggles::set_debug_toggle(
            NO_INTERIORS_FIRST,
            (!interiors_first).then_some("1"),
        );
        support::capture_graph(&mut renderer, &graph, SIZE, SIZE);
        let frame = support::capture_graph(&mut renderer, &graph, SIZE, SIZE);
        cranpose_core::debug_toggles::set_debug_toggle(NO_INTERIORS_FIRST, None);
        assert_eq!(
            pixel(&frame, 20, 30),
            [255, 0, 0, 255],
            "the src-over image alone"
        );
        assert_eq!(
            pixel(&frame, 40, 30)[3],
            0,
            "the dst-out image cuts the held image under it"
        );
        assert_eq!(pixel(&frame, 60, 30)[3], 0, "and the page under it");
        assert_eq!(pixel(&frame, 75, 30), [255; 4], "the page beside them");
    }
}

#[test]
fn idle_image_texture_evicts_and_reuploads_with_exact_pixels() {
    const SIZE: u32 = 64;
    let img = solid_image([32, 196, 64, 255]);
    let with_image = support::layer_node(
        None,
        SIZE as f32,
        SIZE as f32,
        vec![RenderNode::DrawRun(DrawRunNode::new(
            PrimitivePhase::BeforeChildren,
            vec![
                DrawPrimitive::Rect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: SIZE as f32,
                        height: SIZE as f32,
                    },
                    brush: Brush::solid(Color::WHITE),
                    stroke: None,
                },
                DrawPrimitive::Image {
                    rect: Rect {
                        x: 8.0,
                        y: 8.0,
                        width: 48.0,
                        height: 48.0,
                    },
                    image: img,
                    alpha: 1.0,
                    color_filter: None,
                    sampling: ImageSampling::Nearest,
                    src_rect: None,
                },
            ],
        ))],
    );
    let plain_white = support::layer_node(
        None,
        SIZE as f32,
        SIZE as f32,
        vec![RenderNode::DrawRun(DrawRunNode::new(
            PrimitivePhase::BeforeChildren,
            vec![DrawPrimitive::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: SIZE as f32,
                    height: SIZE as f32,
                },
                brush: Brush::solid(Color::WHITE),
                stroke: None,
            }],
        ))],
    );
    let Ok(mut renderer) = support::headless_renderer() else {
        return;
    };
    let first = support::capture_graph(&mut renderer, &with_image, SIZE, SIZE);
    assert_eq!(pixel(&first, 32, 32), [32, 196, 64, 255]);
    for _ in 0..50 {
        support::capture_graph(&mut renderer, &plain_white, SIZE, SIZE);
    }
    let after = support::capture_graph(&mut renderer, &with_image, SIZE, SIZE);
    assert_eq!(
        first.pixels, after.pixels,
        "image redrawn after idle texture eviction must produce identical pixels"
    );
}
