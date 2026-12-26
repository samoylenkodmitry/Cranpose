use cranpose_ui_graphics::{
    Brush, Color, CommandRecording, DrawPrimitive, DrawScope, DrawScopeDefault, DrawStyle,
    DrawTransform, GroupMarker, Path, PathFillRule, Point, ProjectiveTransform, Size, VectorPath,
    whole::{floor, to_i32},
};

const NESTED_SQUARES: &str = "M0 0 L100 0 L100 100 L0 100 Z M25 25 L75 25 L75 75 L25 75 Z";

#[test]
fn a_parsed_path_reports_the_rule_it_was_parsed_with() {
    let path = VectorPath::parse(NESTED_SQUARES).expect("the path parses");
    assert_eq!(
        path.fill_rule(),
        PathFillRule::NonZero,
        "SVG's default fill rule is non-zero, and a parse must not invent another"
    );
}

#[test]
fn parsing_with_a_fill_rule_is_what_the_path_then_reports() {
    let path = VectorPath::parse_with_fill_rule(NESTED_SQUARES, PathFillRule::EvenOdd)
        .expect("the path parses");
    assert_eq!(path.fill_rule(), PathFillRule::EvenOdd);
}

#[test]
fn scaling_a_path_keeps_the_fill_rule_it_was_given() {
    let path = VectorPath::parse_with_fill_rule(NESTED_SQUARES, PathFillRule::EvenOdd)
        .expect("the path parses");
    assert_eq!(
        path.scaled(2.0).fill_rule(),
        PathFillRule::EvenOdd,
        "scaling reset the fill rule"
    );
}

// Jetpack Compose draws nothing of a path with a coordinate that is not
// finite, and a clip to such a path leaves nothing.
#[test]
fn a_path_with_a_coordinate_that_is_not_finite_draws_nothing() {
    let drawn = |draw: &dyn Fn(&mut dyn DrawScope)| -> Vec<DrawPrimitive> {
        let mut recording = CommandRecording::default();
        let mut scope = DrawScopeDefault::new(Size::new(96.0, 96.0), &mut recording);
        draw(&mut scope);
        scope.into_primitives()
    };
    let clipped = |path: &Path| {
        drawn(&|scope| {
            scope.clip_path(path, &mut |scope| scope.draw_rect(Brush::solid(Color::RED)));
        })
    };
    for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        for at in [Point::new(value, 40.0), Point::new(40.0, value)] {
            let mut path = Path::new();
            path.move_to(Point::new(8.0, 8.0));
            path.line_to(Point::new(80.0, 8.0));
            path.line_to(at);
            path.line_to(Point::new(8.0, 80.0));
            path.close();
            let filled = drawn(&|scope| {
                scope.draw_path(&path, Brush::solid(Color::WHITE), DrawStyle::Fill);
            });
            assert_eq!(filled, [], "a fill with {at:?}");
            assert_eq!(clipped(&path), clipped(&Path::new()), "a clip to {at:?}");
        }
    }
}

// What the masks of a draw hold over a scope of 96, at two pixels a unit, and
// `beyond` where no mask lies.
fn mask_near(beyond: u8, draw: &dyn Fn(&mut dyn DrawScope)) -> Vec<u8> {
    let mut recording = CommandRecording::default();
    let mut scope = DrawScopeDefault::new(Size::new(96.0, 96.0), &mut recording);
    draw(&mut scope);
    let mut near = vec![beyond; 192 * 192];
    let mut images = 0;
    let mut groups = vec![ProjectiveTransform::identity()];
    for primitive in scope.into_primitives() {
        let image = match primitive {
            DrawPrimitive::Blend { primitive, .. } => *primitive,
            plain => plain,
        };
        let holding = groups[groups.len() - 1];
        let (rect, image) = match image {
            DrawPrimitive::Image { rect, image, .. } => (rect, image),
            DrawPrimitive::Group(GroupMarker::Start(group)) => {
                groups.push(group.transform_to_parent().then(holding));
                continue;
            }
            DrawPrimitive::Group(GroupMarker::End) => {
                groups.pop();
                continue;
            }
            _ => continue,
        };
        images += 1;
        let from_scope = holding.inverse().expect("a group that scales by no zero");
        let texel = |place: f32, length: f32, pixels: u32| {
            let pixels = u16::try_from(pixels).expect("a mask of at most 4,096 pixels a side");
            usize::try_from(to_i32(floor(place / length * f32::from(pixels))))
                .ok()
                .filter(|&at| at < usize::from(pixels))
        };
        for (row, line) in (0_u16..).zip(near.as_chunks_mut::<192>().0) {
            for (column, value) in (0_u16..).zip(line) {
                let center = Point::new(f32::from(column) + 0.5, f32::from(row) + 0.5);
                let place = from_scope.map_point(Point::new(center.x / 2.0, center.y / 2.0));
                let x = texel(place.x - rect.x, rect.width, image.width());
                let y = texel(place.y - rect.y, rect.height, image.height());
                if let (Some(x), Some(y)) = (x, y) {
                    *value = image.pixels()[y * image.width() as usize + x];
                }
            }
        }
    }
    assert!((1..=8).contains(&images), "{images} masks");
    near
}

