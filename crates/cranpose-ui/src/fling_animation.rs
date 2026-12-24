//! Fling animation driver for scroll containers.
//!
//! Drives decay animation using the runtime's frame callback system.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_animation::{
    ExponentialDecaySpec, FloatDecayAnimationSpec, IOS_DECELERATION_RATE_NORMAL, Spring,
};
use cranpose_core::{
    RuntimeHandle,
    internal::{FrameCallbackRegistration, FrameClock},
};

/// Minimum release velocity (in points/sec) for `UIScrollView` to start
/// decelerating at all; below this a release just stops. Measured on the iOS
/// 26.5 Simulator: releases consistently below ~260pt/s never decelerate,
/// releases consistently above ~350pt/s always do, with a noisy transition
/// between (real touch-velocity noise near a threshold, not a measurement
/// artifact — see `ios_fling_measurement.rs`). 300 sits in that band.
pub const MIN_FLING_VELOCITY: f32 = 300.0;

const BOUNDARY_EPSILON: f32 = 0.5;

fn schedule_next_frame<F, G>(
    state: Rc<RefCell<Option<FlingAnimationState>>>,
    frame_clock: FrameClock,
    on_scroll: F,
    on_end: G,
) where
    F: Fn(f32) -> f32 + 'static,
    G: FnOnce() + 'static,
{
    let Some(run) = state
        .borrow()
        .as_ref()
        .map(|anim_state| Rc::clone(&anim_state.is_running))
    else {
        return;
    };
    let state_for_closure = Rc::clone(&state);
    let frame_clock_for_closure = frame_clock.clone();
    let on_end = RefCell::new(Some(on_end));

    let registration = frame_clock.with_frame_nanos(move |frame_time_nanos| {
        let Some((delta, is_finished)) = state_for_closure
            .borrow()
            .as_ref()
            .filter(|anim_state| anim_state.is_running.get())
            .map(|anim_state| anim_state.advance(frame_time_nanos))
        else {
            return;
        };

        // The scroll runs with the state free. A callback that the scroll
        // reaches may stop the fling. A stopped fling neither goes on nor ends.
        let consumed = if delta.abs() > 0.001 {
            on_scroll(delta)
        } else {
            0.0
        };
        let still_this_run = state_for_closure
            .borrow()
            .as_ref()
            .is_some_and(|anim_state| Rc::ptr_eq(&anim_state.is_running, &run));
        if !still_this_run {
            return;
        }

        let boundary_hit = (delta - consumed).abs() > BOUNDARY_EPSILON;
        if boundary_hit {
            run.set(false);
        }

        if !is_finished && !boundary_hit {
            if let Some(on_end_fn) = on_end.borrow_mut().take() {
                schedule_next_frame(
                    Rc::clone(&state_for_closure),
                    frame_clock_for_closure.clone(),
                    on_scroll,
                    on_end_fn,
                );
            }
        } else if let Some(end_fn) = on_end.borrow_mut().take() {
            end_fn();
        }
    });

    if let Some(anim_state) = state.borrow_mut().as_mut() {
        anim_state.registration = Some(registration);
    }
}

struct FlingAnimationState {
    initial_value: f32,
    last_value: Cell<f32>,
    initial_velocity: f32,
    start_frame_time_nanos: Cell<Option<u64>>,
    course: FlingCourse,
    registration: Option<FrameCallbackRegistration>,
    // The run's frame callback keeps a handle to it: a stop during the
    // callback's scroll ends the run.
    is_running: Rc<Cell<bool>>,
}

impl FlingAnimationState {
    // Moves the fling to `frame_time_nanos`. Returns the scroll delta of the
    // frame and whether the fling ends with it.
    fn advance(&self, frame_time_nanos: u64) -> (f32, bool) {
        let start_time = match self.start_frame_time_nanos.get() {
            Some(value) => value,
            None => {
                self.start_frame_time_nanos.set(Some(frame_time_nanos));
                frame_time_nanos
            }
        };

        let play_time_nanos = frame_time_nanos.saturating_sub(start_time) as i64;

        let decay = &self.course.decay;
        let is_finished =
            play_time_nanos >= decay.get_duration_nanos(self.initial_value, self.initial_velocity);
        let new_value = if is_finished {
            self.course.rest
        } else {
            decay.get_value_from_nanos(play_time_nanos, self.initial_value, self.initial_velocity)
        };

        let last = self.last_value.get();
        let delta = new_value - last;
        self.last_value.set(new_value);

        if is_finished {
            self.is_running.set(false);
        }
        (delta, is_finished)
    }
}

