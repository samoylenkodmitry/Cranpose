// A translucent stroked path paints each pixel it covers once, as Compose
// strokes a path: its joins are no darker than its segments.

use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_render_pixels::PixelsRenderer;
use cranpose_ui::{Box, BoxSpec, Modifier};
use cranpose_ui_graphics::{Brush, Color, DrawStyle, Path, Point, Stroke, StrokeCap, StrokeJoin};

const SIDE: u32 = 120;

thread_local! {
    static STROKE: std::cell::Cell<Stroke> = const { std::cell::Cell::new(Stroke::new(1.0)) };
    static POINTS: std::cell::RefCell<Vec<Point>> = const { std::cell::RefCell::new(Vec::new()) };
}

// The pixel at (`x`, `y`) of a white square on which a half transparent
// blue polyline through `points` is stroked with `stroke`.
fn stroked_path_pixel(points: &[Point], stroke: Stroke, (x, y): (u32, u32)) -> [u8; 4] {
    STROKE.with(|cell| cell.set(stroke));
    POINTS.with(|cell| *cell.borrow_mut() = points.to_vec());
    let mut shell = AppShell::new_with_size(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        || {
            Box(
                Modifier::empty().fill_max_size().draw_behind(|scope| {
                    scope.draw_rect(Brush::solid(Color::WHITE));
                    let mut path = Path::new();
                    POINTS.with(|points| {
                        let points = points.borrow();
                        path.move_to(points[0]);
                        for &point in &points[1..] {
                            path.line_to(point);
                        }
                    });
                    scope.draw_path(
                        &path,
                        Brush::solid(Color(0.0, 0.0, 1.0, 0.5)),
                        DrawStyle::Stroke(STROKE.with(std::cell::Cell::get)),
                    );
                }),
                BoxSpec::default(),
                || {},
            );
        },
        (SIDE, SIDE),
        (SIDE as f32, SIDE as f32),
    );
    shell.update();
    let mut frame = vec![0u8; (SIDE * SIDE * 4) as usize];
    shell
        .primary()
        .with_renderer(|renderer| renderer.draw(&mut frame, SIDE, SIDE));
    let at = ((y * SIDE + x) * 4) as usize;
    [frame[at], frame[at + 1], frame[at + 2], frame[at + 3]]
}

// Strokes a V with its corner at (60, 100) and compares the corner, which
// both of its edges cover, with the middle of the first edge.
fn assert_join_matches_segment(stroke: Stroke) {
    let v = [
        Point::new(20.0, 30.0),
        Point::new(60.0, 100.0),
        Point::new(100.0, 30.0),
    ];
    let segment = stroked_path_pixel(&v, stroke, (40, 65));
    let corner = stroked_path_pixel(&v, stroke, (60, 98));
    assert_eq!(
        corner, segment,
        "the corner was painted again: {corner:?} against {segment:?}"
    );
}

#[test]
fn a_translucent_mitered_path_paints_its_corner_once() {
    assert_join_matches_segment(Stroke::new(12.0));
}

#[test]
fn a_translucent_rounded_path_paints_its_corner_once() {
    assert_join_matches_segment(
        Stroke::new(12.0)
            .with_join(StrokeJoin::Round)
            .with_cap(StrokeCap::Round),
    );
}

#[test]
fn a_translucent_beveled_path_paints_its_corner_once() {
    assert_join_matches_segment(Stroke::new(12.0).with_join(StrokeJoin::Bevel));
}

// A corner whose edges run across and down: a fill of the outline there
// cannot be cut into slices, and the stroke falls back to a coverage mask,
// which paints the corner once as well.
#[test]
fn a_translucent_right_angle_paints_its_corner_once() {
    let pixel = |at| {
        stroked_path_pixel(
            &[
                Point::new(20.0, 20.0),
                Point::new(100.0, 20.0),
                Point::new(100.0, 100.0),
            ],
            Stroke::new(12.0),
            at,
        )
    };
    let segment = pixel((60, 20));
    let corner = pixel((100, 20));
    assert_eq!(
        corner, segment,
        "the corner was painted again: {corner:?} against {segment:?}"
    );
}

