use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_animation::{Animatable, AnimationSpec, AnimationType};
use cranpose_core::{Composer, MutableState, SideEffect, mutableStateOf, remember};
use cranpose_foundation::PointerId;
use cranpose_macros::composable;
use cranpose_ui::{
    Modifier, MutableInteractionSource, PointerEventKind, PointerInputScope, PressInteractionPress,
};
use cranpose_ui_graphics::{Point, Rect};

use super::menu::LiquidMenuEntry;

const LONG_PRESS_MS: u64 = 500;
const LONG_PRESS_SLOP: f32 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct MenuGestureSnapshot {
    pub(super) active: bool,
    pub(super) claimed: bool,
    pub(super) start: Point,
    pub(super) position: Point,
    pub(super) release: Option<(u64, Point)>,
}

impl Default for MenuGestureSnapshot {
    fn default() -> Self {
        Self {
            active: false,
            claimed: false,
            start: Point::new(0.0, 0.0),
            position: Point::new(0.0, 0.0),
            release: None,
        }
    }
}

struct LiquidMenuGestureInner {
    snapshot: MutableState<MenuGestureSnapshot>,
    next_release: Cell<u64>,
    item_rects: RefCell<Vec<Rc<Cell<Rect>>>>,
}

/// Shared ownership channel between a menu trigger and its popup. The trigger
/// keeps receiving the original pointer after the popup appears; the popup
/// reads that live position and consumes its eventual release.
#[derive(Clone)]
pub struct LiquidMenuGesture {
    inner: Rc<LiquidMenuGestureInner>,
}

impl PartialEq for LiquidMenuGesture {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }
}

impl LiquidMenuGesture {
    /// Whether a pointer currently owns this gesture (pressed on the
    /// trigger or sliding through the menu).
    pub fn is_pressed(&self) -> bool {
        self.inner.snapshot.get().active
    }

    /// The live pointer position while the gesture is active (window
    /// coordinates) — the trigger surface's touch-glow anchor.
    pub fn press_point(&self) -> Option<Point> {
        let snapshot = self.inner.snapshot.get();
        snapshot.active.then_some(snapshot.position)
    }

    pub(super) fn new() -> Self {
        Self {
            inner: Rc::new(LiquidMenuGestureInner {
                snapshot: mutableStateOf(MenuGestureSnapshot::default()),
                next_release: Cell::new(0),
                item_rects: RefCell::new(Vec::new()),
            }),
        }
    }

    fn id(&self) -> usize {
        Rc::as_ptr(&self.inner) as usize
    }

    pub(super) fn begin(&self, point: Point) {
        self.inner.snapshot.set(MenuGestureSnapshot {
            active: true,
            start: point,
            position: point,
            ..MenuGestureSnapshot::default()
        });
    }

    pub(super) fn move_to(&self, point: Point) {
        let mut snapshot = self.inner.snapshot.get();
        if snapshot.active {
            snapshot.position = point;
            self.inner.snapshot.set(snapshot);
        }
    }

    pub(super) fn claim(&self) {
        let mut snapshot = self.inner.snapshot.get();
        if snapshot.active && !snapshot.claimed {
            snapshot.claimed = true;
            self.inner.snapshot.set(snapshot);
        }
    }

    pub(super) fn release(&self, point: Point) {
        let mut snapshot = self.inner.snapshot.get();
        if !snapshot.active {
            return;
        }
        snapshot.position = point;
        snapshot.active = false;
        if snapshot.claimed {
            let sequence = self.inner.next_release.get().wrapping_add(1);
            self.inner.next_release.set(sequence);
            snapshot.release = Some((sequence, point));
        }
        self.inner.snapshot.set(snapshot);
    }

    pub(super) fn cancel(&self) {
        let mut snapshot = self.inner.snapshot.get();
        snapshot.active = false;
        snapshot.claimed = false;
        snapshot.release = None;
        self.inner.snapshot.set(snapshot);
    }

    pub(super) fn snapshot(&self) -> MenuGestureSnapshot {
        self.inner.snapshot.get()
    }

    pub(super) fn item_rect(&self, index: usize) -> Rc<Cell<Rect>> {
        let mut rects = self.inner.item_rects.borrow_mut();
        while rects.len() <= index {
            rects.push(Rc::new(Cell::new(Rect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            })));
        }
        Rc::clone(&rects[index])
    }

    pub(super) fn item_at(&self, point: Point, items: &[LiquidMenuEntry]) -> Option<usize> {
        self.inner
            .item_rects
            .borrow()
            .iter()
            .enumerate()
            .take(items.len())
            .find_map(|(index, rect)| {
                (!items[index].item.header && rect.get().contains(point.x, point.y))
                    .then_some(index)
            })
    }
}

