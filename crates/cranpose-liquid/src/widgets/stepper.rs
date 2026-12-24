use std::{
    cell::Cell,
    iter::{repeat, repeat_n},
    ops::RangeInclusive,
    rc::Rc,
    time::Duration,
};

use cranpose_core::{LaunchedEffect, delay, remember, rememberUpdatedState};
use cranpose_macros::composable;
use cranpose_ui::{
    DrawScope, Indication, Modifier, MutableInteractionSource, Point, SemanticsConfiguration,
    SemanticsWidgetRole, Size, rememberMutableInteractionSource,
    widgets::{Box, BoxSpec, Row, RowSpec},
};
use cranpose_ui_graphics::{Brush, Color, CornerRadii, Rect, Stroke, StrokeCap};

use crate::theme::liquid_colors;

// The iOS 27 stepper, measured on the simulator at 3x: a 93 by 32 capsule
// split by a 1 point rule 24 points tall, a minus and a plus 40/3 points
// long and 5/3 points thick, each a little left of its half's center.
const WIDTH: f32 = 93.0;
const HEIGHT: f32 = 32.0;
const RULE_WIDTH: f32 = 1.0;
const RULE_INSET: f32 = 4.0;
const GLYPH_LENGTH: f32 = 40.0 / 3.0;
const GLYPH_STROKE: f32 = 5.0 / 3.0;
const MINUS_CENTER_X: f32 = 23.0;
const PLUS_CENTER_X: f32 = 209.0 / 3.0;
const GLYPH_CENTER_Y: f32 = 16.0;
// A held half steps every half second, and every fifth of a second after the
// fifth step. It adds no step when the finger lifts.
const REPEAT: Duration = Duration::from_millis(500);
const FAST_REPEAT: Duration = Duration::from_millis(200);
const SLOW_STEPS: usize = 5;

// The capsule's fill, fitted over the checkerboard: a dark gray at 8.6% that
// shades a light screen, and a light gray at 7.7% that lifts a dark one.
const FILL_LIGHT: Color = Color::from_rgba_u8(58, 58, 71, 22);
const FILL_DARK: Color = Color::from_rgba_u8(231, 231, 241, 20);

// The fill of a pressed half in place of the capsule's. Native darkens the half
// by 20 levels on a light screen and by 16.5 on a dark one. That leaves a dark
// screen a little darker than around the stepper.
const PRESSED_LIGHT: Color = Color::from_rgba_u8(0, 0, 0, 37);
const PRESSED_DARK: Color = Color::from_rgba_u8(17, 17, 17, 20);

/// A pair of buttons that lower and raise `value` by `step` within `range`.
/// `value` is owned by the caller; `on_change` receives the requested new
/// value. A button whose step would leave `range` is disabled and dims, and
/// readers hear "Decrement" and "Increment" with the value. A button steps when
/// the finger lifts. A held one steps every half second instead, and faster after
/// the fifth step.
///
/// UIKit's `UIStepper` and SwiftUI's `Stepper`.
#[composable]
pub fn LiquidStepper(
    modifier: Modifier,
    value: f32,
    range: RangeInclusive<f32>,
    step: f32,
    on_change: impl Fn(f32) + 'static,
) {
    let on_change: Rc<dyn Fn(f32)> = Rc::new(on_change);
    let (low, high) = (*range.start(), *range.end());
    StepperCapsule(
        modifier,
        [
            StepperButton {
                label: cranpose_ui::UiString::Decrement.resolve(),
                state: format!("{value}"),
                target: (value > low).then_some((value - step).max(low)),
                glyph: Glyph::Minus,
            },
            StepperButton {
                label: cranpose_ui::UiString::Increment.resolve(),
                state: format!("{value}"),
                target: (value < high).then_some((value + step).min(high)),
                glyph: Glyph::Plus,
            },
        ],
        on_change,
    );
}

// The capsule with its rule and its two halves.
#[composable(no_skip)]
fn StepperCapsule(modifier: Modifier, buttons: [StepperButton; 2], on_change: Rc<dyn Fn(f32)>) {
    let colors = liquid_colors();
    let rule = colors.tertiary_label;
    let fills = if colors.is_dark {
        [FILL_DARK, PRESSED_DARK]
    } else {
        [FILL_LIGHT, PRESSED_LIGHT]
    };
    let interactions = [
        rememberMutableInteractionSource(),
        rememberMutableInteractionSource(),
    ];
    let pressed = [
        interactions[0].collectIsPressedAsState(),
        interactions[1].collectIsPressedAsState(),
    ];
    let enabled = [buttons[0].target.is_some(), buttons[1].target.is_some()];
    let capsule = modifier
        .size(Size::new(WIDTH, HEIGHT))
        .draw_behind(move |scope| {
            // A half that reaches its bound under the finger shows no press.
            let pressed = [0, 1].map(|half| enabled[half] && pressed[half].get());
            draw_fill(scope, pressed, fills);
            scope.draw_rect_at(
                Rect {
                    x: (WIDTH - RULE_WIDTH) * 0.5,
                    y: RULE_INSET,
                    width: RULE_WIDTH,
                    height: HEIGHT - 2.0 * RULE_INSET,
                },
                Brush::solid(rule),
            );
        });
    Row(capsule, RowSpec::default(), move || {
        for (button, interaction) in buttons.iter().zip(&interactions) {
            StepperHalf(button.clone(), *interaction, Rc::clone(&on_change));
        }
    });
}

