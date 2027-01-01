// A page of cards draws each kind of their shapes in one draw. The area, the
// line and the bars of a card miss the cards before it, so each joins the draw
// of its kind across the draws after that one. The page takes as many draws as
// the same shapes laid kind by kind and shows the same pixels.

use cranpose_ui::{
    text::{SpanStyle, TextUnit},
    widgets::Canvas,
};
use cranpose_ui_graphics::{Brush, DrawStyle, Path, Point, Stroke};
use support::page::*;

use crate::support;

const SIZE: [u32; 2] = [260, 236];
const COLUMNS: usize = 2;
const CARDS: usize = 6;
const POINTS: usize = 24;
const PAGE: Color = Color(0.92, 0.93, 0.95, 1.0);
const LINE: Color = Color(0.1, 0.3, 0.8, 1.0);

// The kinds of shapes that a card holds, in the order in which it draws them.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Shadow,
    Fill,
    Area,
    Line,
    Bars,
    Label,
}

const PARTS: [Part; 6] = [
    Part::Shadow,
    Part::Fill,
    Part::Area,
    Part::Line,
    Part::Bars,
    Part::Label,
];

fn card_rect(index: usize) -> [f32; 4] {
    let (column, row) = (index % COLUMNS, index / COLUMNS);
    [
        12.0 + column as f32 * 122.0,
        12.0 + row as f32 * 74.0,
        112.0,
        60.0,
    ]
}

// The chart of card `index`: a closed area under it, or its line alone.
fn chart(index: usize, area: bool) -> Path {
    let mut path = Path::new();
    if area {
        path.move_to(Point::new(0.0, 30.0));
    }
    for step in 0..POINTS {
        let at = Point::new(
            step as f32 * 4.0,
            6.0 + ((step * 7 + index * 5) % 11) as f32 * 2.0,
        );
        if step == 0 && !area {
            path.move_to(at);
        } else {
            path.line_to(at);
        }
    }
    if area {
        path.line_to(Point::new((POINTS - 1) as f32 * 4.0, 30.0));
        path.close();
    }
    path
}

#[composable]
fn CardPart(index: usize, part: Part) {
    match part {
        Part::Shadow | Part::Fill => {}
        Part::Area => {
            Canvas(rect_modifier([8.0, 8.0, 96.0, 32.0]), move |scope| {
                let brush = Brush::vertical_gradient(
                    vec![LINE.with_alpha(0.25), LINE.with_alpha(0.0)],
                    0.0,
                    32.0,
                );
                scope.draw_path(&chart(index, true), brush, DrawStyle::Fill);
            });
        }
        Part::Line => {
            Canvas(rect_modifier([8.0, 8.0, 96.0, 32.0]), move |scope| {
                scope.draw_path(
                    &chart(index, false),
                    Brush::solid(LINE),
                    DrawStyle::Stroke(Stroke::new(1.5)),
                );
            });
        }
        Part::Bars => {
            for bar in 0..3 {
                Box(
                    rect_modifier([8.0 + bar as f32 * 20.0, 44.0, 16.0, 6.0])
                        .background(Color(0.8, 0.2, 0.3, 1.0)),
                    BoxSpec::default(),
                    || {},
                );
            }
        }
        Part::Label => {
            Text(
                "card",
                rect_modifier([72.0, 42.0, 36.0, 12.0]),
                TextStyle::from_span_style(SpanStyle {
                    color: Some(Color(0.05, 0.05, 0.1, 1.0)),
                    font_size: TextUnit::Sp(10.0),
                    ..Default::default()
                }),
            );
        }
    }
}

// Card `index` with those of its kinds of shapes that `parts` holds.
#[composable]
fn Card(index: usize, parts: &'static [Part]) {
    let mut modifier = rect_modifier(card_rect(index));
    if parts.contains(&Part::Shadow) {
        modifier = modifier.shadow(3.0);
    }
    if parts.contains(&Part::Fill) {
        modifier = modifier.background(Color::WHITE);
    }
    Box(modifier, BoxSpec::default(), move || {
        for part in parts {
            CardPart(index, *part);
        }
    });
}

#[composable]
fn CardByCard() {
    FramePage(SIZE[0], SIZE[1], PAGE, || {
        for index in 0..CARDS {
            Card(index, &PARTS);
        }
    });
}

#[composable]
fn KindByKind() {
    FramePage(SIZE[0], SIZE[1], PAGE, || {
        for part in &PARTS {
            for index in 0..CARDS {
                Card(index, std::slice::from_ref(part));
            }
        }
    });
}

// The limits of a device whose run tables bind as storage buffers, and of one
// that binds them as the uniform blocks of WebGL.
fn device_limits() -> [wgpu::Limits; 2] {
    [
        wgpu::Limits::downlevel_defaults(),
        wgpu::Limits::downlevel_webgl2_defaults(),
    ]
}

#[test]
fn cards_draw_each_kind_of_their_shapes_in_one_draw() {
    for limits in device_limits() {
        let frame = |page: fn()| {
            let (_lock, mut shell) =
                support::app_shell_with_limits(page, SIZE[0], SIZE[1], limits.clone())?;
            Some(support::warm_shell_frame(&mut shell, SIZE[0], SIZE[1]))
        };
        let (Some((cards, stats)), Some((kinds, kind_stats))) =
            (frame(CardByCard), frame(KindByKind))
        else {
            return;
        };
        let differing = support::differing_pixels(SIZE[0], &cards.pixels, &kinds.pixels);
        assert!(
            differing.is_empty(),
            "the cards draw as their shapes laid kind by kind: {}",
            support::describe_differing(&differing)
        );
        assert_eq!(
            (stats.draw_calls, stats.shape_passes, stats.depth_passes),
            (
                kind_stats.draw_calls,
                kind_stats.shape_passes,
                kind_stats.depth_passes
            ),
            "each shape of a card joins the shapes of its kind: {stats:?}"
        );
    }
}
