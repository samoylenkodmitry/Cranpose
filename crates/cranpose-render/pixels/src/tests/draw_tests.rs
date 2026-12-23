use cranpose_render_common::{
    byte_blend::blend_byte_pixel,
    graph::{
        DrawPrimitiveNode, LayerNode, PrimitiveEntry, PrimitiveNode, PrimitivePhase, RenderNode,
    },
    text_fonts::TextFonts,
};
use cranpose_ui::{Brush, text::TextMotion};
use cranpose_ui_graphics::{Color, Size};

use super::*;
use crate::{
    scene::{ImageDraw, ImagePlace, TextDraw},
    text_draws::text_draw,
};

#[test]
fn alpha_masks_render_exactly_as_rgba_images() {
    use cranpose_ui_graphics::{ColorFilter, ImageBitmap, ImageSampling};
    let mask = ImageBitmap::from_alpha8(16, 16, [19, 127, 239], (0..=255).collect()).expect("mask");
    let rgba = ImageBitmap::from_rgba8(16, 16, mask.rgba8_pixels().into_owned()).expect("rgba");
    for sampling in [ImageSampling::Nearest, ImageSampling::Linear] {
        for blend_mode in [BlendMode::SrcOver, BlendMode::DstOut] {
            for color_filter in [
                None,
                Some(ColorFilter::Modulate(Color(0.7, 0.5, 0.3, 0.8))),
                Some(ColorFilter::Tint(Color(0.4, 0.2, 0.9, 0.6))),
            ] {
                let render = |image: &ImageBitmap| {
                    let draw = ImageDraw {
                        rect: Rect {
                            x: 1.25,
                            y: 2.75,
                            width: 28.5,
                            height: 26.25,
                        },
                        snap_anchor: None,
                        image: image.clone(),
                        alpha: 0.7,
                        color_filter: color_filter.clone(),
                        sampling,
                        clip: Some(Rect {
                            x: 3.0,
                            y: 4.0,
                            width: 24.0,
                            height: 24.0,
                        }),
                        blend_mode,
                        src_rect: Some(Rect {
                            x: 14.0,
                            y: 1.0,
                            width: -12.0,
                            height: 13.0,
                        }),
                        place: ImagePlace::Flat,
                    };
                    let mut frame = [41, 71, 101, 255].repeat(32 * 32);
                    let mut target = Target {
                        pixels: frame.as_chunks_mut::<4>().0,
                        left: 0,
                        top: 0,
                        width: 32,
                        height: 32,
                        stride: 32,
                    };
                    draw_image(&mut target, &draw, &RenderDiagnostics::new());
                    frame
                };
                assert_eq!(
                    render(&mask),
                    render(&rgba),
                    "{sampling:?} {blend_mode:?} {color_filter:?}"
                );
            }
        }
    }
}

fn draw_raster_scene_for_test(frame: &mut [u8], width: u32, height: u32, scene: &RasterScene) {
    let diagnostics = RenderDiagnostics::new();
    let text = TextRaster::new(TextFonts::from_fonts_or_default(&[]));
    draw_raster_scene(
        frame,
        width,
        height,
        scene,
        &diagnostics,
        &text,
        ClearBackground::Default,
    );
}

#[test]
fn shape_snap_does_not_move_its_fixed_ancestor_clip() {
    let draw = crate::scene::DrawShape {
        rect: Rect {
            x: 0.0,
            y: 0.0,
            width: 8.0,
            height: 8.0,
        },
        snap_anchor: Some(Point::new(0.4, 0.4)),
        snap_to_pixel_grid: false,
        brush: Brush::solid(Color::WHITE),
        outline: Outline::Fill(None),
        clip: Some(Rect {
            x: 2.0,
            y: 2.0,
            width: 2.0,
            height: 2.0,
        }),
        blend_mode: BlendMode::SrcOver,
    };
    let mut frame = vec![0; 8 * 8 * 4];
    let mut target = Target {
        pixels: frame.as_chunks_mut::<4>().0,
        left: 0,
        top: 0,
        width: 8,
        height: 8,
        stride: 8,
    };
    draw_shape(&mut target, &draw, &RenderDiagnostics::new());

    let alpha = |x: usize, y: usize| frame[(y * 8 + x) * 4 + 3];
    assert_eq!(alpha(1, 2), 0, "content snapping moved the clip left");
    assert_eq!(alpha(2, 2), 255, "the fixed clip must retain its coverage");
}

