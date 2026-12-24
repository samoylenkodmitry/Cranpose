use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_ui_graphics::{Point, space::Ray};
use web_time::Instant;

use super::rotary::RotaryScrollEvent;

/// Identifies one pointer of a gesture, such as one finger, as Compose's `PointerId`. The
/// primary pointer is [`PointerId::PRIMARY`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PointerId(pub u64);

impl PointerId {
    /// The mouse, or the first finger of a touch.
    pub const PRIMARY: Self = Self(0);

    /// Whether this is [`PointerId::PRIMARY`].
    pub const fn is_primary(self) -> bool {
        self.0 == Self::PRIMARY.0
    }
}

impl std::fmt::Display for PointerId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// When a pointer sample happened, in the clock that timed it, as Compose's
/// `PointerInputChange.uptimeMillis`. [`PointerEvent::uptime`] gives it.
///
/// Times of one clock compare with each other and with no other clock, so a
/// gesture that measures the time between two events never mixes clocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerUptime {
    /// The platform's sample time: Android's `MotionEvent` time or the
    /// browser's event time stamp.
    Platform {
        /// Milliseconds in the platform's clock.
        millis: i64,
    },
    /// The frame-clock time at which the shell took the event, on a platform
    /// that gives no sample time: desktop, iOS and watchOS.
    FrameClock {
        /// Nanoseconds in the frame clock.
        nanos: u64,
    },
    /// The time at which a handler read an event that carries neither time,
    /// such as one built by a test and passed straight to a handler.
    Delivery {
        /// Nanoseconds since the first event that a handler timed this way.
        nanos: u64,
    },
}

impl PointerUptime {
    /// The milliseconds from `earlier` to this time, negative when `earlier`
    /// is the later one. `None` when the two times come from different clocks.
    pub fn millis_since(self, earlier: Self) -> Option<i64> {
        match (self, earlier) {
            (Self::Platform { millis }, Self::Platform { millis: from }) => Some(millis - from),
            (Self::FrameClock { nanos }, Self::FrameClock { nanos: from })
            | (Self::Delivery { nanos }, Self::Delivery { nanos: from }) => {
                Some(nanos.wrapping_sub(from) as i64 / 1_000_000)
            }
            _ => None,
        }
    }
}

fn delivery_nanos() -> u64 {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let elapsed = EPOCH.get_or_init(Instant::now).elapsed();
    u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX)
}

type PostDispatchAction = Box<dyn FnOnce() -> bool>;

#[derive(Clone)]
struct DeferredPostDispatch {
    action: Rc<RefCell<Option<PostDispatchAction>>>,
}

impl std::fmt::Debug for DeferredPostDispatch {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DeferredPostDispatch")
            .field("is_pending", &self.action.borrow().is_some())
            .finish()
    }
}

/// The phase of a pointer gesture that an event belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerPhase {
    /// The pointer went down.
    Start,
    /// The pointer moved, scrolled or hovered.
    Move,
    /// The pointer went up.
    End,
    /// The system canceled the gesture.
    Cancel,
}

/// What a pointer event reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerEventKind {
    /// A pointer went down: the primary mouse button, a finger or a pen
    /// touched. Other mouse buttons arrive as
    /// [`ButtonDown`](Self::ButtonDown).
    Down,
    /// A pointer moved.
    Move,
    /// A pointer went up: the primary mouse button, a finger or a pen
    /// lifted.
    Up,
    /// A mouse button other than the primary one went down: the right, the
    /// middle or a side button. A click, a drag or a scroll starts only from
    /// [`Down`](Self::Down); a handler that takes another button, such as one
    /// that opens a menu or turns a camera, matches this. The nodes under the
    /// pointer receive it, or, while another button is down, the nodes that
    /// took that button's press. Those nodes receive the moves until the
    /// last button goes up, with the buttons held in
    /// [`PointerEvent::buttons`].
    ButtonDown(PointerButton),
    /// A mouse button other than the primary one went up; see
    /// [`ButtonDown`](Self::ButtonDown).
    ButtonUp(PointerButton),
    /// The system canceled the gesture of the pointer.
    Cancel,
    /// A wheel or trackpad scroll. The delta is in [`PointerEvent::scroll_delta`].
    Scroll,
    /// Discrete zoom step (desktop ctrl+wheel, browser pinch-trackpad).
    /// The multiplicative factor is carried in [`PointerEvent::zoom_delta`].
    Zoom,
    /// Rotary scroll (Wear OS crown / rotating bezel) during the **capture**
    /// pass, which runs root-to-focused so ancestors can intercept the event
    /// before the focused node sees it.
    ///
    /// The scroll amounts are carried in [`PointerEvent::scroll_delta`] (`y` =
    /// vertical pixels, `x` = horizontal pixels) and the rotary uptime in
    /// [`PointerEvent::time_ms`]; use
    /// [`PointerEvent::rotary_scroll_event`] to read them back as a
    /// [`RotaryScrollEvent`]. Mirrors Compose's `onPreRotaryScrollEvent`.
    RotaryScrollPre,
    /// Rotary scroll during the **bubble** pass, which runs focused-to-root.
    /// Mirrors Compose's `onRotaryScrollEvent`.
    RotaryScroll,
    /// A pointer began to hover over the receiving node.
    Enter,
    /// A pointer stopped hovering over the receiving node.
    Exit,
}

