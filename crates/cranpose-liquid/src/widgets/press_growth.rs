use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_animation::{Animatable, AnimationSpec, AnimationType, Easing, spring};
use cranpose_core::{RuntimeHandle, State, derivedStateOf, with_current_composer};
use cranpose_macros::composable;
use cranpose_ui::{Modifier, Point, PointerEvent, PointerEventKind, PointerInputScope};
use cranpose_ui_graphics::GraphicsLayer;

// The content under a finger grows before its menu opens. Measured on iOS 27
// with a tile of 160 by 100 points: the growth starts 180 ms after the touch
// and is at 1.095 times the size when the menu opens, 570 ms later. It slows
// down on its way by a parabola.
const DELAY_MS: u64 = 180;
const GROWTH_MS: u64 = 570;
const GROWTH: f32 = 0.095;
const GROWTH_EASING: Easing = Easing::CubicBezier(0.333, 0.415, 0.667, 0.748);
const RETURN_STIFFNESS: f32 = 400.0;
const PRESS_SLOP: f32 = 10.0;

// How much the content of a region has grown under a resting finger, as a
// share of its size.
pub(super) struct PressGrowth {
    growth: RefCell<Animatable<f32>>,
    // Where the press rests that has opened no menu yet.
    origin: Cell<Option<Point>>,
}

impl PressGrowth {
    fn new(runtime: RuntimeHandle) -> Self {
        Self {
            growth: RefCell::new(Animatable::new(0.0, runtime)),
            origin: Cell::new(None),
        }
    }

    pub(super) fn state(&self) -> State<f32> {
        self.growth.borrow().state()
    }

    // The menu opened: the content keeps its growth when the finger lifts.
    pub(super) fn keep(&self) {
        self.origin.set(None);
    }

    // The menu closes: the content goes back to its size.
    pub(super) fn clear(&self) {
        self.growth.borrow_mut().snapTo(0.0);
    }

    fn on_event(&self, event: &PointerEvent) {
        match event.kind {
            PointerEventKind::Down if !event.is_consumed() => {
                self.origin.set(Some(event.global_position));
                self.animate(
                    GROWTH,
                    AnimationType::Tween(
                        AnimationSpec::tween(GROWTH_MS, GROWTH_EASING).with_delay(DELAY_MS),
                    ),
                    event.animation_time_nanos,
                );
            }
            PointerEventKind::Move => {
                let to = event.global_position;
                let moved = self
                    .origin
                    .get()
                    .is_some_and(|from| (to.x - from.x).hypot(to.y - from.y) > PRESS_SLOP);
                if moved || event.is_consumed() {
                    self.fall_back(event.animation_time_nanos);
                }
            }
            PointerEventKind::Up | PointerEventKind::Cancel => {
                self.fall_back(event.animation_time_nanos);
            }
            _ => {}
        }
    }

    fn fall_back(&self, time: Option<u64>) {
        if self.origin.take().is_some() {
            self.animate(0.0, spring(1.0, RETURN_STIFFNESS), time);
        }
    }

    fn animate(&self, target: f32, animation: AnimationType, time: Option<u64>) {
        crate::motion::retarget(&mut self.growth.borrow_mut(), target, animation, time);
    }

    // Watches the press without taking it from the content.
    pub(super) fn modifier(self: &Rc<Self>) -> Modifier {
        let growth = Rc::clone(self);
        Modifier::empty().pointer_input((), move |scope: PointerInputScope| {
            let growth = Rc::clone(&growth);
            async move {
                scope
                    .await_pointer_event_scope(|events| async move {
                        loop {
                            growth.on_event(&events.await_pointer_event().await);
                        }
                    })
                    .await;
            }
        })
    }
}

// The content at its size plus `growth` of it. It has a layer of its own only
// while it grows.
pub(super) fn grown_content(growth: State<f32>) -> Modifier {
    if !derivedStateOf(move || growth.get() > 0.0).get() {
        return Modifier::empty();
    }
    Modifier::empty().graphics_layer(move || {
        let grown = 1.0 + growth.get();
        GraphicsLayer {
            scale_x: grown,
            scale_y: grown,
            ..GraphicsLayer::default()
        }
    })
}

#[composable]
pub(super) fn remember_press_growth() -> Rc<PressGrowth> {
    with_current_composer(|composer| {
        let runtime = composer.runtime_handle();
        composer
            .remember(move || Rc::new(PressGrowth::new(runtime)))
            .with(Rc::clone)
    })
}