fn count_non_background_pixels(frame: &[u8], width: u32, height: u32) -> usize {
    count_non_background_pixels_in_band(frame, width, 0, height)
}

fn render_single_text_frame(
    style: cranpose_ui::TextStyle,
    color: Color,
    x: f32,
) -> (u32, u32, Vec<u8>) {
    let mut raster_scene = RasterScene::new();
    raster_scene.push_text(text_draw(
        Rect {
            x,
            y: 16.0,
            width: 320.0,
            height: 90.0,
        },
        "MMMMMMMM",
        style,
        64.0,
        color,
    ));

    let width = 360;
    let height = 140;
    let mut frame = vec![0u8; (width * height * 4) as usize];
    draw_raster_scene_for_test(&mut frame, width, height, &raster_scene);
    (width, height, frame)
}

fn average_ink_rgb(
    frame: &[u8],
    width: u32,
    x_min: u32,
    x_max: u32,
    y_min: u32,
    y_max: u32,
) -> Option<[f32; 3]> {
    let mut sum_r = 0.0f32;
    let mut sum_g = 0.0f32;
    let mut sum_b = 0.0f32;
    let mut count = 0usize;

    for y in y_min..y_max {
        for x in x_min..x_max {
            let idx = ((y * width + x) * 4) as usize;
            let px = &frame[idx..idx + 4];
            if px == [18, 18, 24, 255] {
                continue;
            }
            sum_r += px[0] as f32 / 255.0;
            sum_g += px[1] as f32 / 255.0;
            sum_b += px[2] as f32 / 255.0;
            count += 1;
        }
    }

    if count == 0 {
        return None;
    }
    Some([
        sum_r / count as f32,
        sum_g / count as f32,
        sum_b / count as f32,
    ])
}

fn count_non_background_pixels_in_band(
    frame: &[u8],
    width: u32,
    y_min_inclusive: u32,
    y_max_exclusive: u32,
) -> usize {
    let mut count = 0usize;
    for y in y_min_inclusive..y_max_exclusive {
        for x in 0..width {
            let idx = ((y * width + x) * 4) as usize;
            let px = &frame[idx..idx + 4];
            if px != [18, 18, 24, 255] {
                count += 1;
            }
        }
    }
    count
}

fn ink_y_range(frame: &[u8], width: u32, height: u32) -> Option<(u32, u32)> {
    let mut top = None;
    let mut bottom = 0u32;
    for y in 0..height {
        for x in 0..width {
            let idx = ((y * width + x) * 4) as usize;
            if frame[idx..idx + 4] != [18, 18, 24, 255] {
                top.get_or_insert(y);
                bottom = y + 1;
                break;
            }
        }
    }
    top.map(|t| (t, bottom))
}

#[test]
fn blend_mode_support_matrix_is_explicit() {
    assert!(is_blend_mode_supported(BlendMode::SrcOver));
    assert!(is_blend_mode_supported(BlendMode::Src));
    assert!(is_blend_mode_supported(BlendMode::DstOut));
    assert!(!is_blend_mode_supported(BlendMode::Clear));
    assert!(!is_blend_mode_supported(BlendMode::Multiply));
}

#[test]
fn unsupported_blend_mode_falls_back_without_abort() {
    let diagnostics = RenderDiagnostics::new();
    let src = [1.0, 0.0, 0.0, 0.5];
    let mut unsupported = [0, 0, 255, 255];
    let mut src_over = unsupported;

    blend_pixel(
        &mut unsupported,
        src,
        1.0,
        BlendMode::Multiply,
        &diagnostics,
    );
    blend_pixel(&mut src_over, src, 1.0, BlendMode::SrcOver, &diagnostics);

    assert_eq!(unsupported, src_over);
}