impl PointerEventKind {
    /// Returns true for the two rotary passes.
    pub fn is_rotary(self) -> bool {
        matches!(self, Self::RotaryScrollPre | Self::RotaryScroll)
    }
}

/// The kind of physical device that produced a pointer event.
///
/// Threaded from the platform layer (Android `MotionEvent` tool type, winit
/// `PointerSource`/`ButtonSource`, web `PointerEvent.pointerType`) so input
/// consumers can preserve device-specific gesture details while keeping shared
/// direct-manipulation behavior source-independent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PointerSource {
    /// A mouse or other indirect precise pointer (desktop, web `"mouse"`).
    Mouse,
    /// A finger on a touchscreen (Android finger, winit touch, web `"touch"`).
    Touch,
    /// A stylus/pen (Android stylus/eraser, winit tablet tool, web `"pen"`).
    Stylus,
    /// The platform did not report a device type.
    #[default]
    Unknown,
}

impl PointerSource {
    /// Whether this source is a direct-touch device (finger or stylus), used
    /// for contact-specific release and velocity semantics.
    pub fn is_touch_like(self) -> bool {
        matches!(self, Self::Touch | Self::Stylus)
    }

    /// Whether this pointer device can hover over elements without pressing, as
    /// a mouse or stylus does. A finger on a touchscreen cannot hover.
    pub fn supports_hover(self) -> bool {
        !matches!(self, Self::Touch)
    }
}

/// A button of a mouse or of a similar pointing device.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PointerButton {
    /// The main button, usually the left mouse button.
    Primary = 0,
    /// The secondary button, usually the right mouse button.
    Secondary = 1,
    /// The middle button, usually a press on the wheel.
    Middle = 2,
    /// The back button of a mouse.
    Back = 3,
    /// The forward button of a mouse.
    Forward = 4,
}

/// A set of pointer buttons that are pressed together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PointerButtons(u8);

impl PointerButtons {
    /// The set with no button pressed.
    pub const NONE: Self = Self(0);

    /// Creates a set with no button pressed.
    pub fn new() -> Self {
        Self::NONE
    }

    /// Returns the set with `button` added.
    pub fn with(mut self, button: PointerButton) -> Self {
        self.insert(button);
        self
    }

    /// Adds `button` to the set.
    pub fn insert(&mut self, button: PointerButton) {
        self.0 |= 1 << (button as u8);
    }

    /// Removes `button` from the set.
    pub fn remove(&mut self, button: PointerButton) {
        self.0 &= !(1 << (button as u8));
    }

    /// Whether `button` is in the set.
    pub fn contains(&self, button: PointerButton) -> bool {
        (self.0 & (1 << (button as u8))) != 0
    }
}

impl Default for PointerButtons {
    fn default() -> Self {
        Self::NONE
    }
}