fn render_canvas(draw: impl Fn(&mut dyn cranpose_ui_graphics::DrawScope) + 'static) -> Vec<u8> {
    let draw = std::rc::Rc::new(draw);
    let mut shell = AppShell::new_with_size(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        move || {
            let draw = std::rc::Rc::clone(&draw);
            Box(
                Modifier::empty().fill_max_size().draw_behind(move |scope| {
                    scope.draw_rect(Brush::solid(Color::BLACK));
                    draw(scope);
                }),
                BoxSpec::default(),
                || {},
            );
        },
        (SIDE, SIDE),
        (SIDE as f32, SIDE as f32),
    );
    shell.update();
    let mut frame = vec![0u8; (SIDE * SIDE * 4) as usize];
    shell
        .primary()
        .with_renderer(|renderer| renderer.draw(&mut frame, SIDE, SIDE));
    frame
}

fn build_path(points: &[Point], closed: bool) -> Path {
    let mut path = Path::new();
    if let Some((&first, rest)) = points.split_first() {
        path.move_to(first);
        for &point in rest {
            path.line_to(point);
        }
        if closed {
            path.close();
        }
    }
    path
}

// A stroke's geometry must not depend on opacity: rendering the same corner at
// opacity 0.5 and at opacity 1.0 must paint the exact same shape (scaled only
// by alpha), for every join style and for both open and closed contours.
#[test]
fn a_stroked_corner_has_the_same_shape_at_half_and_full_opacity() {
    let v = [
        Point::new(20.0, 24.0),
        Point::new(60.0, 92.0),
        Point::new(100.0, 24.0),
    ];
    for closed in [false, true] {
        for join in [StrokeJoin::Miter, StrokeJoin::Bevel, StrokeJoin::Round] {
            let stroke = Stroke::new(12.0).with_join(join);
            let full = render_canvas(move |scope| {
                let path = build_path(&v, closed);
                scope.draw_path(&path, Brush::solid(Color::WHITE), DrawStyle::Stroke(stroke));
            });
            let half = render_canvas(move |scope| {
                let path = build_path(&v, closed);
                scope.draw_path(
                    &path,
                    Brush::solid(Color(1.0, 1.0, 1.0, 0.5)),
                    DrawStyle::Stroke(stroke),
                );
            });
            let mut inked = 0usize;
            for y in 0..SIDE {
                for x in 0..SIDE {
                    let at = ((y * SIDE + x) * 4) as usize;
                    let full_r = i32::from(full[at]);
                    let half_r = i32::from(half[at]);
                    let expected = (full_r + 1) / 2;
                    inked += usize::from(full_r > 0);
                    assert!(
                        (half_r - expected).abs() <= 2,
                        "join={join:?} closed={closed} at ({x},{y}): opacity 0.5 gave {half_r}, opacity 1.0 gave {full_r} (expected ~{expected})"
                    );
                }
            }
            assert!(
                inked > 0,
                "join={join:?} closed={closed}: expected visible stroke"
            );
        }
    }
}

// A step polygon with an interior upright edge exercises the cached Alpha8
// coverage-mask fallback; changing opacity across frames must render the same
// mask coverage scaled only by the frame's opacity.
#[test]
fn an_opacity_animation_draws_the_same_mask_coverage_on_each_frame() {
    let step = [
        Point::new(10.0, 12.0),
        Point::new(56.0, 12.0),
        Point::new(56.0, 44.0),
        Point::new(104.0, 44.0),
        Point::new(104.0, 102.0),
        Point::new(10.0, 102.0),
    ];
    let full = render_canvas(move |scope| {
        let path = build_path(&step, true);
        scope.draw_path(&path, Brush::solid(Color::WHITE), DrawStyle::Fill);
    });
    for alpha in [0.25_f32, 0.5, 0.75] {
        let faded = render_canvas(move |scope| {
            let path = build_path(&step, true);
            scope.draw_path(
                &path,
                Brush::solid(Color(1.0, 1.0, 1.0, alpha)),
                DrawStyle::Fill,
            );
        });
        let mut inked = 0usize;
        for y in 0..SIDE {
            for x in 0..SIDE {
                let at = ((y * SIDE + x) * 4) as usize;
                let full_r = f32::from(full[at]);
                let faded_r = f32::from(faded[at]);
                let expected = (full_r * alpha).round();
                inked += usize::from(full[at] > 0);
                assert!(
                    (faded_r - expected).abs() <= 2.0,
                    "alpha={alpha} at ({x},{y}): got {faded_r}, expected {expected} (full={})",
                    full[at]
                );
            }
        }
        assert!(inked > 2000, "step polygon must fill a large interior");
    }
}

