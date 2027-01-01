//! System "back" navigation requests.
//!
//! A platform back affordance — Android's back key / gesture, iOS's left-edge
//! swipe — feeds [`push_back_request`]; the app drains it with
//! [`take_back_requests`] and pops its own navigation. This gives one API
//! across platforms for what is otherwise a per-OS gesture.
//!
//! Whether the platform *routes* its back control here is governed by
//! [`set_back_interception`], the analogue of Compose's `BackHandler(enabled)`:
//!
//! - **Android**: while interception is enabled the back key/gesture is
//!   consumed and lands in [`push_back_request`]; while disabled it stays with
//!   the system, so the default behavior (leaving the activity) keeps working.
//!   Apps enable it exactly while they have somewhere to navigate back to.
//! - **iOS**: the left-edge swipe is a framework-drawn gesture with no system
//!   fallback, so it always pushes a request regardless of interception. It
//!   goes back when let go past 30% of the width or on a flick.
//!
//! While a gesture moves, Android's predictive back (API 34+) and the iOS
//! edge swipe also report its steps through [`push_back_gesture`], which a
//! [`PredictiveBackHandler`] follows. `SwipeBackArea` of
//! `cranpose-navigation` does the same from any part of a screen.
//! - **Desktop/web**: no OS back control; apps may map keys themselves and
//!   call [`push_back_request`] directly.
//!
//! [`request_exit`] is the other direction: the app, rather than the platform,
//! deciding that it is time to leave.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Arc, Mutex, OnceLock};

use cranpose_core::ProcessIds;

#[cfg(not(target_arch = "wasm32"))]
type BackListener = Arc<dyn Fn(BackSignal) + Send + Sync + 'static>;
#[cfg(target_arch = "wasm32")]
type BackListener = std::rc::Rc<dyn Fn(BackSignal) + 'static>;

/// The edge an interactive back gesture starts from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackEdge {
    /// The gesture starts at the left edge of the screen.
    Left,
    /// The gesture starts at the right edge of the screen.
    Right,
}

/// Where an interactive back gesture is: Compose's `BackEventCompat`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BackEvent {
    /// How far the gesture went, from 0 to 1.
    pub progress: f32,
    /// The edge it started from.
    pub edge: BackEdge,
}

/// A step of an interactive back gesture: Android's predictive back, the
/// iOS edge swipe. When the user lets go past the point of going back, the
/// gesture ends with a back request instead of a step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BackGesture {
    /// A finger started the gesture.
    Started(BackEvent),
    /// The gesture moved; the event gives the new progress.
    Progressed(BackEvent),
    /// The user let go without going back.
    Cancelled,
}

/// What reaches the innermost back observer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum BackSignal {
    Request,
    Gesture(BackGesture),
}

static BACK_REQUESTS: AtomicUsize = AtomicUsize::new(0);
static BACK_INTERCEPTION: AtomicBool = AtomicBool::new(false);
static NEXT_LISTENER_ID: ProcessIds = ProcessIds::starting_at(1);
static EXIT_REQUESTED: AtomicBool = AtomicBool::new(false);

/// Record a system back request (called by the platform backend's gesture /
/// button handler).
pub fn push_back_request() {
    BACK_REQUESTS.fetch_add(1, Ordering::SeqCst);
    if let Some(listener) = latest_back_listener() {
        listener(BackSignal::Request);
    }
}

/// Record a step of an interactive back gesture (called by the platform
/// backend). The innermost [`PredictiveBackHandler`] receives it; a
/// [`BackHandler`] there ignores it.
pub fn push_back_gesture(gesture: BackGesture) {
    if let Some(listener) = latest_back_listener() {
        listener(BackSignal::Gesture(gesture));
    }
}

/// Registers a callback run whenever a back request arrives, so an app can be
/// told rather than having to ask.
///
/// [`take_back_requests`] alone is a polling API, which quietly assumes the app
/// is already running a frame loop to poll from. An app that has gone idle —
/// the correct thing to do on a screen where nothing moves — has no such loop,
/// and a back gesture would sit in the counter until something unrelated woke
/// it. The listener closes that gap: it is the nudge, the counter is still the
/// source of truth, and the app drains it as before.
///
/// Called from whatever thread the platform reports back on, which is not
/// necessarily the UI thread, so the callback must be `Send + Sync`. It should
/// do as little as possible — waking a parked task is the intended use.
///
/// Registrations form a stack. The most recently installed observer receives
/// requests, matching nested Compose `BackHandler`s. Dropping it restores the
/// observer beneath it.
#[cfg(not(target_arch = "wasm32"))]
pub fn observe_back_requests(listener: impl Fn() + Send + Sync + 'static) -> BackRequestObserver {
    observe_back_signals(move |signal| {
        if signal == BackSignal::Request {
            listener();
        }
    })
}

