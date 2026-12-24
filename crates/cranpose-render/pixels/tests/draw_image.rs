use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_macros::composable;
use cranpose_render_pixels::{Picture, PixelRect, PixelsRenderer, Rgb565Order};
use cranpose_ui::{Box, BoxSpec, Modifier, Size};
use cranpose_ui_graphics::{
    BlendMode, Color, ColorFilter, DrawScope, ImageBitmap, ImageSampling, Rect,
};

const IDENTITY_MATRIX: [f32; 20] = [
    1.0, 0.0, 0.0, 0.0, 0.0, //
    0.0, 1.0, 0.0, 0.0, 0.0, //
    0.0, 0.0, 1.0, 0.0, 0.0, //
    0.0, 0.0, 0.0, 1.0, 0.0,
];

fn build_opaque_pattern(width: u32, height: u32) -> ImageBitmap {
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let idx = ((y * width + x) & 0xFF) as u8;
            pixels.extend_from_slice(&[
                idx,
                idx.wrapping_mul(3).wrapping_add(17),
                idx.wrapping_mul(7).wrapping_add(91),
                255,
            ]);
        }
    }
    ImageBitmap::from_rgba8(width, height, pixels).expect("valid opaque rgba8")
}

fn build_translucent_pattern(width: u32, height: u32) -> ImageBitmap {
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let alpha = match (x + y) % 4 {
                0 => 0,
                1 => 255,
                2 => 128,
                _ => 64,
            };
            pixels.extend_from_slice(&[
                ((x * 13 + y * 5) & 0xFF) as u8,
                ((x * 7 + y * 19) & 0xFF) as u8,
                ((x * 23 + y * 3) & 0xFF) as u8,
                alpha,
            ]);
        }
    }
    ImageBitmap::from_rgba8(width, height, pixels).expect("valid translucent rgba8")
}

fn render_scene(
    width: u32,
    height: u32,
    content: impl FnMut() + 'static,
) -> (Vec<u8>, Vec<u16>, Vec<u16>) {
    let mut shell = AppShell::new_with_size_and_density(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        content,
        (width, height),
        (width as f32, height as f32),
        1.0,
    );
    shell.update();
    let mut picture = Picture::default();
    let mut areas = Vec::new();
    let mut rgba = vec![0u8; (width * height * 4) as usize];
    let mut rgb565_le = vec![0u16; (width * height) as usize];
    let mut rgb565_be = vec![0u16; (width * height) as usize];
    let full = PixelRect {
        x: 0,
        y: 0,
        width,
        height,
    };
    shell.primary().with_renderer(|renderer| {
        renderer.update_picture(&mut picture, width, height, 1.0, &mut areas);
        renderer.draw_picture_area(&picture, full, &mut rgba);
        renderer.draw_picture_area_rgb565(
            &picture,
            full,
            &mut rgb565_le,
            Rgb565Order::LittleEndian,
        );
        renderer.draw_picture_area_rgb565(&picture, full, &mut rgb565_be, Rgb565Order::BigEndian);
    });
    (rgba, rgb565_le, rgb565_be)
}

#[composable]
fn DrawCase(
    image: ImageBitmap,
    rect: Rect,
    src_rect: Option<Rect>,
    sampling: ImageSampling,
    clip: Option<PixelRect>,
    color_filter: Option<ColorFilter>,
) {
    Box(
        Modifier::empty()
            .fill_max_size()
            .background(Color::from_rgb_u8(18, 28, 44)),
        BoxSpec::default(),
        move || {
            let image = image.clone();
            let filter = color_filter.clone();
            let draw = move |scope: &mut dyn DrawScope| match src_rect {
                Some(src) => scope.draw_image_src_sampled(
                    image.clone(),
                    src,
                    rect,
                    1.0,
                    filter.clone(),
                    sampling,
                ),
                None => {
                    scope.draw_image_at_sampled(rect, image.clone(), 1.0, filter.clone(), sampling);
                }
            };
            if let Some(c) = clip {
                Box(
                    Modifier::empty()
                        .offset(c.x as f32, c.y as f32)
                        .size(Size::new(c.width as f32, c.height as f32))
                        .clip_to_bounds(),
                    BoxSpec::default(),
                    move || {
                        Box(
                            Modifier::empty()
                                .offset(-(c.x as f32), -(c.y as f32))
                                .fill_max_size()
                                .draw_behind(draw.clone()),
                            BoxSpec::default(),
                            || {},
                        );
                    },
                );
            } else {
                Box(
                    Modifier::empty().fill_max_size().draw_behind(draw),
                    BoxSpec::default(),
                    || {},
                );
            }
        },
    );
}