/// Drives a fling (decay) animation on a scroll target.
///
/// Each frame, it calculates the scroll DELTA based on the decay curve
/// and applies it to the scroll target via the provided callback.
pub struct FlingAnimation {
    state: Rc<RefCell<Option<FlingAnimationState>>>,
    frame_clock: FrameClock,
}

impl FlingAnimation {
    /// Creates a new fling animation driver.
    pub fn new(runtime: RuntimeHandle) -> Self {
        Self {
            state: Rc::new(RefCell::new(None)),
            frame_clock: runtime.frame_clock(),
        }
    }

    /// Starts a fling animation with the given velocity.
    ///
    /// # Arguments
    /// * `initial_value` - Current scroll position (used as reference)
    /// * `velocity` - Initial velocity in px/sec (from VelocityTracker)
    /// * `on_scroll` - Callback invoked each frame with scroll DELTA (not absolute position)
    /// * `on_end` - Callback invoked when animation completes
    pub fn start_fling<F, G>(&self, initial_value: f32, velocity: f32, on_scroll: F, on_end: G)
    where
        F: Fn(f32) -> f32 + 'static,
        G: FnOnce() + 'static,
    {
        let free = FlingCourse::free(initial_value, velocity);
        self.start_course(free, initial_value, velocity, on_scroll, on_end);
    }

    // `start_fling` that slows down and rests as `course` says.
    pub(crate) fn start_course<F, G>(
        &self,
        course: FlingCourse,
        initial_value: f32,
        velocity: f32,
        on_scroll: F,
        on_end: G,
    ) where
        F: Fn(f32) -> f32 + 'static,
        G: FnOnce() + 'static,
    {
        self.cancel();

        if velocity.abs() < MIN_FLING_VELOCITY {
            on_end();
            return;
        }

        let anim_state = FlingAnimationState {
            initial_value,
            last_value: Cell::new(initial_value),
            initial_velocity: velocity,
            start_frame_time_nanos: Cell::new(None),
            course,
            registration: None,
            is_running: Rc::new(Cell::new(true)),
        };

        *self.state.borrow_mut() = Some(anim_state);

        schedule_next_frame(
            Rc::clone(&self.state),
            self.frame_clock.clone(),
            on_scroll,
            on_end,
        );
    }

    /// Stops a running fling at once and drops its frame callback. `on_end` does not run.
    pub fn cancel(&self) {
        if let Some(state) = self.state.borrow_mut().take() {
            state.is_running.set(false);
            drop(state.registration);
        }
    }

    /// Returns true if a fling animation is currently running.
    pub fn is_running(&self) -> bool {
        self.state
            .borrow()
            .as_ref()
            .is_some_and(|s| s.is_running.get())
    }
}

impl Clone for FlingAnimation {
    fn clone(&self) -> Self {
        Self {
            state: Rc::clone(&self.state),
            frame_clock: self.frame_clock.clone(),
        }
    }
}

/// Predicts where a fling starting at `initial_value` with `velocity` would
/// naturally come to rest, using the same decay physics as
/// [`FlingAnimation::start_fling`]. Settle policies remap this proposed rest
/// position before the deceleration starts (the `UIScrollView
/// targetContentOffset` analog).
pub fn fling_rest_position(initial_value: f32, velocity: f32) -> f32 {
    if velocity.abs() < MIN_FLING_VELOCITY {
        return initial_value;
    }
    let spec = ExponentialDecaySpec::new(IOS_DECELERATION_RATE_NORMAL);
    spec.get_target_value(initial_value, velocity)
}

// A settle policy that keeps the way of a fling within this factor of a free
// one's leaves it a fling.
const RETARGETED_WAY: f32 = 2.0;

// How a fling slows down and where it rests.
#[derive(Clone, Copy)]
pub(crate) struct FlingCourse {
    decay: ExponentialDecaySpec,
    rest: f32,
}

impl FlingCourse {
    // The course of a fling from `from` that nothing changes.
    pub(crate) fn free(from: f32, velocity: f32) -> Self {
        Self {
            decay: ExponentialDecaySpec::default(),
            rest: fling_rest_position(from, velocity),
        }
    }

    // The course that rests at `target`, as a `UIScrollView` takes it with a
    // changed `targetContentOffset`: the velocity starts as it is and falls
    // faster or slower. `None` for a way that no fling takes.
    pub(crate) fn to(target: f32, from: f32, velocity: f32) -> Option<Self> {
        let free = fling_rest_position(0.0, velocity);
        let part = (target - from) / free;
        let is_fling = free != 0.0 && (1.0 / RETARGETED_WAY..=RETARGETED_WAY).contains(&part);
        is_fling.then(|| Self {
            decay: ExponentialDecaySpec::new(IOS_DECELERATION_RATE_NORMAL.powf(1.0 / part)),
            rest: target,
        })
    }
}

