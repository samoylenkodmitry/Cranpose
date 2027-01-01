// The two pictures of the color panel from which a finger picks: the grid and
// the spectrum.

use std::{cell::Cell, rc::Rc};

use cranpose_core::remember;
use cranpose_macros::composable;
use cranpose_ui::{
    Modifier, Point, Size, UiString,
    widgets::{Box, BoxSpec},
};
use cranpose_ui_graphics::{
    Brush, Color, CornerRadii, DrawScope, GraphicsLayer, LayerShape, Rect, RoundedCornerShape,
    Stroke, TileMode,
};

use super::{
    color_space::{
        COLUMNS, FADE, GRID, ROWS, SpectrumPlace, color_of, hex_code, hue_color, rgb_of,
    },
    finger::follow_finger,
};

// The iOS 27.2 panel, measured on the simulator at 3x. A sheet that floats
// draws its content at 0.96 of its size; these are the sizes before that.
pub(super) const HEIGHT: f32 = 308.0;
const CORNER: f32 = 14.0;
const FRAME: f32 = 2.8;
const FRAME_CORNER: f32 = 1.5;
const RING_RADIUS: f32 = 14.7;
const RING_WIDTH: f32 = 3.1;

// Runs `at` with each place of a finger on the plane, as shares of its size.
#[composable(no_skip)]
fn follow_place(at: Rc<dyn Fn(Point)>) -> Modifier {
    follow_finger(Rc::new(move |_, finger: Point, size: Size| {
        at(Point::new(
            (finger.x / size.width.max(1.0)).clamp(0.0, 1.0),
            (finger.y / size.height.max(1.0)).clamp(0.0, 1.0),
        ));
        true
    }))
}

fn plane() -> Modifier {
    Modifier::empty().fill_max_width().height(HEIGHT)
}

// A reader hears the picked color; the sliders are how a reader changes it.
#[composable(no_skip)]
fn named(color: Color) -> Modifier {
    let label = UiString::Color.resolve();
    Modifier::empty().semantics(move |config| {
        config.content_description = Some(label.clone());
        config.state_description = Some(hex_code(color));
    })
}

fn rounded() -> Modifier {
    Modifier::empty().graphics_layer(|| GraphicsLayer {
        shape: LayerShape::Rounded(RoundedCornerShape::uniform(CORNER)),
        clip: true,
        ..GraphicsLayer::default()
    })
}

#[composable(no_skip)]
pub(super) fn ColorGrid(color: Color, on_pick: Rc<dyn Fn(Color)>) {
    let finger = follow_place(Rc::new(move |place: Point| {
        let column = cell_at(place.x, COLUMNS);
        let row = cell_at(place.y, ROWS);
        on_pick(color_of(GRID[row][column]));
    }));
    let picked = rgb_of(color);
    Box(
        plane()
            .then(finger)
            .then(named(color))
            .draw_with_content(move |scope| {
                scope.draw_content();
                draw_frame(scope, picked);
            }),
        BoxSpec::default(),
        || {
            Box(
                plane().then(rounded()).draw_behind(draw_cells),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

// The cell of `count` in a row at `share` of the way.
fn cell_at(share: f32, count: usize) -> usize {
    let at = share * count as f32;
    (1..count).take_while(|edge| *edge as f32 <= at).count()
}

fn cell(size: Size, row: usize, column: usize) -> Rect {
    let (width, height) = (size.width / COLUMNS as f32, size.height / ROWS as f32);
    Rect {
        x: column as f32 * width,
        y: row as f32 * height,
        width,
        height,
    }
}

fn draw_cells(scope: &mut dyn DrawScope) {
    let size = scope.size();
    for (row, colors) in GRID.iter().enumerate() {
        for (column, &rgb) in colors.iter().enumerate() {
            scope.draw_rect_at(cell(size, row, column), Brush::solid(color_of(rgb)));
        }
    }
}

// The white frame around the cell that holds the color `picked`.
fn draw_frame(scope: &mut dyn DrawScope, picked: u32) {
    let size = scope.size();
    for (row, colors) in GRID.iter().enumerate() {
        if let Some(column) = colors.iter().position(|&rgb| rgb == picked) {
            scope.draw_round_rect_at_stroked(
                cell(size, row, column),
                Brush::solid(Color::WHITE),
                CornerRadii::uniform(FRAME_CORNER),
                Stroke::new(FRAME),
            );
            return;
        }
    }
}

#[composable(no_skip)]
pub(super) fn ColorSpectrum(color: Color, on_pick: Rc<dyn Fn(Color)>) {
    // A place on the white or the black end has no hue of its own, so the ring
    // stays with the finger as long as its color does.
    let touched = remember(|| Rc::new(Cell::new(None::<(Color, SpectrumPlace)>))).with(Rc::clone);
    let place = touched
        .get()
        .filter(|(picked, _)| rgb_of(*picked) == rgb_of(color))
        .map_or_else(|| SpectrumPlace::of(color), |(_, place)| place);
    let finger = follow_place(Rc::new(move |at: Point| {
        let place = SpectrumPlace {
            hue: at.y,
            shade: at.x,
        };
        let color = place.color();
        touched.set(Some((color, place)));
        on_pick(color);
    }));
    let brushes = remember(|| Rc::new(SpectrumBrushes::new())).with(Rc::clone);
    let solid = color.with_alpha(1.0);
    Box(
        plane()
            .then(finger)
            .then(named(color))
            .draw_with_content(move |scope| {
                scope.draw_content();
                let size = scope.size();
                let at = Point::new(place.shade * size.width, place.hue * size.height);
                scope.draw_circle(Brush::solid(Color::WHITE), at, RING_RADIUS);
                scope.draw_circle(Brush::solid(solid), at, RING_RADIUS - RING_WIDTH);
            }),
        BoxSpec::default(),
        move || {
            let brushes = Rc::clone(&brushes);
            Box(
                plane()
                    .then(rounded())
                    .draw_behind(move |scope| brushes.draw(scope)),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

// The stops of the spectrum's three layers: the hues from top to bottom, white
// that fades to the middle line and black that comes after it.
struct SpectrumBrushes {
    hues: Vec<(f32, Color)>,
    white: Vec<(f32, Color)>,
    black: Vec<(f32, Color)>,
}

impl SpectrumBrushes {
    fn new() -> Self {
        let hues = (0_u8..=24)
            .map(|step| f32::from(step) / 24.0)
            .map(|hue| (hue, hue_color(hue)));
        let fade = |color: Color, share: fn(f32) -> f32| {
            FADE.iter()
                .zip(0_u8..)
                .map(|(&kept, step)| (f32::from(step) / 8.0, color.with_alpha(share(kept))))
                .collect()
        };
        Self {
            hues: hues.collect(),
            white: fade(Color::WHITE, |kept| kept),
            black: fade(Color::BLACK, |kept| 1.0 - kept),
        }
    }

    fn draw(&self, scope: &mut dyn DrawScope) {
        let Size { width, height } = scope.size();
        let half = width * 0.5;
        scope.draw_rect(Brush::linear_gradient_stops(
            self.hues.clone(),
            Point::ZERO,
            Point::new(0.0, height),
            TileMode::Clamp,
        ));
        for (stops, x) in [(&self.white, 0.0), (&self.black, half)] {
            scope.draw_rect_at(
                Rect {
                    x,
                    y: 0.0,
                    width: half,
                    height,
                },
                Brush::linear_gradient_stops(
                    stops.clone(),
                    Point::new(x, 0.0),
                    Point::new(x + half, 0.0),
                    TileMode::Clamp,
                ),
            );
        }
    }
}