#[test]
fn multiline_text_renders_second_line_pixels() {
    let mut raster_scene = RasterScene::new();
    raster_scene.push_text(text_draw(
        Rect {
            x: 8.0,
            y: 8.0,
            width: 180.0,
            height: 80.0,
        },
        "Dynamic\nModifiers",
        cranpose_ui::TextStyle::default(),
        14.0,
        Color::WHITE,
    ));

    let width = 220;
    let height = 100;
    let mut frame = vec![0u8; (width * height * 4) as usize];
    draw_raster_scene_for_test(&mut frame, width, height, &raster_scene);

    let (ink_top, ink_bottom) =
        ink_y_range(&frame, width, height).expect("expected ink pixels in rendered text");
    let ink_height = ink_bottom - ink_top;
    assert!(
        ink_height >= 20,
        "expected two lines of ink, ink spans only {ink_height}px (y={ink_top}..{ink_bottom})"
    );
    let mid_y = ink_top + ink_height / 2;
    let first_line_ink = count_non_background_pixels_in_band(&frame, width, ink_top, mid_y);
    let second_line_ink = count_non_background_pixels_in_band(&frame, width, mid_y, ink_bottom);
    assert!(
        first_line_ink > 20,
        "expected first line to render, got {first_line_ink}"
    );
    assert!(
        second_line_ink > 20,
        "expected second line ink, got {second_line_ink}"
    );
}

#[test]
fn draw_scene_renders_graph_backed_scene_without_flat_primitives() {
    let mut scene = Scene::new();
    scene.describe(&LayerNode {
        size: Size::new(16.0, 16.0),
        children: vec![RenderNode::Primitive(PrimitiveEntry {
            phase: PrimitivePhase::BeforeChildren,
            node: PrimitiveNode::Draw(Box::new(DrawPrimitiveNode {
                primitive: cranpose_ui_graphics::DrawPrimitive::Rect {
                    rect: Rect {
                        x: 2.0,
                        y: 3.0,
                        width: 6.0,
                        height: 5.0,
                    },
                    brush: Brush::solid(Color::WHITE),
                    stroke: None,
                },
                clip: None,
            })),
        })],
        ..Default::default()
    });

    let width = 20;
    let height = 20;
    let mut frame = vec![0u8; (width * height * 4) as usize];
    draw_scene(&mut frame, width, height, &scene);

    assert!(
        count_non_background_pixels(&frame, width, height) > 0,
        "graph-backed scenes should render even when flat primitive arrays are empty"
    );
}

#[test]
fn text_clip_bounds_prevent_drawing_outside_scroll_window() {
    let mut raster_scene = RasterScene::new();
    raster_scene.push_text(TextDraw {
        clip: Some(Rect {
            x: 0.0,
            y: 0.0,
            width: 220.0,
            height: 20.0,
        }),
        ..text_draw(
            Rect {
                x: 8.0,
                y: 40.0,
                width: 180.0,
                height: 24.0,
            },
            "Clipped Text",
            cranpose_ui::TextStyle::default(),
            14.0,
            Color::WHITE,
        )
    });

    let width = 220;
    let height = 100;
    let mut frame = vec![0u8; (width * height * 4) as usize];
    draw_raster_scene_for_test(&mut frame, width, height, &raster_scene);

    let total_ink = count_non_background_pixels_in_band(&frame, width, 0, height);
    assert_eq!(
        total_ink, 0,
        "text should be fully clipped but rendered {total_ink} ink pixels"
    );
}

