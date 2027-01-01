//! A contour that each upright line crosses at most twice is cut into the
//! same slices whether it stands alone in its path or beside another
//! contour, which the sweep over all of a path's edges slices. So is a stroke.

use std::sync::Arc;

use cranpose_ui_graphics::{
    Brush, Color, CommandRecording, DashPathEffect, DrawPrimitive, DrawScope, DrawScopeDefault,
    DrawStyle, DrawTransform, Path, Point, Rect, Size, Stroke, StrokeCap, StrokeJoin, TileMode,
    Trapezoid,
};

const FRAME: f32 = 128.0;

fn add_line(path: &mut Path, points: &[(f32, f32)]) {
    for (index, &(x, y)) in points.iter().enumerate() {
        if index == 0 {
            path.move_to(Point::new(x, y));
        } else {
            path.line_to(Point::new(x, y));
        }
    }
}

fn add_contour(path: &mut Path, points: &[(f32, f32)]) {
    add_line(path, points);
    path.close();
}

fn recorded(paths: &[&Path], brush: &Brush, style: DrawStyle) -> CommandRecording {
    let mut recording = CommandRecording::default();
    let mut scope = DrawScopeDefault::new(Size::new(FRAME, FRAME), &mut recording);
    for path in paths {
        let scope: &mut dyn DrawScope = &mut scope;
        scope.draw_path(path, brush.clone(), style);
    }
    scope.finish();
    recording
}

fn slices_of(path: &Path, style: DrawStyle) -> Vec<Trapezoid> {
    let recording = recorded(&[path], &Brush::solid(Color::WHITE), style);
    recording
        .primitives(recording.all_segments())
        .filter_map(|primitive| match primitive {
            DrawPrimitive::Trapezoid { trapezoid, .. } => Some(trapezoid),
            _ => None,
        })
        .collect()
}

/// A chart's area under `values`, from x 4 to 96, over a baseline at y 80.
fn area(values: &[f32]) -> Vec<(f32, f32)> {
    let step = 92.0 / (values.len() - 1) as f32;
    std::iter::once((4.0, 80.0))
        .chain(
            values
                .iter()
                .enumerate()
                .map(|(index, &y)| (4.0 + index as f32 * step, y)),
        )
        .chain(std::iter::once((96.0, 80.0)))
        .collect()
}

/// A polygon on the ellipse around (50, 50) at `angles`, in turns.
fn on_ellipse(angles: &[f32]) -> Vec<(f32, f32)> {
    angles
        .iter()
        .map(|turns| {
            let angle = turns * std::f32::consts::TAU;
            (50.0 + 44.0 * angle.cos(), 50.0 + 30.0 * angle.sin())
        })
        .collect()
}

/// A generator of numbers in `0..1`, the same on every run.
struct Numbers(u64);