/// Damped-spring parameters for a [`SettleAnimation`]. `advance_spring_displacement`
/// already generalizes over damping ratio, so the two settle use cases in
/// this crate share one scheduler and differ only in these two numbers.
#[derive(Debug, Clone, Copy)]
pub struct SpringParams {
    /// Spring stiffness with a mass of 1. A higher value pulls toward the target faster.
    pub stiffness: f32,
    /// Damping ratio. Below 1 the spring overshoots the target, at 1 it settles without overshoot,
    /// above 1 it settles more slowly.
    pub damping_ratio: f32,
}

impl SpringParams {
    /// Settle-policy remapping (e.g. the liquid nav bar's title-collapse
    /// snap): critically damped, settling in ≈0.35s, the iOS large-title
    /// snap feel.
    pub const SETTLE_POLICY: Self = Self {
        stiffness: 300.0,
        damping_ratio: 1.0,
    };

    // Compose's `spring()` without arguments, which `animateScrollBy`,
    // `animateScrollToItem` and `animateScrollToPage` take.
    pub(crate) const SCROLL_TO: Self = Self {
        stiffness: Spring::StiffnessMedium,
        damping_ratio: Spring::DampingRatioNoBouncy,
    };

    /// Overscroll bounce-back: the spring a scroll container's rubber-banded
    /// offset relaxes through once the finger releases (or a fling's own
    /// velocity decays) while still past the edge. Fit to a `UIScrollView`
    /// bounce-back trace recorded on the iOS 26.5 Simulator (drag past the
    /// top edge, hold to zero velocity, release: -177pt to rest in 667ms) —
    /// see `ios_fling_measurement.rs`. Overdamped rather than critical: a
    /// critically-damped ζ=1 spring at the same stiffness overshoots the
    /// measured curve's shape by 15-20x; this (stiffness, damping_ratio) pair
    /// was fit by least squares against the recorded trace, residual ≤2.9pt
    /// (mean 0.79pt) against a 177pt swing.
    pub const OVERSCROLL_BOUNCE: Self = Self {
        stiffness: 1909.69,
        damping_ratio: 2.71,
    };
}

const SETTLE_REST_DISTANCE: f32 = 0.1;
const SETTLE_REST_VELOCITY: f32 = 4.0;

struct SettleAnimationState {
    /// The distance left to the target, held apart from the scroll offset so
    /// a settle far down a list keeps the fractions the offset cannot.
    displacement: Cell<f32>,
    velocity: Cell<f32>,
    params: SpringParams,
    rest_within: f32,
    last_frame_time_nanos: Cell<Option<u64>>,
    registration: Option<FrameCallbackRegistration>,
    // The run's frame callback keeps a handle to it: a stop during the
    // callback's scroll ends the run.
    is_running: Rc<Cell<bool>>,
}

impl SettleAnimationState {
    // Moves the spring to `frame_time_nanos`. Returns the scroll delta of the
    // frame and whether the settle comes to rest with it.
    fn advance(&self, frame_time_nanos: u64) -> (f32, bool) {
        let dt = match self.last_frame_time_nanos.get() {
            Some(last) => (frame_time_nanos.saturating_sub(last) as f32) / 1_000_000_000.0,
            None => 0.0,
        };
        self.last_frame_time_nanos.set(Some(frame_time_nanos));

        let displacement = self.displacement.get();
        let (mut next_displacement, next_velocity) =
            cranpose_animation::advance_spring_displacement(
                displacement,
                self.velocity.get(),
                self.params.damping_ratio,
                self.params.stiffness,
                dt.max(0.0),
            );

        let distance = next_displacement.abs();
        let is_finished = distance < self.rest_within
            || (distance < SETTLE_REST_DISTANCE && next_velocity.abs() < SETTLE_REST_VELOCITY);
        if is_finished {
            next_displacement = 0.0;
            self.is_running.set(false);
        }

        self.displacement.set(next_displacement);
        self.velocity.set(next_velocity);
        (next_displacement - displacement, is_finished)
    }
}

pub(crate) struct SettleEnd {
    pub(crate) velocity: f32,
    pub(crate) hit_boundary: bool,
}

/// Drives a damped spring toward a settle target on a scroll container,
/// taking over the gesture's release velocity so a policy-adjusted rest
/// position (or an overscroll bounce-back) still reads as one continuous
/// deceleration.
pub struct SettleAnimation {
    state: Rc<RefCell<Option<SettleAnimationState>>>,
    frame_clock: FrameClock,
    params: SpringParams,
    // The distance to the target from which a run ends, however fast it is.
    // Zero for a spring that may pass its target.
    rest_within: f32,
}