#[test]
fn gradient_brush_contract_requires_visible_color_transition() {
    let style = cranpose_ui::TextStyle {
        span_style: cranpose_ui::SpanStyle {
            brush: Some(Brush::linear_gradient_range(
                vec![Color(1.0, 0.0, 0.0, 1.0), Color(0.0, 0.0, 1.0, 1.0)],
                Point::new(0.0, 0.0),
                Point::new(320.0, 0.0),
            )),
            ..Default::default()
        },
        ..Default::default()
    };

    let (width, _height, frame) = render_single_text_frame(style, Color::WHITE, 12.0);
    let left = average_ink_rgb(&frame, width, 20, 150, 20, 120).expect("left ink");
    let right = average_ink_rgb(&frame, width, 200, 340, 20, 120).expect("right ink");

    assert!(
        left[0] > left[2] * 1.15,
        "left side should be red-dominant for horizontal gradient, got {left:?}"
    );
    assert!(
        right[2] > right[0] * 1.15,
        "right side should be blue-dominant for horizontal gradient, got {right:?}"
    );
}

#[test]
fn draw_style_stroke_contract_changes_raster_output() {
    let fill_style = cranpose_ui::TextStyle::default();
    let stroke_style = cranpose_ui::TextStyle {
        span_style: cranpose_ui::SpanStyle {
            draw_style: Some(cranpose_ui::text::TextDrawStyle::Stroke { width: 6.0 }),
            ..Default::default()
        },
        ..Default::default()
    };

    let (width, height, fill_frame) = render_single_text_frame(fill_style, Color::WHITE, 12.0);
    let (_, _, stroke_frame) = render_single_text_frame(stroke_style, Color::WHITE, 12.0);
    let fill_ink = count_non_background_pixels(&fill_frame, width, height);
    let stroke_ink = count_non_background_pixels(&stroke_frame, width, height);

    assert_ne!(
        fill_frame, stroke_frame,
        "Fill and Stroke text must not rasterize identically"
    );
    assert!(
        fill_ink.abs_diff(stroke_ink) > 250,
        "Fill/Stroke ink coverage should differ; fill={fill_ink}, stroke={stroke_ink}"
    );
}

#[test]
fn shadow_blur_radius_contract_changes_raster_output() {
    let base_shadow = cranpose_ui::text::Shadow {
        color: Color(0.0, 0.0, 0.0, 0.85),
        offset: Point::new(6.0, 4.0),
        blur_radius: 0.0,
    };
    let zero_blur_style = cranpose_ui::TextStyle {
        span_style: cranpose_ui::SpanStyle {
            shadow: Some(base_shadow),
            ..Default::default()
        },
        ..Default::default()
    };
    let blurred_style = cranpose_ui::TextStyle {
        span_style: cranpose_ui::SpanStyle {
            shadow: Some(cranpose_ui::text::Shadow {
                blur_radius: 10.0,
                ..base_shadow
            }),
            ..Default::default()
        },
        ..Default::default()
    };

    let (_, _, zero_frame) = render_single_text_frame(zero_blur_style, Color::WHITE, 12.0);
    let (_, _, blur_frame) = render_single_text_frame(blurred_style, Color::WHITE, 12.0);

    assert_ne!(
        zero_frame, blur_frame,
        "Changing shadow blur radius must change rendered output"
    );
}

#[test]
fn text_motion_contract_changes_raster_output() {
    let static_style = cranpose_ui::TextStyle {
        paragraph_style: cranpose_ui::ParagraphStyle {
            text_motion: Some(TextMotion::Static),
            ..Default::default()
        },
        ..Default::default()
    };
    let animated_style = cranpose_ui::TextStyle {
        paragraph_style: cranpose_ui::ParagraphStyle {
            text_motion: Some(TextMotion::Animated),
            ..Default::default()
        },
        ..Default::default()
    };

    let (_, _, static_frame) = render_single_text_frame(static_style, Color::WHITE, 12.35);
    let (_, _, animated_frame) = render_single_text_frame(animated_style, Color::WHITE, 12.35);

    assert_ne!(
        static_frame, animated_frame,
        "TextMotion::Static and TextMotion::Animated should not rasterize identically"
    );
}

const CANVAS: u32 = 64;

fn blank_frame() -> Vec<u8> {
    vec![0u8; (CANVAS * CANVAS * 4) as usize]
}