impl Numbers {
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

fn contours() -> Vec<(String, Vec<(f32, f32)>)> {
    let mut contours = vec![
        (
            "an area over its baseline".to_string(),
            area(&[44.0, 6.0, 40.0, 30.5, 52.0, 8.25, 20.0, 47.0]),
        ),
        (
            "an area that dips below its baseline".to_string(),
            area(&[60.0, 95.0, 70.0, 79.0, 81.0, 40.0, 100.0]),
        ),
        (
            "a flat area".to_string(),
            area(&[80.0, 80.0, 30.0, 80.0, 80.0]),
        ),
        (
            "a triangle".to_string(),
            vec![(10.0, 6.0), (10.4, 58.0), (54.0, 30.0)],
        ),
        (
            "a bow tie".to_string(),
            vec![(8.0, 10.0), (90.0, 70.0), (90.0, 10.0), (8.0, 70.0)],
        ),
        (
            "a disc".to_string(),
            on_ellipse(&(0..48).map(|index| index as f32 / 48.0).collect::<Vec<_>>()),
        ),
    ];
    let mut numbers = Numbers(7);
    for case in 0..40 {
        let values: Vec<f32> = (0..2 + case % 30)
            .map(|_| 4.0 + numbers.next() * 120.0)
            .collect();
        contours.push((format!("random area {case}"), area(&values)));
        let mut angles: Vec<f32> = (0..3 + case % 12).map(|_| numbers.next()).collect();
        angles.sort_by(f32::total_cmp);
        contours.push((format!("random convex polygon {case}"), on_ellipse(&angles)));
    }
    contours
}

#[test]
fn a_contour_slices_alike_alone_and_beside_another() {
    for (name, mut points) in contours() {
        for turned in [false, true] {
            for start in 0..points.len() {
                let mut alone = Path::new();
                add_contour(&mut alone, &points);
                let mut beside = Path::new();
                add_contour(&mut beside, &points);
                add_contour(&mut beside, &[(110.0, 10.0), (126.0, 10.0), (118.0, 30.0)]);
                let name = format!("{name} from its point {start}, turned: {turned}");
                assert_alike(&name, (&alone, &beside), DrawStyle::Fill);
                points.rotate_left(1);
            }
            points.reverse();
        }
    }
}

#[test]
fn a_stroke_slices_alike_alone_and_beside_another() {
    let mut numbers = Numbers(11);
    for case in 0..160 {
        // One segment is a line, not a fill of an outline.
        let step = 92.0 / (2 + case % 40) as f32;
        let mut points: Vec<(f32, f32)> = (0..3 + case % 40)
            .map(|index| (4.0 + index as f32 * step, 30.0 + numbers.next() * 60.0))
            .collect();
        if numbers.next() < 0.5 {
            points.reverse();
        }
        let mut stroke = Stroke::new(0.5 + numbers.next() * 3.0);
        stroke.join = [StrokeJoin::Miter, StrokeJoin::Bevel, StrokeJoin::Round][case % 3];
        stroke.cap = [StrokeCap::Butt, StrokeCap::Square][case % 2];
        let mut alone = Path::new();
        add_line(&mut alone, &points);
        let mut beside = Path::new();
        add_line(&mut beside, &points);
        add_line(&mut beside, &[(112.0, 10.0), (124.0, 12.0)]);
        let name = format!("{stroke:?} of {points:?}");
        assert_alike(&name, (&alone, &beside), DrawStyle::Stroke(stroke));
    }
}

// The heights of lines, from -1 to 1, at `x` with a random share: a wave, a wave
// with level stretches, a line that ends level, one with a spike and any
// heights.
const LINES: [fn(f32, f32) -> f32; 5] = [
    |x, _| (x * 0.13).sin(),
    |x, _| (x * 0.2).sin().clamp(-0.4, 0.7),
    |x, _| (1.2 - x * 0.02).max(0.0),
    |x, random| (x * 0.07).cos() * if random < 0.05 { -1.0 } else { 1.0 },
    |_, random| 2.0 * random - 1.0,
];

fn random_line(case: usize, numbers: &mut Numbers) -> Vec<(f32, f32)> {
    let count = 3 + case % 64;
    let line = LINES[case % LINES.len()];
    let mut points: Vec<(f32, f32)> = (0..count)
        .map(|index| {
            let x = 4.0 + index as f32 * 92.0 / (count - 1) as f32;
            (x, 60.0 + 26.0 * line(x, numbers.next()))
        })
        .collect();
    match case % 11 {
        0 => points.reverse(),
        1 => points[0] = points[1],
        2 => points[count / 2].1 = f32::NAN,
        3 => points[count - 1].0 = f32::INFINITY,
        4 => points[count / 2].0 = points[count / 2 - 1].0,
        _ => {}
    }
    points
}

// Everything that a stroke of `points` draws. A paint that is not opaque
// strokes each path as the fill of its outline.
fn drawn_stroke(points: &[(f32, f32)], closed: bool, stroke: Stroke) -> Vec<DrawPrimitive> {
    let mut path = Path::new();
    add_line(&mut path, points);
    if closed {
        path.close();
    }
    let brush = Brush::solid(Color(0.2, 0.4, 0.9, 0.5));
    let recording = recorded(&[&path], &brush, DrawStyle::Stroke(stroke));
    recording.primitives(recording.all_segments()).collect()
}

#[test]
fn a_point_given_twice_changes_nothing_in_a_stroke() {
    let joins = [StrokeJoin::Miter, StrokeJoin::Round, StrokeJoin::Bevel];
    let caps = [StrokeCap::Butt, StrokeCap::Square, StrokeCap::Round];
    let mut numbers = Numbers(5);
    let mut slices = 0;
    for case in 0..240 {
        let points = random_line(case * 13, &mut numbers);
        let mut again = points.clone();
        let repeated = case % points.len();
        again.insert(repeated, points[repeated]);
        for (join, cap) in joins.iter().flat_map(|&join| caps.map(|cap| (join, cap))) {
            // Some strokes are too thin for a slice to hold a fill.
            let width = match case % 14 {
                0 => 0.004,
                7 => 4.0e-6,
                _ => 4.0,
            };
            let mut stroke = Stroke::new((0.06 + numbers.next()) * width);
            (stroke.join, stroke.cap) = (join, cap);
            for closed in [false, true] {
                let once = drawn_stroke(&points, closed, stroke);
                slices += once.len();
                assert_eq!(
                    once,
                    drawn_stroke(&again, closed, stroke),
                    "{stroke:?} of {points:?}, closed: {closed}"
                );
            }
        }
    }
    assert!(slices > 0);
}

// The slices of a translucent stroke of `points`.
fn stroke_slices(points: &[(f32, f32)], stroke: Stroke) -> Vec<Trapezoid> {
    drawn_stroke(points, false, stroke)
        .into_iter()
        .filter_map(|primitive| match primitive {
            DrawPrimitive::Trapezoid { trapezoid, .. } => Some(trapezoid),
            _ => None,
        })
        .collect()
}

#[test]
fn a_corner_reaches_as_far_as_its_join() {
    let peak = [(20.0, 60.0), (50.0, 30.0), (80.0, 60.0)];
    let half: f32 = 5.0;
    for (join, reach) in [
        (StrokeJoin::Miter, half * 2.0_f32.sqrt()),
        (StrokeJoin::Round, half),
        (StrokeJoin::Bevel, half / 2.0_f32.sqrt()),
    ] {
        let stroke = Stroke {
            join,
            ..Stroke::new(2.0 * half)
        };
        let top = stroke_slices(&peak, stroke)
            .iter()
            .flat_map(|slice| slice.top)
            .fold(f32::INFINITY, f32::min);
        assert!((30.0 - top - reach).abs() < 0.05, "{join:?} reaches {top}");
    }
}

#[test]
fn a_stroke_covers_each_segment_at_its_full_width() {
    let joins = [StrokeJoin::Miter, StrokeJoin::Round, StrokeJoin::Bevel];
    let mut numbers = Numbers(11);
    let mut sliced = 0;
    for case in 0..240 {
        let points = random_line(5 + 11 * case, &mut numbers);
        let mut stroke = Stroke::new(1.0 + numbers.next() * 16.0);
        stroke.join = joins[case % joins.len()];
        let slices = stroke_slices(&points, stroke);
        // A stroke that slices do not cover is a picture.
        if slices.is_empty() {
            continue;
        }
        sliced += 1;
        for pair in points.windows(2) {
            let (dx, dy) = (pair[1].0 - pair[0].0, pair[1].1 - pair[0].1);
            let half = stroke.width / 2.0 / dx.hypot(dy);
            for along in [0.02, 0.5, 0.98] {
                for across in [-0.98, -0.5, 0.0, 0.5, 0.98] {
                    let x = pair[0].0 + dx * along - dy * half * across;
                    let y = pair[0].1 + dy * along + dx * half * across;
                    assert!(
                        slices.iter().any(|slice| holds(slice, x, y)),
                        "({x}, {y}) of {pair:?} lies outside {stroke:?} of {points:?}"
                    );
                }
            }
        }
    }
    assert!(sliced > 100, "{sliced} strokes were sliced");
}

// Whether `slice` holds the point, with a margin for rounding.
fn holds(slice: &Trapezoid, x: f32, y: f32) -> bool {
    let share = (x - slice.left) / (slice.right - slice.left);
    let at = |[from, to]: [f32; 2]| from + (to - from) * share;
    (0.0..=1.0).contains(&share) && at(slice.top) <= y + 0.01 && y <= at(slice.bottom) + 0.01
}

#[test]
fn paths_of_one_recording_lie_side_by_side_as_each_does_alone() {
    let square = |x: f32| [(x, 40.0), (x + 20.0, 40.0), (x + 20.0, 60.0), (x, 60.0)];
    let mut first = Path::new();
    add_contour(&mut first, &square(10.0));
    // Two contours take the sweep. The first side of theirs is the last one of
    // the path before.
    let mut beside = Path::new();
    add_contour(&mut beside, &square(30.0));
    add_contour(&mut beside, &square(60.0));
    let mut chart = Path::new();
    add_line(&mut chart, &[(4.0, 20.0), (30.0, 30.0), (60.0, 12.0)]);
    // One walk over the points gives this line up at its last one.
    let mut turning = Path::new();
    add_line(&mut turning, &[(4.0, 80.0), (40.0, 90.0), (10.0, 99.0)]);

    let stroke = DrawStyle::Stroke(Stroke::new(3.0));
    let paints = [Color::WHITE, Color::TRANSPARENT, Color::RED];
    let mut recording = CommandRecording::default();
    let mut scope = DrawScopeDefault::new(Size::new(FRAME, FRAME), &mut recording);
    let mut expected = Vec::new();
    for turn in 0..12 {
        let (path, style) = [
            (&first, DrawStyle::Fill),
            (&beside, DrawStyle::Fill),
            (&turning, stroke),
            (&chart, stroke),
        ][turn % 4];
        let paint = paints[(turn / 4 + turn) % 3];
        let scope: &mut dyn DrawScope = &mut scope;
        scope.draw_path(path, Brush::solid(paint), style);
        if paint != Color::TRANSPARENT {
            expected.extend(slices_of(path, style));
        }
    }
    scope.finish();
    let shapes = recording.shapes();
    let sides = &shapes.sides()[shapes.sides_of(0..shapes.len())];
    assert_eq!(
        cranpose_ui_graphics::slices_of(sides).collect::<Vec<_>>(),
        expected
    );
    assert_eq!(sides.len(), shapes.sides().len());
}

// Jetpack Compose draws a path from a point to the same point as a dot with a
// round cap, as a square with a square cap and as nothing with a butt cap.
#[test]
fn a_stroke_with_no_length_draws_its_caps_alone() {
    for paint in [Color::WHITE, Color(1.0, 1.0, 1.0, 0.5)] {
        for cap in [StrokeCap::Butt, StrokeCap::Square, StrokeCap::Round] {
            for join in [StrokeJoin::Miter, StrokeJoin::Round] {
                let stroke = Stroke {
                    cap,
                    join,
                    ..Stroke::new(6.0)
                };
                for count in 1..=3 {
                    let mut path = Path::new();
                    add_line(&mut path, &vec![(40.0, 60.0); count]);
                    let style = DrawStyle::Stroke(stroke);
                    let recording = recorded(&[&path], &Brush::solid(paint), style);
                    // A path that only moves to a point has no segment to cap.
                    let draws = count > 1 && cap != StrokeCap::Butt;
                    let name = format!("{count} points with {stroke:?} in {paint:?}");
                    assert_eq!(recording.shapes().len(), usize::from(draws), "{name}");
                    let reach = |bounds: Rect| {
                        [bounds.x, bounds.y, bounds.width, bounds.height].map(f32::round)
                    };
                    let caps = draws.then_some([37.0, 57.0, 6.0, 6.0]);
                    assert_eq!(recording.bounds().map(reach), caps, "{name}");
                }
            }
        }
    }
}

// Jetpack Compose draws a dash with no length as a dot, the first one at the
// start of the path.
#[test]
fn dashes_with_no_length_draw_a_dotted_line() {
    for paint in [Color::WHITE, Color(1.0, 1.0, 1.0, 0.5)] {
        let stroke = Stroke {
            cap: StrokeCap::Round,
            join: StrokeJoin::Round,
            ..Stroke::new(6.0)
        };
        let mut path = Path::new();
        add_line(&mut path, &[(30.0, 60.0), (80.0, 60.0)]);
        let dashes = DashPathEffect::new(&[0.0, 10.0], 0.0);
        let style = DrawStyle::DashedStroke(stroke, dashes);
        let recording = recorded(&[&path], &Brush::solid(paint), style);
        let bounds = recording.bounds().expect("the line has dots");
        assert_eq!(
            [bounds.x, bounds.width].map(f32::round),
            [27.0, 46.0],
            "{paint:?}"
        );
        assert_eq!(recording.shapes().len(), 5, "{paint:?}");
    }
}

#[test]
fn paths_recorded_again_from_their_slices_take_no_more_room() {
    let [red, blue] = [Color(1.0, 0.0, 0.0, 1.0), Color(0.0, 0.0, 1.0, 0.5)];
    for brush in [Brush::solid(red), Brush::linear_gradient(vec![red, blue])] {
        for (name, points) in contours() {
            let mut path = Path::new();
            add_contour(&mut path, &points);
            let mut two = path.clone();
            add_contour(&mut two, &[(110.0, 10.0), (126.0, 10.0), (118.0, 30.0)]);
            let first = recorded(&[&path, &two], &brush, DrawStyle::Fill);
            let slices: Vec<_> = first.primitives(first.all_segments()).collect();
            let again = CommandRecording::from_primitives(slices.iter().cloned());
            assert_eq!(first.shapes().len(), 1, "{name}: one paint, one record");
            assert_eq!(again.shapes().len(), 1, "{name}: one paint, one record");
            assert_eq!(again.shapes().sides(), first.shapes().sides(), "{name}");
            assert_eq!(again.brushes().len(), first.brushes().len(), "{name}");
            let drawn: Vec<_> = again.primitives(again.all_segments()).collect();
            assert_eq!(drawn, slices, "{name}");
        }
    }
}

#[test]
fn a_path_without_paint_keeps_its_box() {
    let mut path = Path::new();
    add_contour(&mut path, &[(10.0, 10.0), (26.0, 10.0), (18.0, 30.0)]);
    let [clear, white] = [Color::TRANSPARENT, Color::WHITE]
        .map(|color| recorded(&[&path], &Brush::solid(color), DrawStyle::Fill));
    assert_eq!(clear.shape_bounds(), white.shape_bounds());
}

#[test]
fn gradients_that_share_a_part_of_their_values_stay_apart() {
    let whole = Brush::linear_gradient(vec![Color::RED, Color::BLUE]);
    let Brush::LinearGradient { colors, .. } = &whole else {
        panic!("a linear gradient");
    };
    let with = |stops: Option<Arc<[f32]>>, end, tile_mode| Brush::LinearGradient {
        colors: Arc::clone(colors),
        stops,
        start: Point::new(0.0, 0.0),
        end: Point::new(end, 0.0),
        tile_mode,
    };
    let brushes = [
        with(None, 9.0, TileMode::Clamp),
        with(Some(Arc::from([0.0, 0.5])), 9.0, TileMode::Clamp),
        with(Some(Arc::from([0.0, 0.7])), 9.0, TileMode::Clamp),
        with(None, 9.0, TileMode::Clamp),
        with(None, 8.0, TileMode::Clamp),
        with(None, 8.0, TileMode::Mirror),
        with(None, 8.0, TileMode::Clamp),
        Brush::linear_gradient_range(
            vec![Color::RED, Color::GREEN],
            Point::new(0.0, 0.0),
            Point::new(8.0, 0.0),
        ),
    ];
    let mut path = Path::new();
    add_contour(&mut path, &[(10.0, 10.0), (26.0, 10.0), (18.0, 30.0)]);
    let mut recording = CommandRecording::default();
    let mut scope = DrawScopeDefault::new(Size::new(FRAME, FRAME), &mut recording);
    for brush in &brushes {
        let scope: &mut dyn DrawScope = &mut scope;
        scope.draw_path(&path, brush.clone(), DrawStyle::Fill);
    }
    scope.finish();
    let mut drawn: Vec<_> = recording
        .primitives(recording.all_segments())
        .map(|primitive| match primitive {
            DrawPrimitive::Trapezoid { brush, .. } => brush,
            other => panic!("a slice: {other:?}"),
        })
        .collect();
    drawn.dedup();
    assert_eq!(drawn, brushes);
}

fn assert_alike(name: &str, (alone, beside): (&Path, &Path), style: DrawStyle) {
    let expected: Vec<Trapezoid> = slices_of(beside, style)
        .into_iter()
        .filter(|slice| slice.right <= 106.0)
        .collect();
    assert!(!expected.is_empty(), "{name}: the sweep slices the contour");
    assert_eq!(slices_of(alone, style), expected, "{name}");
}

#[test]
fn a_far_line_keeps_its_dashes_near_the_scope() {
    let moved_dashes = |steps: &[DrawTransform<'_>], from: Point, to: Point, intervals: &[f32]| {
        let mut path = Path::new();
        path.move_to(from);
        path.line_to(to);
        let dash = DashPathEffect::new(intervals, 3.0);
        let style = DrawStyle::DashedStroke(Stroke::new(2.0), dash);
        let mut recording = CommandRecording::default();
        let mut scope = DrawScopeDefault::new(Size::new(FRAME, FRAME), &mut recording);
        scope.with_transform(steps, &mut |scope| {
            scope.draw_path(&path, Brush::solid(Color::WHITE), style);
        });
        scope.finish();
        let drawn: Vec<_> = recording.primitives(recording.all_segments()).collect();
        assert!(drawn.len() < 10_000, "{} dashes to {to:?}", drawn.len());
        let mut lines: Vec<_> = drawn
            .into_iter()
            .filter_map(|primitive| match primitive {
                DrawPrimitive::Line { start, end, .. } => Some((start, end)),
                _ => None,
            })
            .collect();
        lines.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
        lines
    };
    let dashes = |from, to, intervals: &[f32]| moved_dashes(&[], from, to, intervals);
    let apart = |one: &(Point, Point), other: &(Point, Point)| {
        (one.0 - other.0).distance() + (one.1 - other.1).distance()
    };
    let start = Point::new(4.0, 50.0);
    let pattern = [6.0, 4.0];
    let close = dashes(start, Point::new(2000.0, 50.0), &pattern);
    assert_eq!(close.len(), 200, "a line past the scope keeps every dash");
    for x in [1.0e7, 1.0e9, 1.0e18, 1.0e38] {
        let far = dashes(start, Point::new(x, 50.0), &pattern);
        assert!(far.len() > 100, "{} dashes of a line to {x}", far.len());
        for (far, close) in far.iter().zip(&close).take(100) {
            let moved = apart(far, close);
            assert!(moved < 0.01, "a dash of a line to {x} moved by {moved}");
        }
    }
    // A line that comes from afar keeps the place of its dashes too.
    let near = dashes(Point::new(-1000.0, 50.0), Point::new(200.0, 50.0), &pattern);
    let far = dashes(Point::new(-2.0e6, 50.0), Point::new(200.0, 50.0), &pattern);
    for (far, near) in far.iter().rev().zip(near.iter().rev()).take(100) {
        let moved = apart(far, near);
        assert!(moved < 0.5, "a dash of a line from afar moved by {moved}");
    }
    let across = dashes(Point::new(-1.0e9, 50.0), Point::new(1.0e9, 50.0), &pattern);
    assert!(
        across.len() > 100,
        "{} dashes of a line across",
        across.len()
    );
    // A pan shows the dashes that lie where the scope then is.
    let close = dashes(start, Point::new(90_000.0, 50.0), &pattern);
    let pan = DrawTransform::Translate {
        dx: -15_000.0,
        dy: 0.0,
    };
    let panned = moved_dashes(&[pan], start, Point::new(2.0e6, 50.0), &pattern);
    let shown = |line: &&(Point, Point)| line.1.x > 15_000.0 && line.0.x < 15_096.0;
    let (panned, close): (Vec<_>, Vec<_>) = (
        panned.iter().filter(shown).collect(),
        close.iter().filter(shown).collect(),
    );
    assert_eq!((panned.len(), close.len()), (10, 10), "a panned scope");
    for (panned, close) in panned.iter().zip(close) {
        let moved = apart(panned, close);
        assert!(moved < 0.01, "a dash of a panned scope moved by {moved}");
    }
    // With dashes that no one can see the line is whole.
    let end = Point::new(100.0, 50.0);
    assert_eq!(
        dashes(start, end, &[1.0e-5; 2]),
        [(start, end)],
        "dashes too short to see"
    );
}