// A dense reverse-ordered comb with >32 active crossings per scanline exercises
// the O(n log n) scanline crossing sort fallback and must match a known fill.
#[test]
fn a_dense_reverse_ordered_mask_rasterizes_every_tooth() {
    let teeth = 24u16;
    let frame = render_canvas(move |scope| {
        let mut path = Path::new();
        // Enter vertical teeth in right-to-left order so every scanline sees
        // 48 reverse-ordered crossings (above the 32-edge insertion-sort limit).
        for index in (0..teeth).rev() {
            let x0 = 12.0 + f32::from(index) * 4.0;
            let x1 = x0 + 2.0;
            path.move_to(Point::new(x0, 10.0));
            path.line_to(Point::new(x1, 10.0));
            path.line_to(Point::new(x1, 100.0));
            path.line_to(Point::new(x0, 100.0));
            path.close();
        }
        // Add one interior upright step so the path takes the CPU mask path.
        path.move_to(Point::new(10.0, 102.0));
        path.line_to(Point::new(50.0, 102.0));
        path.line_to(Point::new(50.0, 108.0));
        path.line_to(Point::new(110.0, 108.0));
        path.line_to(Point::new(110.0, 114.0));
        path.line_to(Point::new(10.0, 114.0));
        path.close();
        scope.draw_path(&path, Brush::solid(Color::WHITE), DrawStyle::Fill);
    });
    for index in 0..teeth {
        let inside_x = 13 + u32::from(index) * 4;
        let gap_x = 15 + u32::from(index) * 4;
        let at_in = ((55 * SIDE + inside_x) * 4) as usize;
        let at_gap = ((55 * SIDE + gap_x) * 4) as usize;
        assert_eq!(
            frame[at_in], 255,
            "tooth {index} interior at ({inside_x}, 55) must be filled"
        );
        assert_eq!(
            frame[at_gap], 0,
            "gap after tooth {index} at ({gap_x}, 55) must stay empty"
        );
    }
}

// A right-to-left monotone polyline (including nearly collinear round joins
// whose f32 offsets land on the same x) renders identically to left-to-right.
#[test]
fn a_reversed_round_joined_polyline_matches_its_forward_stroke() {
    let mut forward = Vec::with_capacity(24);
    for index in 0u16..24 {
        let x = 8.0 + f32::from(index) * 4.5;
        let y = if index % 6 == 2 {
            54.0 + 1.0e-4
        } else if index % 6 == 3 {
            54.0
        } else if index % 2 == 0 {
            28.0 + f32::from(index % 5) * 4.0
        } else {
            84.0 - f32::from(index % 5) * 4.0
        };
        forward.push(Point::new(x, y));
    }
    let mut reversed = forward.clone();
    reversed.reverse();
    for join in [StrokeJoin::Round, StrokeJoin::Miter] {
        let stroke = Stroke::new(2.0).with_join(join);
        let fwd_pts = forward.clone();
        let rev_pts = reversed.clone();
        let fwd = render_canvas(move |scope| {
            let path = build_path(&fwd_pts, false);
            scope.draw_path(&path, Brush::solid(Color::WHITE), DrawStyle::Stroke(stroke));
        });
        let rev = render_canvas(move |scope| {
            let path = build_path(&rev_pts, false);
            scope.draw_path(&path, Brush::solid(Color::WHITE), DrawStyle::Stroke(stroke));
        });
        let mut inked = 0usize;
        for (index, (&a, &b)) in fwd.iter().zip(&rev).enumerate() {
            inked += usize::from(index % 4 == 0 && a > 0);
            assert!(
                a.abs_diff(b) <= 2,
                "join={join:?} byte {index}: forward={a} reversed={b}"
            );
        }
        assert!(inked > 200, "join={join:?}: expected visible stroke");
    }
}

// An open L-shape starting with a vertical segment has an interior upright edge
// once the leading cap edge is attached; both arms and corner must render once.
#[test]
fn a_translucent_vertical_start_l_stroke_paints_both_arms_and_corner_once() {
    let l = [
        Point::new(24.0, 20.0),
        Point::new(24.0, 90.0),
        Point::new(96.0, 90.0),
    ];
    let stroke = Stroke::new(12.0);
    let vertical_arm = stroked_path_pixel(&l, stroke, (24, 55));
    let corner = stroked_path_pixel(&l, stroke, (24, 90));
    let horizontal_arm = stroked_path_pixel(&l, stroke, (60, 90));
    assert_eq!(
        corner, vertical_arm,
        "vertical-start L corner was painted differently from vertical arm: {corner:?} vs {vertical_arm:?}"
    );
    assert_eq!(
        horizontal_arm, vertical_arm,
        "vertical-start L horizontal arm differed from vertical arm: {horizontal_arm:?} vs {vertical_arm:?}"
    );
}