impl SettleAnimation {
    /// Creates a settle animation that runs on the frame clock of `runtime` with the spring
    /// `params`.
    pub fn new(runtime: RuntimeHandle, params: SpringParams) -> Self {
        Self {
            state: Rc::new(RefCell::new(None)),
            frame_clock: runtime.frame_clock(),
            params,
            rest_within: 0.0,
        }
    }

    pub(crate) fn resting_within(self, distance: f32) -> Self {
        Self {
            rest_within: distance,
            ..self
        }
    }

    pub(crate) fn start_settle<F, G>(
        &self,
        initial_value: f32,
        initial_velocity: f32,
        target: f32,
        on_scroll: F,
        on_end: G,
    ) where
        F: Fn(f32) -> f32 + 'static,
        G: FnOnce(SettleEnd) + 'static,
    {
        self.cancel();
        *self.state.borrow_mut() = Some(SettleAnimationState {
            displacement: Cell::new(initial_value - target),
            velocity: Cell::new(initial_velocity),
            params: self.params,
            rest_within: self.rest_within,
            last_frame_time_nanos: Cell::new(None),
            registration: None,
            is_running: Rc::new(Cell::new(true)),
        });
        schedule_next_settle_frame(
            Rc::clone(&self.state),
            self.frame_clock.clone(),
            on_scroll,
            on_end,
        );
    }

    // Puts the target of a running settle `distance` from where it stands. The
    // speed stays.
    pub(crate) fn aim(&self, distance: f32) {
        if let Some(run) = self.state.borrow().as_ref() {
            run.displacement.set(-distance);
        }
    }

    /// Stops a running settle at once and drops its frame callback. The end callback does not run.
    pub fn cancel(&self) {
        if let Some(state) = self.state.borrow_mut().take() {
            state.is_running.set(false);
            drop(state.registration);
        }
    }

    /// Returns true while a settle animation is running.
    pub fn is_running(&self) -> bool {
        self.state
            .borrow()
            .as_ref()
            .is_some_and(|s| s.is_running.get())
    }
}

impl Clone for SettleAnimation {
    fn clone(&self) -> Self {
        Self {
            state: Rc::clone(&self.state),
            frame_clock: self.frame_clock.clone(),
            ..*self
        }
    }
}

fn schedule_next_settle_frame<F, G>(
    state: Rc<RefCell<Option<SettleAnimationState>>>,
    frame_clock: FrameClock,
    on_scroll: F,
    on_end: G,
) where
    F: Fn(f32) -> f32 + 'static,
    G: FnOnce(SettleEnd) + 'static,
{
    let Some(run) = state
        .borrow()
        .as_ref()
        .map(|anim_state| Rc::clone(&anim_state.is_running))
    else {
        return;
    };
    let state_for_closure = Rc::clone(&state);
    let frame_clock_for_closure = frame_clock.clone();
    let on_end = RefCell::new(Some(on_end));

    let registration = frame_clock.with_frame_nanos(move |frame_time_nanos| {
        let Some((delta, is_finished)) = state_for_closure
            .borrow()
            .as_ref()
            .filter(|anim_state| anim_state.is_running.get())
            .map(|anim_state| anim_state.advance(frame_time_nanos))
        else {
            return;
        };

        // The scroll runs with the state free. A callback that the scroll
        // reaches may stop the settle. A stopped settle neither goes on nor
        // ends.
        let consumed = if delta.abs() > 0.0001 {
            on_scroll(delta)
        } else {
            delta
        };
        let Some(velocity) = state_for_closure
            .borrow()
            .as_ref()
            .filter(|anim_state| Rc::ptr_eq(&anim_state.is_running, &run))
            .map(|anim_state| anim_state.velocity.get())
        else {
            return;
        };

        let boundary_hit = (delta - consumed).abs() > BOUNDARY_EPSILON;
        if boundary_hit {
            run.set(false);
        }

        if !is_finished && !boundary_hit {
            if let Some(on_end_fn) = on_end.borrow_mut().take() {
                schedule_next_settle_frame(
                    Rc::clone(&state_for_closure),
                    frame_clock_for_closure.clone(),
                    on_scroll,
                    on_end_fn,
                );
            }
        } else if let Some(end_fn) = on_end.borrow_mut().take() {
            end_fn(SettleEnd {
                velocity,
                hit_boundary: boundary_hit,
            });
        }
    });

    if let Some(anim_state) = state.borrow_mut().as_mut() {
        anim_state.registration = Some(registration);
    }
}

#[cfg(test)]
#[path = "tests/fling_animation_tests.rs"]
mod tests;
