// The sliders of the color panel: a track that shows what each value gives, a
// ring over the color and a field with the number.

use std::{cell::Cell, rc::Rc};

use cranpose_core::remember;
use cranpose_macros::composable;
use cranpose_ui::{
    Modifier, Point, ProgressBarRangeInfo, SemanticsSetProgress, Size,
    widgets::{Box, BoxSpec, BoxWithConstraints, BoxWithConstraintsScope},
};
use cranpose_ui_graphics::{
    Brush, Color, CornerRadii, DrawScope, GraphicsLayer, LayerShape, Rect, RoundedCornerShape,
    TileMode,
};

use super::finger::{Touch, follow_finger};

// The iOS 27.2 panel's, before a floating sheet draws them at 0.96.
const TRACK_HEIGHT: f32 = 34.0;
const RADIUS: f32 = TRACK_HEIGHT * 0.5;
const RING_WIDTH: f32 = 3.1;
const SHADOW_BLUR: f32 = 10.0;
const SHADOW_ALPHA: f32 = 0.12;
// How far beside the ring a finger still takes it.
const REACH: f32 = 8.0;
const SQUARE: f32 = 12.0;
const CHECKER: Color = Color(217.0 / 255.0, 217.0 / 255.0, 217.0 / 255.0, 1.0);

// What lies on a track from its least value to its largest.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Track {
    pub(super) from: Color,
    pub(super) to: Color,
}

impl Track {
    fn draw(self, scope: &mut dyn DrawScope) {
        let Size { width, height } = scope.size();
        if self.from.a() < 1.0 {
            draw_checkerboard(scope);
        }
        scope.draw_round_rect(
            Brush::linear_gradient_with_tile_mode(
                vec![self.from, self.to],
                Point::ZERO,
                Point::new(width, 0.0),
                TileMode::Clamp,
            ),
            CornerRadii::uniform(height * 0.5),
        );
    }
}

fn draw_checkerboard(scope: &mut dyn DrawScope) {
    let Size { width, height } = scope.size();
    let edges = |end: f32| {
        (0_u16..)
            .map(|step| (step, f32::from(step) * SQUARE))
            .take_while(move |(_, edge)| *edge < end)
    };
    for (row, y) in edges(height) {
        for (_, x) in edges(width).filter(|(column, _)| column % 2 == row % 2) {
            scope.draw_rect_at(
                Rect {
                    x,
                    y,
                    width: SQUARE.min(width - x),
                    height: SQUARE.min(height - y),
                },
                Brush::solid(CHECKER),
            );
        }
    }
}

// The value from 0 to 1 of one channel, moved by the ring. `shown` is the
// color under the ring.
#[composable(no_skip)]
pub(super) fn ColorSlider(
    modifier: Modifier,
    label: String,
    track: Track,
    shown: Color,
    value: f32,
    on_change: Rc<dyn Fn(f32)>,
) {
    let value = value.clamp(0.0, 1.0);
    let announced = Rc::clone(&on_change);
    let modifier = modifier
        .height(TRACK_HEIGHT)
        .stable_semantics(move |config| {
            config.content_description = Some(label.clone());
            config.state_description = Some(format!("{:.0}%", value * 100.0));
            config.progress = Some(ProgressBarRangeInfo::new(value, 0.0, 1.0, 0));
            let announced = Rc::clone(&announced);
            config.set_progress = Some(SemanticsSetProgress::new(move |next: f32| {
                announced(next.clamp(0.0, 1.0));
                true
            }));
        });
    // Where in the ring the finger took it.
    let grip = remember(|| Rc::new(Cell::new(0.0_f32))).with(Rc::clone);
    let finger = follow_finger(Rc::new(move |touch, finger: Point, size: Size| {
        let way = (size.width - TRACK_HEIGHT).max(1.0);
        let center = RADIUS + way * value;
        if touch == Touch::Down {
            grip.set(finger.x - center);
            return grip.get().abs() <= RADIUS + REACH;
        }
        let next = ((finger.x - grip.get() - RADIUS) / way).clamp(0.0, 1.0);
        if next != value {
            on_change(next);
        }
        true
    }));
    Box(modifier.then(finger), BoxSpec::default(), move || {
        Box(
            Modifier::empty()
                .fill_max_size()
                .graphics_layer(|| GraphicsLayer {
                    shape: capsule(),
                    clip: true,
                    ..GraphicsLayer::default()
                })
                .draw_behind(move |scope| track.draw(scope)),
            BoxSpec::default(),
            || {},
        );
        BoxWithConstraints(Modifier::empty(), move |scope| {
            let way = (scope.constraints().max_width - TRACK_HEIGHT).max(0.0);
            Ring(way * value, shown);
        });
    });
}

fn capsule() -> LayerShape {
    LayerShape::Rounded(RoundedCornerShape::uniform(RADIUS))
}

#[composable]
fn Ring(x: f32, shown: Color) {
    Box(
        Modifier::empty()
            .size(Size::new(TRACK_HEIGHT, TRACK_HEIGHT))
            .graphics_layer(move || GraphicsLayer {
                translation_x: x,
                ..GraphicsLayer::default()
            })
            .drop_shadow(capsule(), |shadow| {
                shadow.radius = SHADOW_BLUR;
                shadow.alpha = SHADOW_ALPHA;
                shadow.color = Color::BLACK;
            })
            .draw_behind(move |scope| {
                let center = Point::new(RADIUS, RADIUS);
                scope.draw_circle(Brush::solid(Color::WHITE), center, RADIUS);
                scope.draw_circle(Brush::solid(shown), center, RADIUS - RING_WIDTH);
            }),
        BoxSpec::default(),
        || {},
    );
}