/// Keyboard modifier keys held during an input sample.
///
/// Lives here (rather than up in `cranpose-ui`, where the keyboard `KeyEvent`
/// type lives) because [`PointerEvent`] needs it too and `cranpose-foundation`
/// sits below `cranpose-ui` in the dependency graph — this is the one crate
/// both a key event and a pointer event can share it from. `cranpose-ui`
/// re-exports this type rather than defining its own, so there is exactly one
/// `Modifiers` in the framework.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    /// Shift key is pressed.
    pub shift: bool,
    /// Control key is pressed.
    pub ctrl: bool,
    /// Alt key is pressed (Option on macOS).
    pub alt: bool,
    /// Meta/Super key is pressed (Windows key, Cmd on macOS).
    pub meta: bool,
}

impl Modifiers {
    /// No modifiers pressed.
    pub const NONE: Self = Self {
        shift: false,
        ctrl: false,
        alt: false,
        meta: false,
    };

    /// Shift alone.
    pub const SHIFT: Self = Self {
        shift: true,
        ..Self::NONE
    };

    /// Control alone.
    pub const CTRL: Self = Self {
        ctrl: true,
        ..Self::NONE
    };

    /// The platform's command key alone: Cmd on macOS, Control elsewhere,
    /// the key [`Modifiers::command_or_ctrl`] reads.
    pub const COMMAND: Self = Self {
        ctrl: cfg!(not(target_os = "macos")),
        meta: cfg!(target_os = "macos"),
        ..Self::NONE
    };

    /// The keys held in `self` or in `other`.
    pub const fn union(self, other: Self) -> Self {
        Self {
            shift: self.shift || other.shift,
            ctrl: self.ctrl || other.ctrl,
            alt: self.alt || other.alt,
            meta: self.meta || other.meta,
        }
    }

    /// Returns true if any modifier is pressed.
    pub fn any(&self) -> bool {
        self.shift || self.ctrl || self.alt || self.meta
    }

    /// Returns true if Ctrl (or Cmd on macOS) is pressed.
    pub fn command_or_ctrl(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.meta
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.ctrl
        }
    }
}

/// Pointer event with consumption tracking for gesture disambiguation.
///
/// Events can be consumed by handlers (e.g., scroll) to prevent other handlers
/// (e.g., clicks) from receiving them. This enables proper gesture disambiguation
/// matching Jetpack Compose's event consumption pattern.
#[derive(Clone, Debug)]
pub struct PointerEvent {
    /// The pointer this event belongs to. `0` is the primary pointer.
    pub id: PointerId,
    /// What happened to the pointer.
    pub kind: PointerEventKind,
    /// The phase of the gesture that the event belongs to, which follows from `kind`.
    pub phase: PointerPhase,
    /// Where the pointer is, in logical pixels, in the coordinates of the node that receives the
    /// event.
    pub position: Point,
    /// Where the pointer is, in logical pixels, in the coordinates of the composition root.
    pub global_position: Point,
    /// Where the pointer was at the previous event of the press that it holds, in logical pixels,
    /// in the coordinates of the node that receives this event as the node stands now. A node
    /// that moves under the pointer, as a list in a sheet that its drag lowers does, finds the
    /// pointer's travel from here to `position`. Jetpack Compose names it
    /// `PointerInputChange.previousPosition`. `None` for a pointer that holds no button, for the
    /// first event of a press, and where the receiving node's coordinates come from a ray rather
    /// than from the root's.
    pub previous_position: Option<Point>,
    /// Where the pointer was at the previous event of the press that it holds, in logical pixels,
    /// in the coordinates of the composition root. `None` where `previous_position` has no root
    /// place to come from.
    pub previous_global_position: Option<Point>,
    /// Where the pointer is on the screen, in logical pixels, when the
    /// platform told the shell where the window drawing this event's root
    /// sits. `None` on platforms without window positions and for events a
    /// test dispatches without one. A gesture that crosses windows, such as
    /// a tab torn out of one window and dropped on another, compares this
    /// with the windows' positions instead of translating `global_position`
    /// itself.
    pub screen_position: Option<Point>,
    /// Scroll delta in logical pixels.
    ///
    /// This is non-zero for [`PointerEventKind::Scroll`] events and zero for
    /// button/move events.
    pub scroll_delta: Point,
    /// The buttons that are pressed at the time of this event.
    pub buttons: PointerButtons,
    /// Platform timestamp of the input sample in milliseconds, when available.
    ///
    /// The time base is platform specific (e.g. Android's uptime clock); only
    /// differences between events of the same gesture are meaningful. Gesture
    /// velocity trackers must prefer this over the delivery time because
    /// platforms like Android deliver input batched/frame-aligned: several
    /// samples arrive back-to-back and delivery-time stamping makes computed
    /// velocities wildly wrong.
    pub time_ms: Option<i64>,
    /// Timestamp in the animation frame-clock domain at input dispatch.
    /// Unlike `time_ms`, this has the same origin as frame callbacks and can
    /// anchor input-driven animations without a wall/platform clock conversion.
    pub animation_time_nanos: Option<u64>,
    /// The instant at which the shell received this event, taken once when the
    /// platform handed the event over. A gesture that times its samples by
    /// their arrival reads it where the platform gives no `time_ms`. Handling
    /// the event later does not change it. `None` for an event built without
    /// the shell.
    pub received_at: Option<Instant>,
    /// Multiplicative zoom factor for [`PointerEventKind::Zoom`] events
    /// (`> 1.0` zooms in, `< 1.0` zooms out). `1.0` for all other events.
    pub zoom_delta: f32,
    /// The kind of device that produced this event (touch, mouse, stylus), when
    /// the platform reports it. Defaults to [`PointerSource::Unknown`].
    pub source: PointerSource,
    /// Keyboard modifiers held at the time of this sample, when the platform
    /// can report them.
    ///
    /// `None` means the platform never told the shell what the keyboard state
    /// was — touch-only Android/iOS input has no channel for it today — and is
    /// deliberately distinct from `Some(Modifiers::NONE)`, which means the
    /// platform looked and nothing was held. An app that wants shift/ctrl-click
    /// multi-select reads this field directly; it must not treat `None` as
    /// "nothing held" or it silently drops the gesture on the platforms that
    /// cannot yet report it instead of visibly doing nothing.
    pub modifiers: Option<Modifiers>,
    /// For a pointer that points along a ray in a 3D scene from somewhere
    /// other than the window's eye (a controller, a hand, a gaze), the ray,
    /// in the space the scene's eye stands in. A target on a mesh surface
    /// finds the event's position where the ray meets the surface, in place
    /// of where `global_position` shows. `None` for a pointer on the window.
    pub ray: Option<Ray>,
    in_scrollable_container: bool,
    consumed: Rc<Cell<bool>>,
    deferred_post_dispatch: DeferredPostDispatch,
}

