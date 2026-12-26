//! The shared case for paths with a coordinate far off the frame: one frame of
//! cells, each a path whose near part must draw as if its end lay close.

use std::rc::Rc;

use cranpose_core::NodeId;
use cranpose_ui::DrawCommand;
use cranpose_ui_graphics::{
    Brush, DashPathEffect, DrawPlacement, DrawScope, DrawScopeDefault, DrawStyle, Path, Point,
    Rect, Size, Stroke, StrokeCap, StrokeJoin,
};

use super::{FOREGROUND_COLOR, RenderFixture, assert_pixel_matches_background, build_fixture_with};
use crate::{
    graph::PrimitivePhase, image_compare::sample_pixel, scene_builder::draw_command_items,
};

const CELL: f32 = 40.0;
const SIDE: u32 = 40;
const WIDTH: u32 = SIDE * 7;
const HEIGHT: u32 = SIDE;
// The y at which a cell's fill begins and its line stands.
const TOP: f32 = 20.0;
// A fill that takes masks keeps to a number whose masks a machine can hold.
const FAR: f32 = 1.0e6;
const FARTHER: f32 = 1.0e9;

// Two sides from `points` points along the top of the cell at `x` down to `end`.
fn column(x: f32, points: u16, end: f32) -> Path {
    let mut path = Path::new();
    path.move_to(Point::new(x + 10.0, end));
    for index in 0..points {
        let along = f32::from(index) * 20.0 / f32::from(points - 1);
        path.line_to(Point::new(x + 10.0 + along, TOP));
    }
    path.line_to(Point::new(x + 30.0, end));
    path.close();
    path
}

fn line(from: Point, to: Point) -> Path {
    let mut path = Path::new();
    path.move_to(from);
    path.line_to(to);
    path
}

fn far_draws(scope: &mut DrawScopeDefault) {
    let scope: &mut dyn DrawScope = scope;
    let paint = || Brush::solid(FOREGROUND_COLOR);
    scope.draw_path(&column(0.0, 4, FARTHER), paint(), DrawStyle::Fill);
    scope.draw_path(&column(CELL, 1100, FAR), paint(), DrawStyle::Fill);
    scope.clip_path(&column(2.0 * CELL, 4, FAR), &mut |scope| {
        scope.draw_rect_at(
            Rect {
                x: 2.0 * CELL,
                y: 0.0,
                width: CELL,
                height: CELL,
            },
            paint(),
        );
    });
    let wide = Stroke {
        cap: StrokeCap::Round,
        join: StrokeJoin::Round,
        ..Stroke::new(8.0)
    };
    let middle = |index: f32| Point::new((index + 0.5) * CELL, TOP);
    let below = |index: f32| Point::new((index + 0.5) * CELL, FARTHER);
    scope.draw_path(
        &line(middle(3.0), Point::new(middle(3.0).x, FAR)),
        paint(),
        DrawStyle::Stroke(wide),
    );
    let mut turning = line(Point::new(4.0 * CELL, TOP), middle(4.0));
    turning.line_to(below(4.0));
    scope.draw_path(&turning, paint(), DrawStyle::Stroke(Stroke::new(8.0)));
    scope.draw_path(
        &line(middle(5.0), below(5.0)),
        paint(),
        DrawStyle::DashedStroke(Stroke::new(8.0), DashPathEffect::new(&[8.0, 8.0], 0.0)),
    );
    scope.draw_path(
        &column(6.0 * CELL, 4, f32::INFINITY),
        paint(),
        DrawStyle::Fill,
    );
}

pub(super) fn far_path_fixture() -> RenderFixture {
    let size = Size::new(CELL * 7.0, CELL);
    let behind = [DrawCommand::Behind(Rc::new(far_draws))];
    build_fixture_with(WIDTH, HEIGHT, |store, root| {
        draw_command_items(
            store,
            root,
            (NodeId(1), size),
            &behind,
            DrawPlacement::Behind,
            PrimitivePhase::BeforeChildren,
        )
    })
}

pub(super) fn assert_far_path_frame(pixels: &[u8], width: u32, height: u32) {
    assert_eq!((width, height), (WIDTH, HEIGHT), "the frame of the cells");
    let background = sample_pixel(pixels, width, 2, 2);
    let cells = [
        "a far fill",
        "a far fill of many points",
        "a clip to a far path",
        "a far line",
        "a far stroke with a corner",
        "a far line of dashes",
        "a fill with an infinite end",
    ];
    for (x, what) in (20..).step_by(SIDE as usize).zip(cells) {
        let drawn = what != "a fill with an infinite end";
        let dashed = what == "a far line of dashes";
        for (y, inside) in [
            (10, false),
            (24, drawn),
            (32, drawn && !dashed),
            (38, drawn),
        ] {
            assert_pixel_matches_background(pixels, width, background, x, y, !inside, what);
        }
        let beside = x + 14;
        assert_pixel_matches_background(pixels, width, background, beside, 34, true, what);
    }
}
