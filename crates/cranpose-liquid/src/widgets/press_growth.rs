use std::cell::{Cell, RefCell};

use cranpose_animation::{Animatable, AnimationSpec, AnimationType, Easing, spring};
use cranpose_core::{State, current_runtime_handle, derivedStateOf};
use cranpose_ui::{Modifier, Point, PointerEvent, PointerEventKind, Rect, Size};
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
// share of its size. It holds nothing until the first press.
#[derive(Default)]
pub(super) struct PressGrowth {
    growth: RefCell<Option<Animatable<f32>>>,
    // Where the press rests that has opened no menu yet.
    origin: Cell<Option<Point>>,
    // The place of the region when a press found it at its own size.
    rest: Cell<Rect>,
}

impl PressGrowth {
    // `None` until the first press.
    pub(super) fn state(&self) -> Option<State<f32>> {
        self.growth.borrow().as_ref().map(Animatable::state)
    }

    // The menu opened: the content keeps its growth when the finger lifts.
    pub(super) fn keep(&self) {
        self.origin.set(None);
    }

    // The menu closes: the content goes back to its size.
    pub(super) fn clear(&self) {
        if let Some(growth) = self.growth.borrow_mut().as_mut() {
            growth.snapTo(0.0);
        }
    }

    fn is_at_rest(&self) -> bool {
        self.state()
            .is_none_or(|growth| growth.get_non_reactive() == 0.0)
    }

    // The place of a region at its own size, which shows at `shown` now. It
    // grows round the centre of what its padding leaves, so its own centre
    // moves by less than the growth. A centre that moved further moved with
    // the region.
    pub(super) fn ungrown(&self, shown: Rect) -> Rect {
        if self.is_at_rest() {
            return shown;
        }
        let rest = self.rest.get();
        let growth = Size::new(
            (shown.width - rest.width) * 0.5,
            (shown.height - rest.height) * 0.5,
        );
        let moved = Point::new(
            shown.x + growth.width - rest.x,
            shown.y + growth.height - rest.y,
        );
        if moved.x.abs() <= growth.width && moved.y.abs() <= growth.height {
            return rest;
        }
        rest.translate(moved.x, moved.y)
    }

    // Watches a press on a region that shows at `region`, without taking it
    // from the content. Returns whether it is the first one.
    pub(super) fn watch(&self, event: &PointerEvent, region: Rect) -> bool {
        match event.kind {
            PointerEventKind::Down if !event.is_consumed() => {
                if self.is_at_rest() {
                    self.rest.set(region);
                }
                self.origin.set(Some(event.global_position));
                let first = self.growth.borrow().is_none();
                self.animate(
                    GROWTH,
                    AnimationType::Tween(
                        AnimationSpec::tween(GROWTH_MS, GROWTH_EASING).with_delay(DELAY_MS),
                    ),
                    event.animation_time_nanos,
                );
                return first;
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
        false
    }

    fn fall_back(&self, time: Option<u64>) {
        if self.origin.take().is_some() {
            self.animate(0.0, spring(1.0, RETURN_STIFFNESS), time);
        }
    }

    fn animate(&self, target: f32, animation: AnimationType, time: Option<u64>) {
        let mut growth = self.growth.borrow_mut();
        if growth.is_none() {
            *growth = current_runtime_handle().map(|runtime| Animatable::new(0.0, runtime));
        }
        if let Some(growth) = growth.as_mut() {
            crate::motion::retarget(growth, target, animation, time);
        }
    }
}

// Shows a region at its size plus `growth` of it. The region has a layer for
// it only while it grows.
pub(super) fn grown(region: Modifier, growth: State<f32>) -> Modifier {
    if !derivedStateOf(move || growth.get() > 0.0).get() {
        return region;
    }
    region.graphics_layer(move || {
        let grown = 1.0 + growth.get();
        GraphicsLayer {
            scale_x: grown,
            scale_y: grown,
            ..GraphicsLayer::default()
        }
    })
}
