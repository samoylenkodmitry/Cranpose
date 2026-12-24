// The slab under the plate with a brass rail and a china knob that winds
// the wall. A tap brings the knob to the pointer, and a drag along the rail
// takes it there and on, in any copy: the knob follows the pointer along the
// rail as it lay on the window when it was pressed, so the wall may turn away
// under the pointer while it winds. A drag across the rail is a fall that
// began here, so it is left to the wall.

use std::rc::Rc;

use cranpose_core::{remember, MutableState, SideEffect};
use cranpose_foundation::{
    ProgressBarRangeInfo, SemanticsConfiguration, SemanticsSetProgress, DRAG_THRESHOLD,
};
use cranpose_ui::{
    composable, Box, BoxSpec, Brush, Color, CornerRadii, DrawScope, Key, KeyEvent, KeyEventType,
    Modifier, Point, PointerEventKind, PointerId, PointerInputScope, Rect, SemanticsRequester,
    Size, Stroke, Text,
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
    let told = remember(SemanticsRequester::new).with(Clone::clone);
    TellWind(wind, told.clone());
    Box(
        Modifier::empty()
            .absolute_offset(rail.x, rail.y)
            .size(Size::new(rail.width, rail.height))
            .semantics_requester(&told)
            .semantics(move |config| {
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

// Lets a screen reader hear each new place of the knob, which the rail only
// draws.
#[composable(no_skip)]
fn TellWind(wind: MutableState<f32>, told: SemanticsRequester) {
    let _: f32 = wind.get();
    SideEffect(move || told.invalidate());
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

// A press on the rail.
struct Grip {
    pointer: PointerId,
    // The wind when it began, and where it lies on the wall and the window.
    wind: f32,
    at: Point,
    pressed: Point,
    // The wind that the knob was taken at, once the pointer went along the
    // rail.
    taken: Option<f32>,
}

impl Hold {
    // How far the pointer went from its press to `now`, in rails along the
    // rail and across it.
    fn moved(&self, grip: &Grip, now: Point) -> Point {
        let Some(origin) = self.origin.get() else {
            return Point::ZERO;
        };
        let shown = Point::new(grip.pressed.x - origin.x, grip.pressed.y - origin.y);
        let along = self.copies.step_right(grip.wind, grip.at, shown);
        let rail = (along.x * along.x + along.y * along.y).max(1.0e-9) * self.travel;
        let (x, y) = (now.x - grip.pressed.x, now.y - grip.pressed.y);
        Point::new(
            (x * along.x + y * along.y) / rail,
            (y * along.x - x * along.y) / rail,
        )
    }

    // The wind with the knob at the press. A press on the knob leaves it
    // where it is.
    fn taken(&self, grip: &Grip) -> f32 {
        let place = (grip.at.x - self.rail.x - self.rail.height * 0.5) / self.travel;
        if (place - grip.wind / MOST_WIND).abs() * self.travel > self.rail.height * 0.5 {
            settled(place * MOST_WIND)
        } else {
            grip.wind
        }
    }
}

async fn slide(scope: PointerInputScope, hold: Hold, wind: MutableState<f32>) {
    scope
        .await_pointer_event_scope(|scope| async move {
            let mut grip: Option<Grip> = None;
            loop {
                let event = scope.await_pointer_event().await;
                if event.kind == PointerEventKind::Down && grip.is_none() {
                    grip = Some(Grip {
                        pointer: event.id,
                        wind: wind.get_non_reactive(),
                        at: Point::new(
                            hold.rail.x + event.position.x,
                            hold.rail.y + event.position.y,
                        ),
                        pressed: event.global_position,
                        taken: None,
                    });
                    continue;
                }
                let Some(pressed) = grip.as_mut().filter(|grip| grip.pointer == event.id) else {
                    continue;
                };
                match event.kind {
                    PointerEventKind::Move => {
                        let (now, from) = (event.global_position, pressed.pressed);
                        let moved = hold.moved(pressed, now);
                        let far = (now.x - from.x).hypot(now.y - from.y) > DRAG_THRESHOLD;
                        if pressed.taken.is_none() && far {
                            if moved.y.abs() > moved.x.abs() {
                                grip = None;
                                continue;
                            }
                            pressed.taken = Some(hold.taken(pressed));
                        }
                        if let Some(taken) = pressed.taken {
                            wind.set(settled(taken + moved.x * MOST_WIND));
                            event.consume();
                        }
                    }
                    PointerEventKind::Up => {
                        if pressed.taken.is_none() {
                            wind.set(hold.taken(pressed));
                        }
                        grip = None;
                        event.consume();
                    }
                    PointerEventKind::Cancel => grip = None,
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