impl PointerEvent {
    /// Whether this event presses the secondary button of a mouse with no other
    /// button held, as the click that opens a context menu does.
    pub fn is_secondary_click(&self) -> bool {
        self.kind == PointerEventKind::ButtonDown(PointerButton::Secondary)
            && self.buttons == PointerButtons::NONE.with(PointerButton::Secondary)
    }

    /// Creates an event of `kind` at `position`, in the coordinates of the receiving node, and at
    /// `global_position`, in the coordinates of the composition root. The pointer is
    /// [`PointerId::PRIMARY`] and the other fields have neutral values.
    pub fn new(kind: PointerEventKind, position: Point, global_position: Point) -> Self {
        Self {
            id: PointerId::PRIMARY,
            kind,
            phase: match kind {
                PointerEventKind::Down => PointerPhase::Start,
                PointerEventKind::Move
                | PointerEventKind::Enter
                | PointerEventKind::Exit
                | PointerEventKind::ButtonDown(_)
                | PointerEventKind::ButtonUp(_) => PointerPhase::Move,
                PointerEventKind::Up => PointerPhase::End,
                PointerEventKind::Cancel => PointerPhase::Cancel,
                PointerEventKind::Scroll
                | PointerEventKind::Zoom
                | PointerEventKind::RotaryScrollPre
                | PointerEventKind::RotaryScroll => PointerPhase::Move,
            },
            position,
            global_position,
            previous_position: None,
            previous_global_position: None,
            screen_position: None,
            scroll_delta: Point { x: 0.0, y: 0.0 },
            buttons: PointerButtons::NONE,
            time_ms: None,
            animation_time_nanos: None,
            received_at: None,
            zoom_delta: 1.0,
            source: PointerSource::Unknown,
            modifiers: None,
            ray: None,
            in_scrollable_container: false,
            consumed: Rc::new(Cell::new(false)),
            deferred_post_dispatch: DeferredPostDispatch {
                action: Rc::new(RefCell::new(None)),
            },
        }
    }