fn is_background(frame: &[u8], x: u32, y: u32) -> bool {
    let idx = ((y * CANVAS + x) * 4) as usize;
    frame[idx..idx + 4] == [18, 18, 24, 255]
}

fn is_inked(frame: &[u8], x: u32, y: u32) -> bool {
    !is_background(frame, x, y)
}

fn render_shape(shape: crate::scene::DrawShape) -> Vec<u8> {
    let mut scene = RasterScene::new();
    scene.push_draw_shape(shape);
    let mut frame = blank_frame();
    draw_raster_scene_for_test(&mut frame, CANVAS, CANVAS, &scene);
    frame
}

fn shape_template(rect: Rect) -> crate::scene::DrawShape {
    crate::scene::DrawShape {
        rect,
        snap_anchor: None,
        snap_to_pixel_grid: false,
        brush: Brush::solid(Color::WHITE),
        outline: Outline::Fill(None),
        clip: None,
        blend_mode: BlendMode::SrcOver,
    }
}

#[test]
fn stroked_rect_rasterizes_hollow() {
    let mut shape = shape_template(Rect {
        x: 14.0,
        y: 14.0,
        width: 36.0,
        height: 36.0,
    });
    shape.outline = Outline::Stroke(None, cranpose_ui_graphics::Stroke::new(4.0));
    let frame = render_shape(shape);

    assert!(is_inked(&frame, 32, 16), "top edge must be stroked");
    assert!(is_inked(&frame, 16, 32), "left edge must be stroked");
    assert!(is_inked(&frame, 48, 32), "right edge must be stroked");
    assert!(is_inked(&frame, 32, 48), "bottom edge must be stroked");
    assert!(
        is_background(&frame, 32, 32),
        "the interior of a stroked rect must stay empty — a silent fallback \
         to a filled rect would fill it"
    );
    assert!(is_background(&frame, 32, 8), "outside must stay empty");
}

#[test]
fn stroked_rect_differs_from_the_filled_rect_of_the_same_bounds() {
    let rect = Rect {
        x: 14.0,
        y: 14.0,
        width: 36.0,
        height: 36.0,
    };
    let filled = render_shape(shape_template(rect));
    let mut stroked_shape = shape_template(rect);
    stroked_shape.outline = Outline::Stroke(None, cranpose_ui_graphics::Stroke::new(4.0));
    let stroked = render_shape(stroked_shape);
    assert_ne!(filled, stroked);
}

#[test]
fn arc_band_rasterizes_between_the_two_radii() {
    let mut shape = shape_template(Rect {
        x: 16.0,
        y: 16.0,
        width: 32.0,
        height: 32.0,
    });
    shape.outline = Outline::Arc(ArcGeometry::new(
        Point::new(32.0, 32.0),
        10.0,
        16.0,
        0.0,
        cranpose_ui_graphics::TAU,
        cranpose_ui_graphics::StrokeCap::Butt,
    ));
    let frame = render_shape(shape);

    assert!(is_background(&frame, 32, 32), "the hole must stay empty");
    assert!(is_inked(&frame, 45, 32), "+X band");
    assert!(is_inked(&frame, 19, 32), "-X band");
    assert!(is_inked(&frame, 32, 45), "+Y band");
    assert!(
        is_inked(&frame, 32, 19),
        "-Y band — a seam here would mean the full-turn wrap is mishandled"
    );
}

#[test]
fn annular_sector_has_flat_radial_edges_and_respects_the_sweep() {
    let mut shape = shape_template(Rect {
        x: 32.0,
        y: 32.0,
        width: 16.0,
        height: 16.0,
    });
    shape.outline = Outline::Arc(ArcGeometry::new(
        Point::new(32.0, 32.0),
        8.0,
        16.0,
        0.0,
        std::f32::consts::FRAC_PI_2,
        cranpose_ui_graphics::StrokeCap::Butt,
    ));
    let frame = render_shape(shape);

    assert!(is_inked(&frame, 44, 33), "inside the sector near 0 degrees");
    assert!(
        is_inked(&frame, 33, 44),
        "inside the sector near 90 degrees"
    );
    assert!(
        is_background(&frame, 44, 30),
        "past the flat radial start edge must be empty"
    );
    assert!(
        is_background(&frame, 30, 44),
        "past the flat radial end edge must be empty"
    );
    assert!(is_background(&frame, 35, 35), "inner hole");
    assert!(is_background(&frame, 52, 33), "beyond the outer radius");
}