/// Remembers one continuous menu gesture channel.
#[composable]
#[track_caller]
pub fn rememberLiquidMenuGesture() -> LiquidMenuGesture {
    remember(LiquidMenuGesture::new).with(Clone::clone)
}

/// Attaches the shared menu-trigger gesture to ANY surface (the circular
/// nav button, a filter pill, ...): a tap opens the menu; a long press
/// claims the gesture and opens it while the finger is still down, and the
/// SAME stream then slides through the opened menu's rows — keeps-open
/// accordion rows included — committing on release.
pub fn liquid_menu_trigger_input(
    modifier: Modifier,
    gesture: LiquidMenuGesture,
    on_open: impl Fn() + 'static,
) -> Modifier {
    trigger_input(modifier, gesture, None, Rc::new(on_open))
}

// The trigger's gesture, which also presses `interaction` while it is held.
pub(super) fn trigger_input(
    modifier: Modifier,
    gesture: LiquidMenuGesture,
    interaction: Option<MutableInteractionSource>,
    on_open: Rc<dyn Fn()>,
) -> Modifier {
    let gate = remember(|| {
        let runtime = cranpose_core::with_current_composer(Composer::runtime_handle);
        Rc::new(RefCell::new(Animatable::new(0.0, runtime)))
    })
    .with(Rc::clone);
    let snapshot = gesture.snapshot();
    let gate_progress = gate.borrow().state().value();
    if gate_progress >= 1.0 && snapshot.active && !snapshot.claimed {
        gesture.claim();
        let on_open = Rc::clone(&on_open);
        SideEffect(move || on_open());
    }
    modifier.pointer_input(gesture.id(), move |scope: PointerInputScope| {
        let trigger = Trigger {
            gesture: gesture.clone(),
            gate: Rc::clone(&gate),
            interaction,
            on_open: Rc::clone(&on_open),
        };
        async move { trigger.follow(scope).await }
    })
}

// A pressed trigger's parts: the gesture it feeds, the timer of the long
// press, the interaction it presses and what opens the menu.
struct Trigger {
    gesture: LiquidMenuGesture,
    gate: Rc<RefCell<Animatable<f32>>>,
    interaction: Option<MutableInteractionSource>,
    on_open: Rc<dyn Fn()>,
}

impl Trigger {
    async fn follow(self, scope: PointerInputScope) {
        scope
            .await_pointer_event_scope(|events| async move {
                let mut holder = Option::<PointerId>::None;
                let mut moved = false;
                let mut press: Option<PressInteractionPress> = None;
                loop {
                    let event = events.await_pointer_event().await;
                    match event.kind {
                        PointerEventKind::Down if holder.is_none() => {
                            holder = Some(event.id);
                            moved = false;
                            self.gesture.begin(event.global_position);
                            press = self.interaction.map(|source| source.press(event.position));
                            let mut timer = self.gate.borrow_mut();
                            timer.snapTo(0.0);
                            timer.animateTo(
                                1.0,
                                AnimationType::Tween(AnimationSpec::linear(LONG_PRESS_MS)),
                            );
                        }
                        PointerEventKind::Move if holder == Some(event.id) => {
                            self.gesture.move_to(event.global_position);
                            let state = self.gesture.snapshot();
                            let dx = event.global_position.x - state.start.x;
                            let dy = event.global_position.y - state.start.y;
                            if !state.claimed && dx.hypot(dy) > LONG_PRESS_SLOP {
                                moved = true;
                                self.gate.borrow_mut().snapTo(0.0);
                            }
                        }
                        PointerEventKind::Up if holder == Some(event.id) => {
                            holder = None;
                            let claimed = self.gesture.snapshot().claimed;
                            self.gate.borrow_mut().snapTo(0.0);
                            if claimed {
                                self.gesture.release(event.global_position);
                            } else {
                                self.gesture.cancel();
                                if !moved {
                                    (self.on_open)();
                                }
                            }
                            if let (Some(source), Some(press)) = (self.interaction, press.take()) {
                                source.release(press);
                            }
                        }
                        PointerEventKind::Cancel if holder == Some(event.id) => {
                            holder = None;
                            self.gate.borrow_mut().snapTo(0.0);
                            self.gesture.cancel();
                            if let (Some(source), Some(press)) = (self.interaction, press.take()) {
                                source.cancel(press);
                            }
                        }
                        _ => continue,
                    }
                    event.consume();
                }
            })
            .await;
    }
}