// The capsule in one piece, or its halves while one of them is pressed.
// `fills` holds the color of the capsule and that of a pressed half.
fn draw_fill(scope: &mut dyn DrawScope, pressed: [bool; 2], fills: [Color; 2]) {
    let radius = HEIGHT * 0.5;
    if pressed == [false, false] {
        scope.draw_round_rect(Brush::solid(fills[0]), CornerRadii::uniform(radius));
        return;
    }
    for (half, pressed) in pressed.into_iter().enumerate() {
        let fill = fills[usize::from(pressed)];
        let (left, right) = if half == 0 {
            (radius, 0.0)
        } else {
            (0.0, radius)
        };
        scope.draw_round_rect_at(
            Rect {
                x: half as f32 * WIDTH * 0.5,
                y: 0.0,
                width: WIDTH * 0.5,
                height: HEIGHT,
            },
            Brush::solid(fill),
            CornerRadii {
                top_left: left,
                top_right: right,
                bottom_right: right,
                bottom_left: left,
            },
        );
    }
}

#[derive(Clone, Copy)]
enum Glyph {
    Minus,
    Plus,
}

// One half of the stepper: its reader label and the value it reads with,
// the value it sets, or `None` while the bound disables it.
#[derive(Clone)]
struct StepperButton {
    label: String,
    state: String,
    target: Option<f32>,
    glyph: Glyph,
}

// One half: its glyph, its click, its steps while it is held and its reader
// node.
#[composable(no_skip)]
fn StepperHalf(
    button: StepperButton,
    interaction: MutableInteractionSource,
    on_change: Rc<dyn Fn(f32)>,
) {
    let StepperButton {
        label,
        state,
        target,
        glyph,
    } = button;
    let colors = liquid_colors();
    let color = if target.is_some() {
        colors.label
    } else {
        colors.tertiary_label
    };
    let held = target.is_some() && interaction.collectIsPressedAsState().get();
    let repeated = remember(|| Rc::new(Cell::new(false))).with(Rc::clone);
    let step = rememberUpdatedState((target, Rc::clone(&on_change)));
    let steps = Rc::clone(&repeated);
    LaunchedEffect(held, async move |_| {
        steps.set(false);
        if held {
            for interval in repeat_n(REPEAT, SLOW_STEPS).chain(repeat(FAST_REPEAT)) {
                delay(interval).await;
                if let (Some(target), on_change) = step.get() {
                    steps.set(true);
                    on_change(target);
                }
            }
        }
    });
    let mut half = Modifier::empty()
        .size(Size::new(WIDTH * 0.5, HEIGHT))
        .draw_behind(move |scope| draw_glyph(scope, glyph, color));
    if let Some(target) = target {
        half = half
            .press_interaction_source(interaction)
            .clickable_with_indication(Indication::NONE, move |_| {
                if !repeated.take() {
                    on_change(target);
                }
            });
    }
    let half = half.semantics(move |config: &mut SemanticsConfiguration| {
        config.role = Some(SemanticsWidgetRole::Button);
        config.content_description = Some(label.clone());
        config.state_description = Some(state.clone());
        config.enabled = target.is_some();
    });
    Box(half, BoxSpec::default(), || {});
}

fn draw_glyph(scope: &mut dyn DrawScope, glyph: Glyph, color: Color) {
    let center_x = match glyph {
        Glyph::Minus => MINUS_CENTER_X,
        Glyph::Plus => PLUS_CENTER_X - WIDTH * 0.5,
    };
    let stroke = Stroke::new(GLYPH_STROKE).with_cap(StrokeCap::Butt);
    let half_length = GLYPH_LENGTH * 0.5;
    scope.draw_line(
        Brush::solid(color),
        Point::new(center_x - half_length, GLYPH_CENTER_Y),
        Point::new(center_x + half_length, GLYPH_CENTER_Y),
        stroke,
    );
    if matches!(glyph, Glyph::Plus) {
        scope.draw_line(
            Brush::solid(color),
            Point::new(center_x, GLYPH_CENTER_Y - half_length),
            Point::new(center_x, GLYPH_CENTER_Y + half_length),
            stroke,
        );
    }
}