#[test]
fn arc_and_stroke_rasterization_never_writes_nan_or_panics() {
    for arc in [
        ArcGeometry::new(
            Point::new(32.0, 32.0),
            10.0,
            10.0,
            0.0,
            1.0,
            cranpose_ui_graphics::StrokeCap::Butt,
        ),
        ArcGeometry::new(
            Point::new(32.0, 32.0),
            0.0,
            0.0,
            0.0,
            0.0,
            cranpose_ui_graphics::StrokeCap::Round,
        ),
    ] {
        let mut shape = shape_template(Rect {
            x: 0.0,
            y: 0.0,
            width: 64.0,
            height: 64.0,
        });
        shape.outline = Outline::Arc(arc);
        let frame = render_shape(shape);
        assert!(
            (0..CANVAS).all(|y| (0..CANVAS).all(|x| is_background(&frame, x, y))),
            "a degenerate arc must draw nothing"
        );
    }

    let mut zero_width = shape_template(Rect {
        x: 8.0,
        y: 8.0,
        width: 32.0,
        height: 32.0,
    });
    zero_width.outline = Outline::Stroke(None, cranpose_ui_graphics::Stroke::new(0.0));
    let frame = render_shape(zero_width);
    assert!(
        (0..CANVAS).all(|y| (0..CANVAS).all(|x| is_background(&frame, x, y))),
        "a zero-width stroke must draw nothing"
    );
}

// Slanted, level, upright, nearly level, steep and very short segments, so
// that a row the rasterizer cuts short misses a pixel the line covers.
#[test]
fn a_line_covers_each_pixel_as_its_geometry_says() {
    use cranpose_ui_graphics::{LineGeometry, Stroke, StrokeCap, StrokeJoin};
    let segments = [
        ((12.0, 44.0), (48.5, 18.25)),
        ((10.0, 30.5), (54.0, 30.5)),
        ((30.25, 8.0), (30.25, 56.0)),
        ((8.0, 20.0), (56.0, 21.3)),
        ((20.0, 6.0), (23.0, 58.0)),
        ((30.0, 30.0), (31.0, 30.5)),
    ];
    for ((start, end), width) in segments
        .into_iter()
        .flat_map(|segment| [(segment, 5.0), (segment, 1.0)])
    {
        for cap in [StrokeCap::Butt, StrokeCap::Round, StrokeCap::Square] {
            let line = LineGeometry::new(
                Point::new(start.0, start.1),
                Point::new(end.0, end.1),
                Stroke {
                    width,
                    cap,
                    join: StrokeJoin::Miter,
                },
            );
            let mut shape = shape_template(line.bounds());
            shape.outline = Outline::Line(line);
            let frame = render_shape(shape);
            for y in 0..CANVAS {
                for x in 0..CANVAS {
                    let coverage = line.coverage(Point::new(x as f32 + 0.5, y as f32 + 0.5));
                    let expected = 18.0 + (255.0 - 18.0) * coverage;
                    let actual = f32::from(frame[((y * CANVAS + x) * 4) as usize]);
                    assert!(
                        (actual - expected).abs() <= 2.0,
                        "{start:?} to {end:?}, width {width}, cap {cap:?}: pixel ({x}, {y}) \
                         is {actual}, its coverage says {expected}"
                    );
                }
            }
        }
    }
}