// A path of more points than slices take: along `top`, one each `step` from
// `left` on, between two sides that go on to `end`, each place put through `map`.
fn column((left, step, top, end): (f32, f32, f32, f32), map: impl Fn(Point) -> Point) -> Path {
    let x = |index: u16| left + f32::from(index) * step;
    let mut path = Path::new();
    path.move_to(map(Point::new(x(0), end)));
    for index in 0..1100 {
        path.line_to(map(Point::new(x(index), top + f32::from(index % 7))));
    }
    path.line_to(map(Point::new(x(1099), end)));
    path.close();
    path
}

fn scale_place(place: Point, scale: f32) -> Point {
    Point::new(place.x * scale, place.y * scale)
}

fn fill_near(steps: &[DrawTransform<'_>], path: &Path) -> Vec<u8> {
    mask_near(0, &|scope| {
        scope.with_transform(steps, &mut |scope| {
            scope.draw_path(path, Brush::solid(Color::WHITE), DrawStyle::Fill);
        });
    })
}

fn clip_near(steps: &[DrawTransform<'_>], path: &Path) -> Vec<u8> {
    let steps = [steps, &[DrawTransform::ClipPath(path)]].concat();
    // The group of a clip shows nothing outside its mask, as one that erases it.
    mask_near(255, &|scope| {
        scope.with_transform(&steps, &mut |scope| {
            scope.draw_rect(Brush::solid(Color::RED));
        });
    })
}

#[test]
fn a_far_coordinate_takes_a_few_masks_and_changes_nothing_near_the_scope() {
    let turned = |place: Point| Point::new(96.0 - place.y, place.x);
    for map in [|place| place, turned] {
        let to = |end: f32| column((10.0, 0.07, 30.0, end), map);
        let (filled, clipped) = (fill_near(&[], &to(200.0)), clip_near(&[], &to(200.0)));
        assert!(
            filled.contains(&0) && filled.contains(&255),
            "a side of the path crosses the scope"
        );
        assert_ne!(filled, clipped, "a clip erases what a fill leaves");
        for end in [1.0e6, 1.0e9, 1.0e18] {
            assert!(fill_near(&[], &to(end)) == filled, "a fill out to {end}");
            assert!(clip_near(&[], &to(end)) == clipped, "a clip out to {end}");
        }
    }
}

// Whether two pictures differ by more than the masks' own pixels, which lie
// elsewhere on an edge: by most of a pixel's cover at more than a few.
fn differ(one: &[u8], other: &[u8]) -> bool {
    let far = one
        .iter()
        .zip(other)
        .filter(|(one, other)| one.abs_diff(**other) > 160);
    far.count() > one.len() / 200
}

#[test]
fn a_far_path_shows_what_a_transform_moves_into_the_scope() {
    let pivot = Point::ZERO;
    let pan = DrawTransform::Translate {
        dx: -15_000.0,
        dy: 0.0,
    };
    let scaled = |scale_x: f32, scale_y: f32| DrawTransform::Scale {
        scale_x,
        scale_y,
        pivot,
    };
    let turn = DrawTransform::Rotate {
        degrees: 30.0,
        pivot,
    };
    let moved = |place: Point| Point::new(place.x - 15_000.0, place.y);
    let turn_by = |degrees: f32, place: Point| {
        let (sin, cos) = degrees.to_radians().sin_cos();
        Point::new(place.x * cos - place.y * sin, place.x * sin + place.y * cos)
    };
    let turned = |place: Point| turn_by(30.0, place);
    let wide = (1.0, 91.0, 30.0, 400.0);
    let cases: [(&str, &[DrawTransform<'_>], Path, Path); 8] = [
        (
            "panned",
            &[pan],
            column(wide, |place| place),
            column(wide, moved),
        ),
        (
            "panned by an inset",
            &[DrawTransform::Inset {
                left: -15_000.0,
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
            }],
            column(wide, |place| place),
            column(wide, moved),
        ),
        (
            "panned, then turned",
            &[turn, pan],
            column(wide, |place| place),
            column(wide, |place| turned(moved(place))),
        ),
        (
            "turned, then panned",
            &[pan, turn],
            column(wide, |place| turn_by(-30.0, place)),
            column(wide, moved),
        ),
        (
            "drawn small",
            &[scaled(0.04, 0.04)],
            column((250.0, 9.0, 800.0, 10_000.0), |place| place),
            column((250.0, 9.0, 800.0, 10_000.0), |place| {
                scale_place(place, 0.04)
            }),
        ),
        (
            "drawn very small",
            &[scaled(1.0e-3, 1.0e-3)],
            column((1.0e4, 1.0e3, 3.0e4, 1.0e7), |place| place),
            column((1.0e4, 1.0e3, 3.0e4, 1.0e7), |place| {
                scale_place(place, 1.0e-3)
            }),
        ),
        (
            "drawn narrow",
            &[scaled(1.0e-3, 1.0)],
            column((1.0e4, 1.0e3, 30.0, 1.0e9), |place| place),
            column((1.0e4, 1.0e3, 30.0, 1.0e9), |place| {
                Point::new(place.x * 1.0e-3, place.y)
            }),
        ),
        (
            "drawn narrow, then turned",
            &[turn, scaled(1.0e-3, 1.0)],
            column((1.0e4, 1.0e3, 30.0, 1.0e9), |place| place),
            column((1.0e4, 1.0e3, 30.0, 1.0e9), |place| {
                turned(Point::new(place.x * 1.0e-3, place.y))
            }),
        ),
    ];
    for (how, steps, path, alike) in cases {
        assert!(
            !differ(&fill_near(steps, &path), &fill_near(&[], &alike)),
            "a fill {how}"
        );
        assert!(
            !differ(&clip_near(steps, &path), &clip_near(&[], &alike)),
            "a clip {how}"
        );
    }
}

#[test]
fn a_far_path_drawn_ever_smaller_takes_a_few_masks_and_then_none() {
    let cases = [
        (1.0e18, 1.0e-6, 1, 8),
        (1.0e18, 1.0e-12, 1, 8),
        (1.0e18, 0.0, 0, 0),
        // A thin path takes many masks in a row.
        (36.0, 1.0e-6, 1, 65),
    ];
    for (end, scale, fewest, most) in cases {
        let far = column((10.0, 1.0e15, 30.0, end), |place| place);
        let mut recording = CommandRecording::default();
        let mut scope = DrawScopeDefault::new(Size::new(96.0, 96.0), &mut recording);
        scope.with_transform(
            &[DrawTransform::Scale {
                scale_x: scale,
                scale_y: 1.0,
                pivot: Point::ZERO,
            }],
            &mut |scope| scope.draw_path(&far, Brush::solid(Color::WHITE), DrawStyle::Fill),
        );
        scope.finish();
        let images = recording
            .primitives(recording.all_segments())
            .filter(|primitive| matches!(primitive, DrawPrimitive::Image { .. }))
            .count();
        assert!(
            (fewest..=most).contains(&images),
            "{images} masks out to {end} at a scale of {scale}"
        );
    }
}

#[test]
fn a_clip_to_a_path_far_away_leaves_nothing() {
    let clipped = |path: &Path| {
        let mut recording = CommandRecording::default();
        let mut scope = DrawScopeDefault::new(Size::new(96.0, 96.0), &mut recording);
        scope.clip_path(path, &mut |scope| scope.draw_rect(Brush::solid(Color::RED)));
        scope.into_primitives()
    };
    let mut far = Path::new();
    far.move_to(Point::new(1.0e6, 0.0));
    far.line_to(Point::new(9.0e6, 0.0));
    far.line_to(Point::new(9.0e6, 90.0));
    far.close();
    assert_eq!(
        clipped(&far),
        clipped(&Path::new()),
        "a clip to a path far away"
    );
}
