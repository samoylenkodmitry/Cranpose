// The slab under the plate with a brass rail and a china knob that winds
// the wall. A press takes hold of the knob in any copy: the knob follows
// the pointer along the rail as it lay on the window when it was pressed,
// so the wall may turn away under the pointer while it winds.

use std::rc::Rc;

use cranpose_core::MutableState;
use cranpose_foundation::{ProgressBarRangeInfo, SemanticsConfiguration, SemanticsSetProgress};
use cranpose_ui::{
    composable, Box, BoxSpec, Brush, Color, CornerRadii, DrawScope, Key, KeyEvent, KeyEventType,
    Modifier, Point, PointerEventKind, PointerId, PointerInputScope, Rect, Size, Stroke, Text,
};

use super::{
    copies::Copies,
    gallery::Gallery,
    lettering::{lettering, COBALT},
    picture_lamp::brass,
    plan::WallPlan,
    slab::{Slab, SlabKind},
    spiral::MOST_WIND,
    stage::StageOrigin,
};

// How near a whole number the wind settles on it.
const SETTLE: f32 = 0.035;
const KEY_STEP: f32 = 0.1;

fn settled(wind: f32) -> f32 {
    let wind = wind.clamp(0.0, MOST_WIND);
    if (wind - wind.round()).abs() < SETTLE {
        wind.round()
    } else {
        wind
    }
}

#[composable(no_skip)]
pub(super) fn WindSlider(
    plan: WallPlan,
    gallery: Gallery,
    wind: MutableState<f32>,
    (copies, origin): (Rc<Copies>, StageOrigin),
) {
    let slab = plan.slider;
    // The slab's parts are sized by its height, on a short slab by its
    // width.
    let tall = slab.height.min(slab.width / 7.6);
    let inset = 0.5 * (slab.height - tall);
    Slab(SlabKind::WindSlider, plan, gallery, || {});
    Text(
        "Wind the wall",
        Modifier::empty().absolute_offset(slab.x + 0.72 * tall, slab.y + inset + 0.27 * tall),
        lettering(0.38 * tall, COBALT),
    );
    let rail = Rect {
        x: slab.x + 3.9 * tall,
        y: slab.y + inset + 0.14 * tall,
        width: slab.width - 4.52 * tall,
        height: 0.72 * tall,
    };
    let travel = rail.width - rail.height;
    Box(
        Modifier::empty()
            .absolute_offset(rail.x, rail.y)
            .size(Size::new(rail.width, rail.height))
            .stable_semantics(move |config| {
                slider_semantics(config, wind.get_non_reactive(), wind);
            })
            .focusable()
            .on_key_event(move |event| take_key(event, wind))
            .pointer_input((), move |scope: PointerInputScope| {
                let hold = Hold {
                    copies: Rc::clone(&copies),
                    origin: origin.clone(),
                    rail,
                    travel,
                };
                async move { slide(scope, hold, wind).await }
            })
            .draw_behind(move |scope| {
                rail_face(scope, tall);
                let share = wind.get() / MOST_WIND;
                let middle = Point::new(
                    rail.height * 0.5 + travel * share,
                    scope.size().height * 0.5,
                );
                knob(scope, middle, 0.25 * tall);
            }),
        BoxSpec::default(),
        || {},
    );
}

fn slider_semantics(config: &mut SemanticsConfiguration, value: f32, wind: MutableState<f32>) {
    config.content_description = Some("Wind the wall".to_owned());
    config.progress = Some(ProgressBarRangeInfo::new(value, 0.0, MOST_WIND, 0));
    config.set_progress = Some(SemanticsSetProgress::new(move |next: f32| {
        wind.set(settled(next));
        true
    }));
}

fn take_key(event: &KeyEvent, wind: MutableState<f32>) -> bool {
    let step = match event.key() {
        Key::DirectionRight => KEY_STEP,
        Key::DirectionLeft => -KEY_STEP,
        _ => return false,
    };
    if event.type_() == KeyEventType::KeyDown {
        wind.set(settled(wind.get_non_reactive() + step));
    }
    true
}

// What a press on the rail needs to follow the pointer.
struct Hold {
    copies: Rc<Copies>,
    origin: StageOrigin,
    rail: Rect,
    travel: f32,
}

// The knob's place when it was pressed.
struct Grip {
    pointer: PointerId,
    wind: f32,
    at: Point,
    pressed: Point,
}