/// Registers a callback run whenever a back request arrives. This single-threaded variant is
/// used on wasm, so the callback does not need to be `Send` or `Sync`. See the native variant
/// for the contract.
#[cfg(target_arch = "wasm32")]
pub fn observe_back_requests(listener: impl Fn() + 'static) -> BackRequestObserver {
    observe_back_signals(move |signal| {
        if signal == BackSignal::Request {
            listener();
        }
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn observe_back_signals(
    listener: impl Fn(BackSignal) + Send + Sync + 'static,
) -> BackRequestObserver {
    let id = NEXT_LISTENER_ID.next();
    if let Ok(mut listeners) = back_listeners().lock() {
        listeners.push((id, Arc::new(listener)));
    }
    BackRequestObserver { id }
}

#[cfg(target_arch = "wasm32")]
fn observe_back_signals(listener: impl Fn(BackSignal) + 'static) -> BackRequestObserver {
    let id = NEXT_LISTENER_ID.next();
    crate::thread_state::with(|state| state.back_listeners.add(id, std::rc::Rc::new(listener)));
    BackRequestObserver { id }
}

#[cfg(not(target_arch = "wasm32"))]
fn back_listeners() -> &'static Mutex<Vec<(u64, BackListener)>> {
    static LISTENERS: OnceLock<Mutex<Vec<(u64, BackListener)>>> = OnceLock::new();
    LISTENERS.get_or_init(|| Mutex::new(Vec::new()))
}

#[cfg(not(target_arch = "wasm32"))]
fn latest_back_listener() -> Option<BackListener> {
    back_listeners()
        .lock()
        .ok()
        .and_then(|listeners| listeners.last().map(|(_, listener)| Arc::clone(listener)))
}

#[cfg(target_arch = "wasm32")]
fn latest_back_listener() -> Option<BackListener> {
    crate::thread_state::with(|state| state.back_listeners.last())
}

/// A back observer installed by [`observe_back_requests`].
pub struct BackRequestObserver {
    id: u64,
}

impl Drop for BackRequestObserver {
    fn drop(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Ok(mut listeners) = back_listeners().lock() {
            listeners.retain(|(id, _)| *id != self.id);
        }
        #[cfg(target_arch = "wasm32")]
        crate::thread_state::with(|state| state.back_listeners.remove(self.id));
    }
}

/// Take (and clear) the number of pending back requests. Polled by the app; a
/// burst collapses into a count the app can coalesce.
pub fn take_back_requests() -> usize {
    BACK_REQUESTS.swap(0, Ordering::SeqCst)
}

/// Declare whether the app currently wants the platform's back control routed
/// to [`push_back_request`] instead of the platform default. Set it `true`
/// while there is in-app navigation to pop and `false` when leaving the app is
/// the right response (mirrors Compose's `BackHandler(enabled)`).
pub fn set_back_interception(enabled: bool) {
    BACK_INTERCEPTION.store(enabled, Ordering::SeqCst);
}

/// Whether the app asked to intercept the platform back control. Read by the
/// platform input path.
pub fn back_interception_enabled() -> bool {
    BACK_INTERCEPTION.load(Ordering::SeqCst)
}

static ACTIVE_BACK_HANDLERS: AtomicUsize = AtomicUsize::new(0);

/// Handles platform back requests on the UI thread while `enabled` is true.
/// Nested handlers follow stack order: the innermost active handler receives
/// the request and dropping it restores the handler beneath it.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn BackHandler(enabled: bool, on_back: impl FnMut() + 'static) {
    PredictiveBackHandler(enabled, |_| {}, on_back);
}

/// [`BackHandler`] that also follows an interactive back gesture while it
/// moves: Compose's `PredictiveBackHandler`. `on_gesture` receives each step;
/// a gesture that goes back ends in `on_back`, one that does not ends in
/// [`BackGesture::Cancelled`].
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn PredictiveBackHandler(
    enabled: bool,
    mut on_gesture: impl FnMut(BackGesture) + 'static,
    mut on_back: impl FnMut() + 'static,
) {
    let events = cranpose_core::rememberEventStream(enabled, move |sender| {
        if !enabled {
            return None;
        }
        if ACTIVE_BACK_HANDLERS.fetch_add(1, Ordering::AcqRel) == 0 {
            set_back_interception(true);
        }
        let registration = observe_back_signals(move |signal| match signal {
            BackSignal::Request => {
                let count = take_back_requests();
                if count > 0 {
                    sender.send(BackDelivery::Requests(count));
                }
            }
            BackSignal::Gesture(gesture) => sender.send(BackDelivery::Gesture(gesture)),
        });
        Some(BackInterception {
            _registration: registration,
        })
    });
    if enabled {
        cranpose_core::CollectEvents(
            events,
            enabled,
            move |delivery: BackDelivery| match delivery {
                BackDelivery::Requests(count) => {
                    for _ in 0..count {
                        on_back();
                    }
                }
                BackDelivery::Gesture(gesture) => on_gesture(gesture),
            },
        );
    }
}

/// What a back handler's event stream carries to the UI thread.
#[derive(Clone, Copy)]
enum BackDelivery {
    Requests(usize),
    Gesture(BackGesture),
}

struct BackInterception {
    _registration: BackRequestObserver,
}

impl Drop for BackInterception {
    fn drop(&mut self) {
        if ACTIVE_BACK_HANDLERS.fetch_sub(1, Ordering::AcqRel) == 1 {
            set_back_interception(false);
        }
    }
}

/// Ask the platform to close the app.
///
/// The counterpart to [`set_back_interception`]`(false)`: interception says
/// "let the platform's own back control take me out of here", and this says
/// the same thing when the app is the one that decided. An app needs it
/// whenever it owns the affordance that means "leave":
///
/// - a screen-level dismiss gesture the app draws itself. On Android a
///   `NativeActivity` consumes every pointer event on the display, so the
///   platform's window-level swipe never fires and the app's own gesture is
///   the only one there is — completing it has to close the app, and there is
///   no back key on a watch to fall back on.
/// - a Quit item in the app's own menu.
///
/// It is a request, not a teardown: the platform decides when the frame loop
/// stops, so it is safe to call from the middle of one — including from a
/// gesture's settle animation, which is where the decision usually lands.
///
/// The backend drains it on its next turn of the loop, which is the following
/// frame for the usual caller. An app that calls this from another thread while
/// the loop is parked — nothing animating, no input — should wake it the same
/// way it would for a back request; registering
/// [`observe_back_requests`] is enough, because this nudges that listener
/// too.
///
/// Platform behaviour, and where it does nothing:
///
/// - **Android**: finishes the activity, the same outcome as Compose's
///   `backDispatcher.onBackPressed()` on a screen with no `BackHandler`.
/// - **Desktop**: exits the event loop, closing the window.
/// - **iOS**: nothing. Apple's guidelines forbid an app terminating itself and
///   there is no supported API for it; the request is dropped rather than
///   faked, so an app can call this unconditionally.
/// - **Web**: nothing. A page cannot close a tab it did not open.
pub fn request_exit() {
    request_loop_exit();
    if let Some(listener) = latest_back_listener() {
        listener(BackSignal::Request);
    }
}

// Asks the loop of a platform without a host controller to end at its next
// turn, without the back signal `request_exit` also sends.
pub(crate) fn request_loop_exit() {
    EXIT_REQUESTED.store(true, Ordering::SeqCst);
}

/// Whether an exit request is outstanding, without consuming it.
///
/// For a backend whose way of closing can fail. Consuming the flag and then
/// discovering the platform call did not land loses the app's only record that
/// it wanted to close: the app stays open, the gesture the user made did
/// nothing, and nothing will ever ask again. Such a backend tests with this and
/// calls [`take_exit_request`] once the request has actually been honoured.
///
/// This is also the cheap read for a loop that runs it every turn — see
/// [`take_exit_request`].
pub fn exit_requested() -> bool {
    EXIT_REQUESTED.load(Ordering::SeqCst)
}

/// Take (and clear) a pending exit request. Drained by the platform backend.
///
/// Read before written: this runs on every turn of the platform's loop, and a
/// bare `swap` would dirty the cache line each time even with nothing to take.
/// The load is the common case by a very long way — an app asks to close once,
/// ever.
pub fn take_exit_request() -> bool {
    exit_requested() && EXIT_REQUESTED.swap(false, Ordering::SeqCst)
}

#[cfg(test)]
#[path = "tests/navigation_tests.rs"]
mod tests;
