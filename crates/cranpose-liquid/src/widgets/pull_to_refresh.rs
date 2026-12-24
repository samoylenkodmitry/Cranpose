//! Pull to refresh over a scrolling list, as Compose's `PullToRefreshBox`.

use std::{
    cell::{Cell, RefCell},
    f32::consts::PI,
    rc::Rc,
};

use cranpose_animation::{Animatable, AnimationSpec, AnimationType, Easing, spring};
use cranpose_core::{
    MutableState, RuntimeHandle, State, remember, rememberMutableStateOf, with_current_composer,
};
use cranpose_foundation::SemanticsCustomAction;
use cranpose_macros::composable;
use cranpose_ui::{
    Axis, DrawScope, Modifier, NestedScroll, NestedScrollConnection, NestedScrollSource, Point,
    Size,
    widgets::{Box, BoxSpec},
};
use cranpose_ui_graphics::Color;

use super::{
    LiquidActivityIndicatorSize,
    activity_indicator::{SPOKES, rememberWheelHead, spokes_behind},
    menu_morph::smoothstep,
};
use crate::theme::liquid_colors;

// UIRefreshControl, measured on the iOS 27.2 simulator at 60 frames a second.
// The list follows the finger for 60 points and stretches from there as a
// scroll view does: `STRETCH` sets how fast it falls behind the finger. While
// it refreshes it rests 60 points down.
const REFRESHING_TRAVEL: f32 = 60.0;
const STRETCH: f32 = 0.55;
// The travel that starts a refresh, while the finger is still down. The first
// spoke comes in from `FIRST_LIGHT` on and is full there.
const THRESHOLD: f32 = 174.0;
const FIRST_LIGHT: f32 = 9.0;
// The wheel: the medium activity indicator's at 1.45 times its size, with its
// middle at a fixed place of the box. The list uncovers it.
const WHEEL_SCALE: f32 = 1.45;
const WHEEL_MIDDLE: f32 = 30.0;
const WHEEL_LIGHT: WheelInk = WheelInk {
    color: Color::from_rgba_u8(0, 0, 0, 143),
    app_start: 255.0 / 143.0,
};
const WHEEL_DARK: WheelInk = WheelInk {
    color: Color::from_rgba_u8(235, 235, 245, 142),
    app_start: 0.0,
};
// While the list refreshes, the head moves by a whole spoke eight times a
// second and each spoke behind it is fainter by a seventh. The full wheel of
// the start fades into that by `arrival` and makes half a turn on the way. After
// a pull the head keeps 56 % of the light.
const TURN_MILLIS: u64 = 1_000;
const PULLED_SHARE: f32 = 0.5625;
// The way back up after a refresh. The wheel shrinks and turns by another
// half turn with it.
const RETURN_MILLIS: u64 = 300;

// A released list loses 9.26 times its distance a second from the first frame
// on, as a scroll view does. An overdamped spring does the same: its other rate,
// 200 a second, ends within the first frame.
fn rebound() -> AnimationType {
    spring(2.4313, 1_852.0)
}

fn glide() -> AnimationType {
    AnimationType::Tween(AnimationSpec::tween(RETURN_MILLIS, Easing::EaseInOut))
}

// The travel of the list for a finger that moved down by `finger` since the list
// stood at its top.
fn stretched(finger: f32, viewport: f32) -> f32 {
    let over = finger - REFRESHING_TRAVEL;
    if over <= 0.0 {
        return finger;
    }
    let viewport = viewport.max(1.0);
    REFRESHING_TRAVEL + viewport * (1.0 - 1.0 / (over * STRETCH / viewport + 1.0))
}

// The way of the finger that holds the list at `travel`.
fn unstretched(travel: f32, viewport: f32) -> f32 {
    let over = travel - REFRESHING_TRAVEL;
    if over <= 0.0 {
        return travel;
    }
    // A viewport that got shorter on the way can end above the list.
    let viewport = viewport.max(1.0);
    let share = (over / viewport).min(0.9);
    REFRESHING_TRAVEL + viewport / STRETCH * (1.0 / (1.0 - share) - 1.0)
}

// The color of the wheel. A refresh that the app starts first shows all spokes
// in black, with `app_start` times the light of the color. A dark page hides
// them.
#[derive(Clone, Copy)]
struct WheelInk {
    color: Color,
    app_start: f32,
}

// What started the refresh that the wheel shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Start {
    Pull,
    App,
}

impl Start {
    fn arrival(self) -> AnimationType {
        spring(
            1.0,
            match self {
                Self::Pull => 7.62,
                Self::App => 4.84,
            },
        )
    }
}