/// Asserts every pixel of a white shape drawn over the clear colour has the
/// grey its coverage gives it. A pixel the rasterizer skips but the shape
/// covers stays the clear colour and fails here.
fn assert_frame_matches_coverage(
    label: &str,
    frame: &[u8],
    tolerance: f32,
    coverage: impl Fn(Point) -> f32,
) {
    for y in 0..CANVAS {
        for x in 0..CANVAS {
            let expected =
                18.0 + (255.0 - 18.0) * coverage(Point::new(x as f32 + 0.5, y as f32 + 0.5));
            let actual = f32::from(frame[((y * CANVAS + x) * 4) as usize]);
            assert!(
                (actual - expected).abs() <= tolerance,
                "{label}: pixel ({x}, {y}) is {actual}, its coverage says {expected}"
            );
        }
    }
}

#[test]
fn arcs_cover_each_pixel_as_their_geometry_says() {
    use std::f32::consts::{FRAC_PI_2, PI};

    use cranpose_ui_graphics::{ArcGeometry, StrokeCap, TAU};
    let center = Point::new(31.3, 32.7);
    for (inner, outer) in [(0.0, 9.0), (10.0, 11.0), (19.25, 21.75), (24.0, 30.0)] {
        for (start, sweep) in [
            (0.0, TAU),
            (0.2, 0.5),
            (-0.4, FRAC_PI_2),
            (PI - 0.3, 0.6),
            (1.0, 4.5),
        ] {
            for cap in [StrokeCap::Butt, StrokeCap::Round, StrokeCap::Square] {
                let arc = ArcGeometry::new(center, inner, outer, start, sweep, cap);
                // The recorder keeps the disc around the whole circle as the
                // arc's rect.
                let mut shape = shape_template(Rect {
                    x: center.x - outer,
                    y: center.y - outer,
                    width: outer * 2.0,
                    height: outer * 2.0,
                });
                shape.outline = Outline::Arc(arc);
                let frame = render_shape(shape);
                assert_frame_matches_coverage(
                    &format!("arc {inner}..{outer} from {start} by {sweep} {cap:?}"),
                    &frame,
                    1.0,
                    |point| shape_sdf::arc_coverage(point, &arc),
                );
            }
        }
    }
}

#[test]
fn stroked_rounded_rects_cover_each_pixel_as_their_geometry_says() {
    use cranpose_ui_graphics::{RoundedCornerShape, Stroke, StrokeCap};
    // A rect off the pixel grid, and two whose middles lie on a pixel's edge
    // and on a pixel's centre, which pixels right of the middle copy from
    // their twins left of it.
    let rects = [
        Rect {
            x: 6.4,
            y: 9.8,
            width: 50.5,
            height: 41.25,
        },
        Rect {
            x: 6.0,
            y: 9.0,
            width: 50.0,
            height: 41.0,
        },
        Rect {
            x: 6.5,
            y: 9.5,
            width: 50.0,
            height: 50.0,
        },
    ];
    for rect in rects {
        for shape_radii in [
            None,
            Some(RoundedCornerShape::uniform(0.3)),
            Some(RoundedCornerShape::uniform(6.0)),
            Some(RoundedCornerShape::new(2.0, 11.0, 0.0, 17.5)),
            Some(RoundedCornerShape::uniform(100.0)),
        ] {
            for half_width in [0.5, 1.5, 4.25] {
                for join in [StrokeJoin::Miter, StrokeJoin::Round, StrokeJoin::Bevel] {
                    let stroke = Stroke {
                        width: half_width * 2.0,
                        cap: StrokeCap::Butt,
                        join,
                    };
                    let mut shape = shape_template(rect);
                    shape.outline = Outline::Stroke(shape_radii, stroke);
                    let frame = render_shape(shape);
                    let radii = shape_radii.map(|corners| {
                        corners.resolve(
                            (rect.width - half_width * 2.0).max(0.0),
                            (rect.height - half_width * 2.0).max(0.0),
                        )
                    });
                    assert_frame_matches_coverage(
                        &format!(
                            "stroke {rect:?} {shape_radii:?} half width {half_width} {join:?}"
                        ),
                        &frame,
                        1.0,
                        |point| {
                            shape_sdf::stroked_rect_coverage(point, rect, radii, half_width, join)
                        },
                    );
                }
            }
        }
    }
}

