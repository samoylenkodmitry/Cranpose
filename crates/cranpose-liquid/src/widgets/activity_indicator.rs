use std::f32::consts::TAU;

use cranpose_animation::{
    AnimationSpec, RepeatMode, StartOffset, infiniteRepeatable, rememberInfiniteTransition,
};
use cranpose_core::{State, derivedStateOf};
use cranpose_macros::composable;
use cranpose_ui::{
    Modifier, Point, SemanticsConfiguration, SemanticsWidgetRole, Size,
    widgets::{Box, BoxSpec},
};
use cranpose_ui_graphics::{Brush, Color, DrawScope, Stroke, StrokeCap};

use crate::theme::liquid_colors;

// The iOS 27 spinner: eight rounded spokes and a head that turns clockwise by
// half a spoke every twentieth of a second. A spoke lights up when the head
// reaches it, at 0.854 of its color. Behind the head it falls by a fifth of the
// way to the faintest share for each spoke that the head moved on.
pub(super) const SPOKES: u8 = 8;
const TURN_MILLIS: u64 = 800;
const STEPS: u8 = 16;
const FADE_STEPS: f32 = 5.0;
const FAINTEST: f32 = 0.27;

/// The two sizes of the iOS spinner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LiquidActivityIndicatorSize {
    /// 20 points across: inline with text and in buttons.
    #[default]
    Medium,
    /// 35 points across in a 37 point frame: a screen or a panel that is
    /// loading.
    Large,
}

// A spinner's frame and spokes, measured on the simulator at 3x. The large
// spinner's frame is 37 points, with its 35 point wheel at the top leading
// corner, as UIKit lays it out.
#[derive(Clone, Copy)]
pub(super) struct Wheel {
    pub(super) side: f32,
    center: f32,
    inner: f32,
    outer: f32,
    width: f32,
}

impl Wheel {
    // The wheel at `factor` times this one's size.
    pub(super) fn scaled(self, factor: f32) -> Self {
        Self {
            side: self.side * factor,
            center: self.center * factor,
            inner: self.inner * factor,
            outer: self.outer * factor,
            width: self.width * factor,
        }
    }

    // Draws the wheel turned clockwise by `turn` radians. `light` gives the
    // share of `color` for each spoke, counted clockwise from the top one.
    pub(super) fn draw(
        self,
        scope: &mut dyn DrawScope,
        color: Color,
        turn: f32,
        light: impl Fn(f32) -> f32,
    ) {
        let center = Point::new(self.center, self.center);
        let stroke = Stroke::new(self.width).with_cap(StrokeCap::Round);
        let start = self.inner + self.width * 0.5;
        let end = (self.outer - self.width * 0.5).max(start);
        for spoke in (0..SPOKES).map(f32::from) {
            let share = light(spoke);
            if share <= 0.0 {
                continue;
            }
            let angle = turn + spoke / f32::from(SPOKES) * TAU - TAU / 4.0;
            let (sin, cos) = angle.sin_cos();
            scope.draw_line(
                Brush::solid(color.with_alpha(color.a() * share)),
                Point::new(center.x + cos * start, center.y + sin * start),
                Point::new(center.x + cos * end, center.y + sin * end),
                stroke,
            );
        }
    }
}

// How many spokes the head moved on since it lit `spoke`.
pub(super) fn spokes_behind(head: f32, spoke: f32) -> f32 {
    (head - spoke).rem_euclid(f32::from(SPOKES))
}

fn light(head: f32, spoke: f32) -> f32 {
    let steps = spokes_behind(head, spoke) + 1.0;
    (1.0 - (1.0 - FAINTEST) * steps / FADE_STEPS).max(FAINTEST)
}

impl LiquidActivityIndicatorSize {
    pub(super) fn wheel(self) -> Wheel {
        match self {
            Self::Medium => Wheel {
                side: 20.0,
                center: 10.0,
                inner: 10.0 / 3.0,
                outer: 10.0,
                width: 2.5,
            },
            Self::Large => Wheel {
                side: 37.0,
                center: 17.5,
                inner: 29.0 / 6.0,
                outer: 17.5,
                width: 5.0,
            },
        }
    }
}

// The place of a turning wheel's head, in spokes. It makes a turn in
// `turn_millis` by `steps` even steps. Drawing reads it, so a wheel repaints at
// each step and not on every frame of the transition.
#[composable]
pub(super) fn rememberWheelHead(turn_millis: u64, steps: u8) -> State<f32> {
    let turn = rememberInfiniteTransition("liquid_wheel").animateFloat(
        0.0,
        f32::from(steps),
        infiniteRepeatable(
            AnimationSpec::linear(turn_millis),
            RepeatMode::Restart,
            StartOffset::default(),
        ),
        "liquid_wheel_turn",
    );
    derivedStateOf(move || turn.value().floor() * f32::from(SPOKES) / f32::from(steps))
}

/// A spinner for work whose length is unknown. `color` paints the spokes;
/// `None` takes the theme's secondary label gray, as iOS does. Readers hear
/// it as a busy progress indicator.
///
/// UIKit's `UIActivityIndicatorView` and SwiftUI's `ProgressView()`.
#[composable]
pub fn LiquidActivityIndicator(
    modifier: Modifier,
    size: LiquidActivityIndicatorSize,
    color: Option<Color>,
) {
    let color = color.unwrap_or_else(|| liquid_colors().secondary_label);
    let wheel = size.wheel();
    let head = rememberWheelHead(TURN_MILLIS, STEPS);
    Box(
        modifier
            .size(Size::new(wheel.side, wheel.side))
            .semantics(|config: &mut SemanticsConfiguration| {
                config.role = Some(SemanticsWidgetRole::ProgressBar);
            })
            .draw_behind(move |scope| {
                let head = head.get();
                wheel.draw(scope, color, 0.0, |spoke| light(head, spoke));
            }),
        BoxSpec::default(),
        || {},
    );
}