// The pull that the connection tracks and the wheel that it drives.
struct Pull {
    travel: RefCell<Animatable<f32>>,
    // The way of the finger in this drag, 0 between drags.
    finger: Cell<f32>,
    // This drag, or the last one, started a refresh.
    activated: Cell<bool>,
    refreshing: Cell<bool>,
    // `None` while a pull lights the spokes. A refresh sets it. It stays until
    // the next pull, so the wheel leaves as it turned.
    turning: Cell<Option<Start>>,
    arrival: RefCell<Animatable<f32>>,
    // How far the list had opened when the last refresh ended, 1 for all of it.
    // The wheel that leaves shrinks from there.
    opened: Cell<f32>,
    // The head that the wheel drew last. A wheel that leaves keeps it.
    head: Cell<f32>,
    viewport: MutableState<Size>,
    on_refresh: RefCell<Rc<dyn Fn()>>,
}

impl Pull {
    fn new(runtime: RuntimeHandle, viewport: MutableState<Size>) -> Self {
        Self {
            travel: RefCell::new(Animatable::new(0.0, runtime.clone())),
            finger: Cell::new(0.0),
            activated: Cell::new(false),
            refreshing: Cell::new(false),
            turning: Cell::new(None),
            arrival: RefCell::new(Animatable::new(1.0, runtime)),
            opened: Cell::new(1.0),
            head: Cell::new(0.0),
            viewport,
            on_refresh: RefCell::new(Rc::new(|| {})),
        }
    }

    // Where the list stands between drags.
    fn rest(&self) -> f32 {
        if self.refreshing.get() {
            REFRESHING_TRAVEL
        } else {
            0.0
        }
    }

    fn pull_by(&self, delta: f32) {
        let viewport = self.viewport.get_non_reactive().height;
        let mut finger = self.finger.get();
        if finger <= 0.0 {
            // The drag takes over a list that still moves to its rest.
            finger = unstretched(self.travel(), viewport);
            self.activated.set(false);
            self.turning.set(None);
        }
        finger += delta;
        self.finger.set(finger);
        let travel = stretched(finger, viewport);
        self.travel.borrow_mut().snapTo(travel);
        if travel >= THRESHOLD && !self.refreshing.get() && !self.activated.replace(true) {
            let on_refresh = Rc::clone(&self.on_refresh.borrow());
            on_refresh();
        }
    }

    fn settle(&self, motion: AnimationType) {
        self.travel.borrow_mut().animateTo(self.rest(), motion);
    }

    // The app started or ended a refresh.
    fn set_refreshing(&self, refreshing: bool) {
        if self.refreshing.replace(refreshing) == refreshing {
            return;
        }
        let mut motion = glide();
        if refreshing {
            // The app starts any refresh after the first of a pull.
            let start = if self.activated.get() && self.turning.get().is_none() {
                motion = rebound();
                Start::Pull
            } else {
                Start::App
            };
            self.turning.set(Some(start));
            let mut shown = self.arrival.borrow_mut();
            shown.snapTo(0.0);
            shown.animateTo(1.0, start.arrival());
        } else {
            self.opened.set(self.opening());
        }
        if self.finger.get() <= 0.0 {
            self.settle(motion);
        }
    }

    fn travel(&self) -> f32 {
        self.travel.borrow().state().value()
    }

    // The share of its place in the gap that the wheel has.
    fn opening(&self) -> f32 {
        (self.travel() / REFRESHING_TRAVEL).min(1.0)
    }
}

// A list at its top hands the rest of a downward drag to the pull. An
// upward drag first takes the pull back.
struct PullConnection(Rc<Pull>);

impl NestedScrollConnection for PullConnection {
    fn on_pre_scroll(&self, axis: Axis, available: f32, source: NestedScrollSource) -> f32 {
        let pull = &self.0;
        let over = pull.finger.get() - pull.rest();
        if axis != Axis::Vertical
            || source != NestedScrollSource::Drag
            || over <= 0.0
            || available >= 0.0
        {
            return 0.0;
        }
        let taken = available.max(-over);
        pull.pull_by(taken);
        taken
    }

    fn on_post_scroll(
        &self,
        axis: Axis,
        _consumed: f32,
        available: f32,
        source: NestedScrollSource,
    ) -> f32 {
        let pull = &self.0;
        if axis != Axis::Vertical
            || source != NestedScrollSource::Drag
            || available <= 0.0
            || (pull.refreshing.get() && pull.finger.get() <= 0.0)
        {
            return 0.0;
        }
        pull.pull_by(available);
        available
    }