// The greys an edge can differ by from its exact place: a fill puts its edges
// on steps of 1/256 pixel.
const SETTLED_EDGE: f32 = 2.0;

// How much of the pixel centred at `point` a rounded fill covers: the arc of
// a corner cuts it, and the straight sides take it whole or leave it.
fn rounded_fill_coverage(point: Point, rect: Rect, radii: &CornerRadii) -> f32 {
    if !rect.contains(point.x, point.y) {
        return 0.0;
    }
    let (right, bottom) = (rect.x + rect.width, rect.y + rect.height);
    let corners = [
        (radii.top_left, rect.x, 1.0, rect.y, 1.0),
        (radii.top_right, right, -1.0, rect.y, 1.0),
        (radii.bottom_right, right, -1.0, bottom, -1.0),
        (radii.bottom_left, rect.x, 1.0, bottom, -1.0),
    ];
    corners
        .into_iter()
        .map(|(radius, x, to_right, y, down)| {
            // How far past the arc's centre the point lies towards the corner.
            let across = radius - (point.x - x) * to_right;
            let along = radius - (point.y - y) * down;
            if across < 0.0 || along < 0.0 {
                return 1.0;
            }
            shape_sdf::coverage_for_distance(across.hypot(along) - radius)
        })
        .fold(1.0, f32::min)
}

#[test]
fn filled_rounded_rects_cover_each_pixel_as_their_geometry_says() {
    use cranpose_ui_graphics::RoundedCornerShape;
    let rects = [
        Rect {
            x: 6.4,
            y: 9.8,
            width: 50.5,
            height: 41.25,
        },
        // As tall as its two corners, so every row lies in a corner's band.
        Rect {
            x: 3.0,
            y: 20.0,
            width: 57.5,
            height: 16.0,
        },
        // Narrower than its corners: on its top row, the first pixel clear
        // of the left corner lies outside the right one.
        Rect {
            x: 30.0,
            y: 5.49,
            width: 2.6,
            height: 12.0,
        },
        Rect {
            x: 40.6,
            y: 44.1,
            width: 3.1,
            height: 3.1,
        },
    ];
    for rect in rects {
        for shape_radii in [
            RoundedCornerShape::uniform(0.3),
            RoundedCornerShape::uniform(6.0),
            RoundedCornerShape::uniform(8.0),
            RoundedCornerShape::new(2.0, 11.0, 0.0, 17.5),
            RoundedCornerShape::new(0.0, 0.0, 9.0, 0.0),
            RoundedCornerShape::uniform(100.0),
        ] {
            let mut shape = shape_template(rect);
            shape.outline = Outline::Fill(Some(shape_radii));
            let frame = render_shape(shape);
            let radii = shape_radii.resolve(rect.width, rect.height);
            assert_frame_matches_coverage(
                &format!("fill {rect:?} {shape_radii:?}"),
                &frame,
                SETTLED_EDGE,
                |point| rounded_fill_coverage(point, rect, &radii),
            );
        }
    }
}

#[test]
fn byte_pixels_blend_to_the_bytes_float_blending_gives() {
    let diagnostics = RenderDiagnostics::new();
    for alpha in 0..=255u8 {
        for source in 0..=255u8 {
            for under in (0..=255u8).step_by(17) {
                let src = [source, 255 - source, source / 2, alpha];
                let dst = [under, 255 - under, under / 3, under];
                let mut by_bytes = dst;
                blend_byte_pixel(&mut by_bytes, src);
                let mut by_floats = dst;
                if alpha > 0 {
                    blend_pixel(
                        &mut by_floats,
                        src.map(|channel| UNIT[usize::from(channel)]),
                        1.0,
                        BlendMode::SrcOver,
                        &diagnostics,
                    );
                }
                assert_eq!(by_bytes, by_floats, "{src:?} over {dst:?}");
            }
        }
    }
}