    /// Sets where the pointer was at its previous event, `previous`, in the coordinates of the
    /// composition root, which a new event's `position` also uses.
    pub fn with_previous_position(mut self, previous: Point) -> Self {
        self.previous_position = Some(previous);
        self.previous_global_position = Some(previous);
        self
    }

    /// Set the pointer id for this event (`0` is the primary pointer).
    pub fn with_id(mut self, id: PointerId) -> Self {
        self.id = id;
        self
    }

    /// Set the ray a pointer in a 3D scene points along (see
    /// [`PointerEvent::ray`]).
    pub fn with_ray(mut self, ray: Ray) -> Self {
        self.ray = Some(ray);
        self
    }

    /// Set the multiplicative zoom factor for a [`PointerEventKind::Zoom`] event.
    pub fn with_zoom_delta(mut self, zoom_delta: f32) -> Self {
        self.zoom_delta = zoom_delta;
        self
    }

    /// Set the scroll delta for this event.
    pub fn with_scroll_delta(mut self, scroll_delta: Point) -> Self {
        self.scroll_delta = scroll_delta;
        self
    }

    /// Set the platform timestamp (milliseconds) for this event.
    pub fn with_time_ms(mut self, time_ms: Option<i64>) -> Self {
        self.time_ms = time_ms;
        self
    }

    /// Set the timestamp in the animation frame-clock domain.
    pub fn with_animation_time_nanos(mut self, time_nanos: u64) -> Self {
        self.animation_time_nanos = Some(time_nanos);
        self
    }

    /// Set the instant at which the shell received this event.
    pub fn with_received_at(mut self, received_at: Instant) -> Self {
        self.received_at = Some(received_at);
        self
    }

    /// When this sample happened: the platform's sample time where the
    /// platform gives one, else the frame-clock time at which the shell took
    /// the event, else the time of this call. A gesture that counts taps or
    /// measures a hold compares these, so a busy main thread that delivers
    /// events late or in a batch does not change what the gesture was.
    pub fn uptime(&self) -> PointerUptime {
        match (self.time_ms, self.animation_time_nanos) {
            (Some(millis), _) => PointerUptime::Platform { millis },
            (None, Some(nanos)) => PointerUptime::FrameClock { nanos },
            (None, None) => PointerUptime::Delivery {
                nanos: delivery_nanos(),
            },
        }
    }

    /// Set where the pointer is on the screen, when the platform knows.
    pub fn with_screen_position(mut self, screen_position: Option<Point>) -> Self {
        self.screen_position = screen_position;
        self
    }

    /// Where the pointer is in the steadiest frame the platform offers: on
    /// the screen where it reports window positions, and in the composition
    /// where it does not.
    ///
    /// Two events compared this way say how far the hand travelled even when
    /// the window under it travelled too, which is what a drag threshold has
    /// to measure: a press that drags a borderless window never moves within
    /// that window, because the window follows it.
    pub fn travelled_to(&self) -> Point {
        self.screen_position.unwrap_or(self.global_position)
    }

    /// Set the buttons state for this event
    pub fn with_buttons(mut self, buttons: PointerButtons) -> Self {
        self.buttons = buttons;
        self
    }

    /// Set the device source (touch/mouse/stylus) for this event.
    pub fn with_source(mut self, source: PointerSource) -> Self {
        self.source = source;
        self
    }

    /// Set the keyboard modifiers held during this event, when the platform
    /// can report them. See the [`modifiers`](Self::modifiers) field docs for
    /// why this takes a concrete [`Modifiers`] rather than an `Option`: the
    /// `None` case is the *absence* of a call to this builder, not a value it
    /// produces.
    pub fn with_modifiers(mut self, modifiers: Modifiers) -> Self {
        self.modifiers = Some(modifiers);
        self
    }

    /// Builds a rotary pointer event for one dispatch pass.
    ///
    /// `kind` must be [`PointerEventKind::RotaryScrollPre`] (capture) or
    /// [`PointerEventKind::RotaryScroll`] (bubble). The rotary payload rides on
    /// the existing `scroll_delta`/`time_ms` fields so rotary reuses the
    /// pointer dispatch path without widening [`PointerEvent`].
    pub fn rotary(kind: PointerEventKind, rotary: RotaryScrollEvent, position: Point) -> Self {
        debug_assert!(
            kind.is_rotary(),
            "PointerEvent::rotary requires a rotary event kind"
        );
        Self::new(kind, position, position)
            .with_scroll_delta(Point {
                x: rotary.horizontal_scroll_pixels,
                y: rotary.vertical_scroll_pixels,
            })
            .with_time_ms(Some(rotary.uptime_millis as i64))
    }