    fn on_pre_fling(&self, axis: Axis, velocity: f32) -> f32 {
        let pull = &self.0;
        if axis != Axis::Vertical || pull.finger.get() <= 0.0 {
            return 0.0;
        }
        let over = pull.finger.replace(0.0) - pull.rest();
        pull.settle(rebound());
        if over > 0.0 { velocity } else { 0.0 }
    }
}

/// Wraps a scrolling list that refreshes when pulled down from its top.
/// A pull past the threshold calls `on_refresh` while the finger is still
/// down. The app sets `refreshing` while it loads, then clears it.
/// Screen readers cannot pull, so the list offers them an action named
/// `refresh_label` ("Refresh", in the app's language) that refreshes it.
///
/// Compose's `PullToRefreshBox(isRefreshing, onRefresh)`.
#[composable]
pub fn LiquidPullToRefreshBox(
    modifier: Modifier,
    refreshing: bool,
    refresh_label: impl Into<String>,
    on_refresh: impl Fn() + 'static,
    content: impl Fn() + 'static,
) {
    let viewport = rememberMutableStateOf(|| Size::ZERO);
    let pull = with_current_composer(|composer| {
        let runtime = composer.runtime_handle();
        composer
            .remember(move || Rc::new(Pull::new(runtime, viewport)))
            .with(Rc::clone)
    });
    let on_refresh: Rc<dyn Fn()> = Rc::new(on_refresh);
    *pull.on_refresh.borrow_mut() = Rc::clone(&on_refresh);
    pull.set_refreshing(refreshing);
    let connection = remember({
        let pull = Rc::clone(&pull);
        move || Rc::new(PullConnection(pull)) as Rc<dyn NestedScrollConnection>
    })
    .with(Rc::clone);
    let action = SemanticsCustomAction::new(refresh_label.into(), move || on_refresh());
    // The wheel draws behind the list, which moves down with the pull. Only a
    // refreshing list turns it, so an idle list draws nothing new.
    let head = refreshing.then(|| rememberWheelHead(TURN_MILLIS, SPOKES));
    let ink = if liquid_colors().is_dark {
        WHEEL_DARK
    } else {
        WHEEL_LIGHT
    };
    let container = modifier
        .clip_to_bounds()
        .report_size_state(viewport)
        .semantics(move |config| config.custom_actions.push(action.clone()))
        .draw_behind(wheel(Rc::clone(&pull), ink, head));
    let content: Rc<dyn Fn()> = Rc::new(content);
    Box(container, BoxSpec::default(), move || {
        let moved = Rc::clone(&pull);
        let (connection, content) = (Rc::clone(&connection), Rc::clone(&content));
        Box(
            Modifier::empty().offset_with(move || Point::new(0.0, moved.travel())),
            BoxSpec::default(),
            move || NestedScroll(Rc::clone(&connection), || content()),
        );
    });
}

// The wheel in the gap over the list. A pull lights its spokes one after the
// other, a refresh turns it.
fn wheel(
    pull: Rc<Pull>,
    ink: WheelInk,
    head: Option<State<f32>>,
) -> impl Fn(&mut dyn DrawScope) + 'static {
    let full = LiquidActivityIndicatorSize::Medium
        .wheel()
        .scaled(WHEEL_SCALE);
    move |scope| {
        let travel = pull.travel();
        if travel <= 0.0 {
            return;
        }
        let turning = pull.turning.get();
        // The wheel fades in as the list opens and shrinks as it closes.
        let (size, light) = match turning {
            None => (1.0, 1.0),
            Some(_) if pull.refreshing.get() => (1.0, pull.opening()),
            Some(_) => {
                let opened = pull.opened.get();
                (pull.opening() / opened.max(f32::EPSILON), opened)
            }
        };
        let wheel = full.scaled(size);
        let left = (scope.size().width - wheel.side) * 0.5;
        let top = WHEEL_MIDDLE - wheel.side * 0.5;
        scope.translate(left, top, &mut |scope| match turning {
            None => {
                let first = smoothstep(FIRST_LIGHT, THRESHOLD, travel);
                wheel.draw(scope, ink.color, 0.0, |spoke| {
                    first * (1.0 - spoke * (1.0 - first))
                });
            }
            Some(start) => {
                if let Some(head) = head {
                    pull.head.set(head.get());
                }
                let head = pull.head.get();
                let arrival = pull.arrival.borrow().state().value();
                let (full, share) = match start {
                    Start::Pull => (1.0, PULLED_SHARE),
                    Start::App => (ink.app_start, 1.0),
                };
                let last = f32::from(SPOKES) - 1.0;
                wheel.draw(scope, ink.color, PI * (arrival + 1.0 - size), |spoke| {
                    let turning = share * (1.0 - spokes_behind(head, spoke) / last);
                    light * (full + (turning - full) * arrival)
                });
            }
        });
    }
}