struct ImageCase {
    name: &'static str,
    image: ImageBitmap,
    rect: Rect,
    src_rect: Option<Rect>,
    sampling: ImageSampling,
    clip: Option<PixelRect>,
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn aligned_cases() -> Vec<ImageCase> {
    let opaque = build_opaque_pattern(32, 16);
    let translucent = build_translucent_pattern(24, 16);
    vec![
        ImageCase {
            name: "opaque_linear_full",
            image: opaque.clone(),
            rect: rect(8.0, 6.0, 32.0, 16.0),
            src_rect: None,
            sampling: ImageSampling::Linear,
            clip: None,
        },
        ImageCase {
            name: "opaque_nearest_full",
            image: opaque.clone(),
            rect: rect(8.0, 6.0, 32.0, 16.0),
            src_rect: None,
            sampling: ImageSampling::Nearest,
            clip: None,
        },
        ImageCase {
            name: "opaque_clipped_negative_origin",
            image: opaque.clone(),
            rect: rect(-5.0, -3.0, 32.0, 16.0),
            src_rect: None,
            sampling: ImageSampling::Linear,
            clip: None,
        },
        ImageCase {
            name: "opaque_clipped_bottom_right",
            image: opaque.clone(),
            rect: rect(40.0, 24.0, 32.0, 16.0),
            src_rect: None,
            sampling: ImageSampling::Linear,
            clip: None,
        },
        ImageCase {
            name: "opaque_src_subrect_with_clip_box",
            image: opaque,
            rect: rect(10.0, 8.0, 14.0, 9.0),
            src_rect: Some(rect(6.0, 4.0, 14.0, 9.0)),
            sampling: ImageSampling::Linear,
            clip: Some(PixelRect {
                x: 12,
                y: 10,
                width: 10,
                height: 6,
            }),
        },
        ImageCase {
            name: "translucent_linear_full",
            image: translucent.clone(),
            rect: rect(12.0, 7.0, 24.0, 16.0),
            src_rect: None,
            sampling: ImageSampling::Linear,
            clip: None,
        },
        ImageCase {
            name: "translucent_src_subrect_clipped",
            image: translucent,
            rect: rect(4.0, 5.0, 12.0, 10.0),
            src_rect: Some(rect(5.0, 3.0, 12.0, 10.0)),
            sampling: ImageSampling::Nearest,
            clip: Some(PixelRect {
                x: 6,
                y: 7,
                width: 8,
                height: 6,
            }),
        },
    ]
}

#[test]
fn aligned_rgba8_fast_path_matches_general_sampler_across_formats_clips_and_subrects() {
    let identity = Some(ColorFilter::matrix(IDENTITY_MATRIX));
    for case in aligned_cases() {
        let img_fast = case.image.clone();
        let img_ref = case.image;
        let id_ref = identity.clone();
        let (fast_rgba, fast_le, fast_be) = render_scene(56, 36, move || {
            DrawCase(
                img_fast.clone(),
                case.rect,
                case.src_rect,
                case.sampling,
                case.clip,
                None,
            );
        });
        let (ref_rgba, ref_le, ref_be) = render_scene(56, 36, move || {
            DrawCase(
                img_ref.clone(),
                case.rect,
                case.src_rect,
                case.sampling,
                case.clip,
                id_ref.clone(),
            );
        });
        assert_eq!(fast_rgba, ref_rgba, "{}: RGBA8 mismatch", case.name);
        assert_eq!(fast_le, ref_le, "{}: RGB565LE mismatch", case.name);
        assert_eq!(fast_be, ref_be, "{}: RGB565BE mismatch", case.name);
    }
}

fn render_non_default_case(img: ImageBitmap, filter: Option<ColorFilter>) -> Vec<u8> {
    let (rgba, _, _) = render_scene(40, 40, move || {
        let img = img.clone();
        let filter = filter.clone();
        Box(
            Modifier::empty()
                .fill_max_size()
                .background(Color::from_rgb_u8(120, 40, 200))
                .draw_behind(move |scope| {
                    scope.draw_image_at_blend(
                        rect(4.0, 4.0, 16.0, 16.0),
                        img.clone(),
                        1.0,
                        filter.clone(),
                        BlendMode::DstOut,
                    );
                    scope.draw_image_at(
                        rect(20.0, 6.0, 12.0, 12.0),
                        img.clone(),
                        1.0,
                        filter.clone(),
                    );
                }),
            BoxSpec::default(),
            || {},
        );
    });
    rgba
}

#[test]
fn non_default_blend_and_scaled_draws_keep_exact_general_behavior() {
    let img = build_translucent_pattern(16, 16);
    let identity = Some(ColorFilter::matrix(IDENTITY_MATRIX));
    let rgba = render_non_default_case(img.clone(), None);
    let ref_rgba = render_non_default_case(img, identity);
    assert_eq!(rgba, ref_rgba);
}

fn sampled(image: &ImageBitmap, x: f32, y: f32, sampling: ImageSampling) -> [f32; 4] {
    let (last_x, last_y) = (image.width() as f32 - 1.0, image.height() as f32 - 1.0);
    let texel = |x: f32, y: f32| {
        let (x, y) = (x.clamp(0.0, last_x) as usize, y.clamp(0.0, last_y) as usize);
        image
            .rgba8_pixel(y * image.width() as usize + x)
            .map(|channel| f32::from(channel) / 255.0)
    };
    if sampling == ImageSampling::Nearest {
        return texel(x.floor(), y.floor());
    }
    let (x, y) = ((x - 0.5).clamp(0.0, last_x), (y - 0.5).clamp(0.0, last_y));
    let (left, top) = (x.floor(), y.floor());
    let mix = |first: [f32; 4], second: [f32; 4], share: f32| -> [f32; 4] {
        std::array::from_fn(|channel| first[channel] + (second[channel] - first[channel]) * share)
    };
    mix(
        mix(texel(left, top), texel(left + 1.0, top), x - left),
        mix(
            texel(left, top + 1.0),
            texel(left + 1.0, top + 1.0),
            x - left,
        ),
        y - top,
    )
}

fn over(under: [u8; 4], ink: [f32; 4]) -> [u8; 4] {
    let alpha = ink[3];
    if alpha <= 0.0 {
        return under;
    }
    let byte = |unit: f32| (unit.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    let mut out = [0; 4];
    for channel in 0..3 {
        let below = f32::from(under[channel]) / 255.0;
        out[channel] = byte(ink[channel] * alpha + below * (1.0 - alpha));
    }
    out[3] = byte(alpha + f32::from(under[3]) / 255.0 * (1.0 - alpha));
    out
}

#[test]
fn a_scaled_image_shows_each_sample_of_its_source() {
    let opaque = build_opaque_pattern(23, 17);
    let translucent = build_translucent_pattern(23, 17);
    let mask = ImageBitmap::from_alpha8(
        23,
        17,
        [19, 127, 239],
        (0..=u8::MAX).cycle().take(23 * 17).collect(),
    )
    .expect("mask");
    let places = [
        rect(3.0, 2.0, 141.0, 77.0),
        rect(-12.25, -7.5, 170.5, 121.75),
        rect(9.4, 5.6, 11.3, 8.2),
        rect(1.0, 1.0, 23.0, 60.0),
        rect(64.5, 3.25, 23.0, 17.0),
    ];
    let sources = [
        None,
        Some(rect(3.5, 2.25, 14.0, 11.5)),
        Some(rect(20.0, 1.0, -15.0, 13.0)),
    ];
    let (width, height) = (150, 90);
    for image in [opaque, translucent, mask] {
        for place in places {
            for source in sources {
                for sampling in [ImageSampling::Linear, ImageSampling::Nearest] {
                    let drawn = image.clone();
                    let (rgba, _, _) = render_scene(width, height, move || {
                        DrawCase(drawn.clone(), place, source, sampling, None, None);
                    });
                    let read = source.unwrap_or_else(|| rect(0.0, 0.0, 23.0, 17.0));
                    for y in 0..height {
                        for x in 0..width {
                            let covers = |at: u32, start: f32, len: f32| {
                                at as f32 >= start.floor() && (at as f32) < (start + len).ceil()
                            };
                            let part = |at: u32, start: f32, len: f32| {
                                ((at as f32 + 0.5 - start) / len).clamp(0.0, 1.0)
                            };
                            let background = [18, 28, 44, 255];
                            let expected = if covers(x, place.x, place.width)
                                && covers(y, place.y, place.height)
                            {
                                let u = part(x, place.x, place.width);
                                let v = part(y, place.y, place.height);
                                over(
                                    background,
                                    sampled(
                                        &image,
                                        read.x + u * read.width,
                                        read.y + v * read.height,
                                        sampling,
                                    ),
                                )
                            } else {
                                background
                            };
                            let at = ((y * width + x) * 4) as usize;
                            let shown = &rgba[at..at + 4];
                            assert!(
                                shown
                                    .iter()
                                    .zip(expected)
                                    .all(|(shown, expected)| shown.abs_diff(expected) <= 1),
                                "{place:?} {source:?} {sampling:?} at {x},{y}: {shown:?} for {expected:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}