    /// Reads this event back as a [`RotaryScrollEvent`], or `None` when it is
    /// not a rotary event.
    ///
    /// Copies three scalars out of the event; it never allocates.
    pub fn rotary_scroll_event(&self) -> Option<RotaryScrollEvent> {
        if !self.kind.is_rotary() {
            return None;
        }
        Some(RotaryScrollEvent {
            vertical_scroll_pixels: self.scroll_delta.y,
            horizontal_scroll_pixels: self.scroll_delta.x,
            uptime_millis: self.time_ms.unwrap_or(0).max(0) as u64,
        })
    }

    /// Mark this event as consumed, preventing other handlers from processing it.
    ///
    /// Example: Scroll gestures consume events once dragging starts to prevent
    /// child buttons from firing clicks.
    pub fn consume(&self) {
        self.consumed.set(true);
    }

    /// Check if this event has been consumed by another handler.
    ///
    /// Handlers should check this before processing events. For example,
    /// clickable should not fire if the event was consumed by a scroll gesture.
    pub fn is_consumed(&self) -> bool {
        self.consumed.get()
    }

    /// Stores `action` to run once after every handler saw the event. It runs only when no handler
    /// consumed the event, and when it returns `true` the event becomes consumed. A later call
    /// replaces the stored action.
    pub fn defer_post_dispatch_action<F>(&self, action: F)
    where
        F: FnOnce() -> bool + 'static,
    {
        *self.deferred_post_dispatch.action.borrow_mut() = Some(Box::new(action));
    }

    /// Runs the action stored by `defer_post_dispatch_action`, unless a handler consumed the event;
    /// then the action is dropped. The shell calls this after it dispatched the event to all
    /// targets.
    pub fn finish_post_dispatch(&self) {
        if self.is_consumed() {
            self.deferred_post_dispatch.action.borrow_mut().take();
            return;
        }

        let Some(action) = self.deferred_post_dispatch.action.borrow_mut().take() else {
            return;
        };
        if action() {
            self.consume();
        }
    }

    /// Whether the receiving node sits inside a scrollable container.
    ///
    /// Clickables and press interaction trackers read this to delay press
    /// indication by [`crate::TAP_INDICATION_DELAY_NANOS`] so a scroll gesture
    /// shows no press state before crossing touch slop.
    pub fn in_scrollable_container(&self) -> bool {
        self.in_scrollable_container
    }

    /// Marks this event as delivered to a node inside a scrollable container.
    pub fn mark_in_scrollable_container(mut self) -> Self {
        self.in_scrollable_container = true;
        self
    }

    /// Creates a copy of this event with a new local position, sharing the consumption state. The
    /// copy holds no `previous_position`.
    pub fn copy_with_local_position(&self, position: Point) -> Self {
        self.copy_with_local_positions(position, None)
    }

    /// Creates a copy of this event with a new local position and the pointer's previous position
    /// in the same coordinates, sharing the consumption state.
    pub fn copy_with_local_positions(
        &self,
        position: Point,
        previous_position: Option<Point>,
    ) -> Self {
        Self {
            id: self.id,
            kind: self.kind,
            phase: self.phase,
            position,
            global_position: self.global_position,
            previous_position,
            previous_global_position: self.previous_global_position,
            screen_position: self.screen_position,
            scroll_delta: self.scroll_delta,
            buttons: self.buttons,
            time_ms: self.time_ms,
            animation_time_nanos: self.animation_time_nanos,
            received_at: self.received_at,
            zoom_delta: self.zoom_delta,
            source: self.source,
            modifiers: self.modifiers,
            ray: self.ray,
            in_scrollable_container: self.in_scrollable_container,
            consumed: Rc::clone(&self.consumed),
            deferred_post_dispatch: self.deferred_post_dispatch.clone(),
        }
    }
}

#[cfg(test)]
#[path = "tests/types_tests.rs"]
mod tests;