impl Hold {
    // The wind when the pointer went from its press to `now`.
    fn wind(&self, grip: &Grip, now: Point) -> f32 {
        let Some(origin) = self.origin.get() else {
            return grip.wind;
        };
        let shown = Point::new(grip.pressed.x - origin.x, grip.pressed.y - origin.y);
        let along = self.copies.step_right(grip.wind, grip.at, shown);
        let squared = (along.x * along.x + along.y * along.y).max(1.0e-9);
        let moved = (now.x - grip.pressed.x) * along.x + (now.y - grip.pressed.y) * along.y;
        settled(grip.wind + moved / squared / self.travel * MOST_WIND)
    }
}

async fn slide(scope: PointerInputScope, hold: Hold, wind: MutableState<f32>) {
    scope
        .await_pointer_event_scope(|scope| async move {
            let mut grip: Option<Grip> = None;
            loop {
                let event = scope.await_pointer_event().await;
                match event.kind {
                    PointerEventKind::Down if grip.is_none() => {
                        let knob = event.position.x - hold.rail.height * 0.5;
                        let near = (knob / hold.travel * MOST_WIND - wind.get_non_reactive()).abs();
                        // A press away from the knob brings it there.
                        if near * hold.travel / MOST_WIND > hold.rail.height * 0.5 {
                            wind.set(settled(knob / hold.travel * MOST_WIND));
                        }
                        grip = Some(Grip {
                            pointer: event.id,
                            wind: wind.get_non_reactive(),
                            at: Point::new(
                                hold.rail.x + event.position.x,
                                hold.rail.y + event.position.y,
                            ),
                            pressed: event.global_position,
                        });
                        event.consume();
                    }
                    PointerEventKind::Move => {
                        if let Some(grip) = grip.as_ref().filter(|grip| grip.pointer == event.id) {
                            wind.set(hold.wind(grip, event.global_position));
                            event.consume();
                        }
                    }
                    PointerEventKind::Up | PointerEventKind::Cancel
                        if grip.as_ref().is_some_and(|grip| grip.pointer == event.id) =>
                    {
                        grip = None;
                        event.consume();
                    }
                    _ => {}
                }
            }
        })
        .await;
}

fn rail_face(scope: &mut dyn DrawScope, unit: f32) {
    let size = scope.size();
    let tall = 0.13 * unit;
    let ends = 0.12 * unit;
    let bar = Rect {
        x: ends,
        y: (size.height - tall) * 0.5,
        width: size.width - 2.0 * ends,
        height: tall,
    };
    scope.draw_round_rect_at(
        Rect {
            x: bar.x + 0.02 * unit,
            y: bar.y + 0.05 * unit,
            ..bar
        },
        Brush::solid(Color(0.12, 0.12, 0.16, 0.38)),
        CornerRadii::uniform(0.5 * tall),
    );
    scope.draw_round_rect_at(bar, brass(tall), CornerRadii::uniform(0.5 * tall));
    // A notch at each whole number.
    for stop in [0.0, 0.5, 1.0] {
        let x = size.height * 0.5 + (size.width - size.height) * stop;
        scope.draw_line(
            Brush::solid(Color(0.30, 0.18, 0.05, 0.85)),
            Point::new(x, bar.y + 0.2 * tall),
            Point::new(x, bar.y + 0.8 * tall),
            Stroke::new(0.02 * unit),
        );
    }
}

fn knob(scope: &mut dyn DrawScope, middle: Point, radius: f32) {
    for (reach, alpha) in [(1.26, 0.10), (1.14, 0.16), (1.04, 0.22)] {
        scope.draw_circle(
            Brush::solid(Color(0.08, 0.08, 0.14, alpha)),
            Point::new(middle.x + 0.13 * radius, middle.y + 0.20 * radius),
            reach * radius,
        );
    }
    scope.draw_circle(
        Brush::radial_gradient(
            vec![
                Color::WHITE,
                Color(0.95, 0.95, 0.94, 1.0),
                Color(0.72, 0.76, 0.83, 1.0),
            ],
            Point::new(middle.x - 0.34 * radius, middle.y - 0.38 * radius),
            1.55 * radius,
        ),
        middle,
        radius,
    );
    for (reach, width) in [(0.80, 0.11), (0.62, 0.05)] {
        scope.draw_circle_stroked(
            Brush::solid(Color(COBALT.0, COBALT.1, COBALT.2, 0.85)),
            middle,
            reach * radius,
            Stroke::new(width * radius),
        );
    }
    scope.draw_circle(
        Brush::solid(Color(1.0, 1.0, 1.0, 0.9)),
        Point::new(middle.x - 0.30 * radius, middle.y - 0.34 * radius),
        0.13 * radius,
    );
}
