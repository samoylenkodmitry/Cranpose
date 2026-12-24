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

use super::menu_item::LiquidMenuEntry;

const LONG_PRESS_MS: u64 = 500;
const SLOP: f32 = 12.0;

// Where the pointer of a menu gesture is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum MenuPointer {
    #[default]
    Up,
    // Down on the trigger, with the menu still closed.
    Pressed {
        start: Point,
        at: Point,
    },
    // Down with the menu open.
    Held(Slide),
    // Lifted, until the menu takes the release.
    Released(Slide),
}

// A held pointer's way over the rows of an open menu.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Slide {
    start: Point,
    at: Point,
    // Whether the pointer left the place where it started. It chooses the row
    // below it from then on.
    away: bool,
    // The row it went down on, chosen until then. A pointer that opened the
    // menu went down on none, so it runs nothing when it just lifts.
    pressed_row: Option<usize>,
}

impl Slide {
    fn to(self, at: Point) -> Self {
        Self {
            at,
            away: self.away || past_slop(self.start, at),
            ..self
        }
    }
}

fn past_slop(start: Point, at: Point) -> bool {
    (at.x - start.x).hypot(at.y - start.y) > SLOP
}

struct LiquidMenuGestureInner {
    pointer: MutableState<MenuPointer>,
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
        self.press_point().is_some()
    }

    /// The live pointer position while the gesture is active (window
    /// coordinates) — the trigger surface's touch-glow anchor.
    pub fn press_point(&self) -> Option<Point> {
        match self.inner.pointer.get() {
            MenuPointer::Pressed { at, .. } | MenuPointer::Held(Slide { at, .. }) => Some(at),
            MenuPointer::Up | MenuPointer::Released(_) => None,
        }
    }

    pub(super) fn new() -> Self {
        Self {
            inner: Rc::new(LiquidMenuGestureInner {
                pointer: mutableStateOf(MenuPointer::default()),
                item_rects: RefCell::new(Vec::new()),
            }),
        }
    }

    fn id(&self) -> usize {
        Rc::as_ptr(&self.inner) as usize
    }

    fn set(&self, pointer: MenuPointer) {
        self.inner.pointer.set(pointer);
    }

    fn press(&self, at: Point) {
        self.set(MenuPointer::Pressed { start: at, at });
    }

    // The menu opens while the pointer is down at `at`.
    pub(super) fn hold(&self, at: Point) {
        self.press_row(None, at);
    }

    // The pointer goes down on the open menu, on `row` when it can be chosen.
    pub(super) fn press_row(&self, row: Option<usize>, at: Point) {
        self.set(MenuPointer::Held(Slide {
            start: at,
            at,
            away: false,
            pressed_row: row,
        }));
    }

    pub(super) fn move_to(&self, at: Point) {
        match self.inner.pointer.get() {
            MenuPointer::Pressed { start, .. } => self.set(MenuPointer::Pressed { start, at }),
            MenuPointer::Held(slide) => self.set(MenuPointer::Held(slide.to(at))),
            MenuPointer::Up | MenuPointer::Released(_) => {}
        }
    }

    pub(super) fn release(&self, at: Point) {
        self.set(match self.inner.pointer.get() {
            MenuPointer::Held(slide) => MenuPointer::Released(slide.to(at)),
            _ => MenuPointer::Up,
        });
    }

    pub(super) fn cancel(&self) {
        self.set(MenuPointer::Up);
    }

    // Drops what an earlier menu left: a release that it did not take and the
    // places of its rows.
    pub(super) fn open_menu(&self) {
        if let MenuPointer::Released(_) = self.inner.pointer.get_non_reactive() {
            self.set(MenuPointer::Up);
        }
        self.inner.item_rects.borrow_mut().clear();
    }

    // Lets go of a pointer still held when the menu is gone.
    pub(super) fn close_menu(&self) {
        if let MenuPointer::Held(_) = self.inner.pointer.get_non_reactive() {
            self.set(MenuPointer::Up);
        }
    }

    // The row a held pointer chooses.
    pub(super) fn hovered_item(&self, items: &[LiquidMenuEntry]) -> Option<usize> {
        match self.inner.pointer.get() {
            MenuPointer::Held(slide) => self.choice(slide, items),
            _ => None,
        }
    }

    pub(super) fn is_released(&self) -> bool {
        matches!(self.inner.pointer.get(), MenuPointer::Released(_))
    }

    // The row chosen by the lift. A release is taken once.
    pub(super) fn take_released_item(&self, items: &[LiquidMenuEntry]) -> Option<usize> {
        let MenuPointer::Released(slide) = self.inner.pointer.get() else {
            return None;
        };
        self.set(MenuPointer::Up);
        self.choice(slide, items)
    }

    fn choice(&self, slide: Slide, items: &[LiquidMenuEntry]) -> Option<usize> {
        if slide.away {
            self.item_at(slide.at, items)
        } else {
            slide.pressed_row
        }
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

    fn item_at(&self, point: Point, items: &[LiquidMenuEntry]) -> Option<usize> {
        self.inner
            .item_rects
            .borrow()
            .iter()
            .enumerate()
            .take(items.len())
            .find_map(|(index, rect)| {
                (items[index].item.is_choosable() && rect.get().contains(point.x, point.y))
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
    let gate_progress = gate.borrow().state().value();
    if gate_progress >= 1.0
        && let MenuPointer::Pressed { at, .. } = gesture.inner.pointer.get()
    {
        gesture.hold(at);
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
                            self.gesture.press(event.global_position);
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
                            if let MenuPointer::Pressed { start, at } =
                                self.gesture.inner.pointer.get()
                                && past_slop(start, at)
                            {
                                moved = true;
                                self.gate.borrow_mut().snapTo(0.0);
                            }
                        }
                        PointerEventKind::Up if holder == Some(event.id) => {
                            holder = None;
                            let tapped = !moved
                                && matches!(
                                    self.gesture.inner.pointer.get(),
                                    MenuPointer::Pressed { .. }
                                );
                            self.gate.borrow_mut().snapTo(0.0);
                            self.gesture.release(event.global_position);
                            if tapped {
                                (self.on_open)();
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
