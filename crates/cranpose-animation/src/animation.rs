//! Animation system for Cranpose
//!
//! Provides time-based animations with easing curves and spring physics.
//!
//! Note: This module uses camelCase for method names (animateTo, snapTo) to maintain
//! 1:1 API parity with Jetpack Compose.

#![expect(non_snake_case, reason = "names follow Compose's casing")]
#![expect(non_upper_case_globals, reason = "Compose's easing names")]

use std::{cell::RefCell, marker::PhantomData, rc::Rc};

use cranpose_core::{
    Owned, OwnedMutableState, RuntimeHandle, State, internal::FrameCallbackRegistration,
    with_current_composer,
};

use crate::easing::Easing;

/// Trait for types that can be linearly interpolated.
pub trait Lerp {
    /// The value `fraction` of the way from `self` to `target`: `self` at
    /// `0.0`, `target` at `1.0`, and past them outside that range.
    fn lerp(&self, target: &Self, fraction: f32) -> Self;
}

impl Lerp for f32 {
    fn lerp(&self, target: &Self, fraction: f32) -> Self {
        self + (target - self) * fraction
    }
}

impl Lerp for f64 {
    fn lerp(&self, target: &Self, fraction: f32) -> Self {
        self + (target - self) * fraction as Self
    }
}

/// Values springs can animate: fixed-dimension float vectors (at most
/// [`SPRING_MAX_DIMENSIONS`]), mirroring Compose's `AnimationVector1D..4D`.
///
/// The spring integrates each dimension independently **in value space** —
/// velocity is expressed in value units per second — so retargeting an
/// animation mid-flight keeps the physical velocity (no hitch), and gestures
/// can hand their release velocity to [`Animatable::animate_to_with_velocity`].
pub trait SpringScalar: Lerp + Clone + PartialEq {
    /// Number of animated dimensions (1..=4).
    const DIMENSIONS: usize;

    /// Reads dimension `index` (`index < Self::DIMENSIONS`).
    fn dimension(&self, index: usize) -> f32;

    /// Rebuilds a value from per-dimension floats (indices beyond
    /// [`Self::DIMENSIONS`] are ignored).
    fn from_dimensions(dimensions: [f32; SPRING_MAX_DIMENSIONS]) -> Self;
}

/// Upper bound on [`SpringScalar::DIMENSIONS`].
pub const SPRING_MAX_DIMENSIONS: usize = 4;

/// Advances one damped-harmonic-oscillator dimension by `dt` seconds using the
/// closed-form solution for unit mass (`ω = √stiffness`, damping `c = 2ζω`).
/// Returns the new `(value, velocity)`; exact for any `dt`, so springs stay
/// correct across dropped frames and long pauses.
pub fn advance_spring(
    value: f32,
    velocity: f32,
    target: f32,
    damping_ratio: f32,
    stiffness: f32,
    dt: f32,
) -> (f32, f32) {
    let (displacement, velocity) =
        advance_spring_displacement(value - target, velocity, damping_ratio, stiffness, dt);
    (target + displacement, velocity)
}

/// Advances a spring held as its displacement from the target, returning the
/// new `(displacement, velocity)`. A caller that carries the displacement
/// from frame to frame keeps the precision a value near a large target
/// cannot hold, so the spring still comes to rest when a frame moves it by
/// less than the value's resolution.
pub fn advance_spring_displacement(
    displacement: f32,
    velocity: f32,
    damping_ratio: f32,
    stiffness: f32,
    dt: f32,
) -> (f32, f32) {
    let omega = stiffness.max(f32::EPSILON).sqrt();
    let zeta = damping_ratio.max(0.0);

    if (zeta - 1.0).abs() < 1e-4 {
        let c1 = displacement;
        let c2 = velocity + omega * displacement;
        let decay = (-omega * dt).exp();
        let next_displacement = (c1 + c2 * dt) * decay;
        let next_velocity = (c2 - omega * (c1 + c2 * dt)) * decay;
        (next_displacement, next_velocity)
    } else if zeta < 1.0 {
        let omega_d = omega * (1.0 - zeta * zeta).sqrt();
        let decay = (-zeta * omega * dt).exp();
        let (sin, cos) = (omega_d * dt).sin_cos();
        let a = displacement;
        let b = (velocity + zeta * omega * displacement) / omega_d;
        let next_displacement = decay * (a * cos + b * sin);
        let next_velocity = decay
            * ((b * omega_d - a * zeta * omega) * cos - (a * omega_d + b * zeta * omega) * sin);
        (next_displacement, next_velocity)
    } else {
        let root = (zeta * zeta - 1.0).sqrt();
        let r1 = -omega * (zeta - root);
        let r2 = -omega * (zeta + root);
        let c2 = (velocity - r1 * displacement) / (r2 - r1);
        let c1 = displacement - c2;
        let e1 = (r1 * dt).exp();
        let e2 = (r2 * dt).exp();
        (c1 * e1 + c2 * e2, c1 * r1 * e1 + c2 * r2 * e2)
    }
}

impl SpringScalar for f32 {
    const DIMENSIONS: usize = 1;

    fn dimension(&self, _index: usize) -> f32 {
        *self
    }

    fn from_dimensions(dimensions: [f32; SPRING_MAX_DIMENSIONS]) -> Self {
        dimensions[0]
    }
}

impl SpringScalar for f64 {
    const DIMENSIONS: usize = 1;

    fn dimension(&self, _index: usize) -> f32 {
        *self as f32
    }

    fn from_dimensions(dimensions: [f32; SPRING_MAX_DIMENSIONS]) -> Self {
        Self::from(dimensions[0])
    }
}

/// Animation specification combining duration and easing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnimationSpec {
    /// Duration in milliseconds.
    pub duration_millis: u64,
    /// Easing function to apply.
    pub easing: Easing,
    /// Delay before starting animation in milliseconds.
    pub delay_millis: u64,
}

impl AnimationSpec {
    /// Create a tween animation with duration and easing.
    pub fn tween(duration_millis: u64, easing: Easing) -> Self {
        Self {
            duration_millis,
            easing,
            delay_millis: 0,
        }
    }

    /// Create a linear tween animation.
    pub fn linear(duration_millis: u64) -> Self {
        Self::tween(duration_millis, Easing::LinearEasing)
    }

    /// Creates a tween that exposes `step_count` evenly spaced values.
    ///
    /// # Panics
    ///
    /// Panics when `step_count` is zero.
    pub fn stepped(duration_millis: u64, step_count: u32) -> Self {
        assert!(step_count > 0, "step_count must be greater than zero");
        Self::tween(duration_millis, Easing::Steps(step_count))
    }

    /// Add a delay before the animation starts.
    pub fn with_delay(mut self, delay_millis: u64) -> Self {
        self.delay_millis = delay_millis;
        self
    }
}

impl Default for AnimationSpec {
    fn default() -> Self {
        Self::tween(300, Easing::FastOutSlowInEasing)
    }
}

/// Repeat mode for infinite animations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatMode {
    /// Restart from the beginning each cycle.
    Restart,
    /// Reverse direction every other cycle.
    Reverse,
}

/// Start offset type for infinite animations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartOffsetType {
    /// Delay the start by the specified offset.
    Delay,
    /// Fast forward the start by the specified offset.
    FastForward,
}

/// Start offset configuration for infinite animations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartOffset {
    /// Offset in milliseconds.
    pub offset_millis: i64,
    /// Offset behavior (delay or fast-forward).
    pub offset_type: StartOffsetType,
}

impl Default for StartOffset {
    fn default() -> Self {
        Self {
            offset_millis: 0,
            offset_type: StartOffsetType::Delay,
        }
    }
}

/// Infinite repeatable animation spec built from a duration-based animation.
#[derive(Debug, Clone, PartialEq)]
pub struct InfiniteRepeatableSpec<T> {
    /// Base animation used for each iteration.
    pub animation: AnimationSpec,
    /// Repeat mode (restart or reverse).
    pub repeat_mode: RepeatMode,
    /// Start offset applied before the first iteration.
    pub initial_start_offset: StartOffset,
    _marker: PhantomData<fn() -> T>,
}

/// Creates an infinite repeatable animation spec.
pub fn infiniteRepeatable<T>(
    animation: AnimationSpec,
    repeat_mode: RepeatMode,
    initial_start_offset: StartOffset,
) -> InfiniteRepeatableSpec<T> {
    InfiniteRepeatableSpec {
        animation,
        repeat_mode,
        initial_start_offset,
        _marker: PhantomData,
    }
}

/// Spring animation configuration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpringSpec {
    /// Damping ratio. 1.0 = critically damped, < 1.0 = under-damped (bouncy), > 1.0 = over-damped.
    pub damping_ratio: f32,
    /// Stiffness constant. Higher values = faster animation.
    pub stiffness: f32,
    /// Velocity threshold to stop animation.
    pub velocity_threshold: f32,
    /// Position threshold to stop animation.
    pub position_threshold: f32,
    /// Delay before the spring begins advancing.
    pub delay_millis: u64,
}

impl SpringSpec {
    /// Create a spring with explicit Compose-style physics constants.
    pub fn new(damping_ratio: f32, stiffness: f32) -> Self {
        Self {
            damping_ratio,
            stiffness,
            velocity_threshold: 0.1,
            position_threshold: 0.01,
            delay_millis: 0,
        }
    }

    /// Add a delay before the spring starts integrating.
    pub fn with_delay(mut self, delay_millis: u64) -> Self {
        self.delay_millis = delay_millis;
        self
    }

    /// Create a spring with default material design values.
    pub fn default_spring() -> Self {
        Self {
            damping_ratio: 1.0,
            stiffness: 1500.0,
            velocity_threshold: 0.1,
            position_threshold: 0.01,
            delay_millis: 0,
        }
    }

    /// Create a bouncy spring.
    pub fn bouncy() -> Self {
        Self {
            damping_ratio: 0.5,
            stiffness: 1500.0,
            velocity_threshold: 0.1,
            position_threshold: 0.01,
            delay_millis: 0,
        }
    }

    /// Create a stiff spring (fast, no bounce).
    pub fn stiff() -> Self {
        Self {
            damping_ratio: 1.0,
            stiffness: 3000.0,
            velocity_threshold: 0.1,
            position_threshold: 0.01,
            delay_millis: 0,
        }
    }
}

impl Default for SpringSpec {
    fn default() -> Self {
        Self::default_spring()
    }
}

/// Compose-compatible spring constants.
pub struct Spring;

impl Spring {
    /// A spring that comes to rest without passing its target.
    pub const DampingRatioNoBouncy: f32 = 1.0;
    /// A spring that passes its target a little before it rests.
    pub const DampingRatioLowBouncy: f32 = 0.75;
    /// A spring that swings past its target a few times.
    pub const DampingRatioMediumBouncy: f32 = 0.5;
    /// A spring that swings past its target many times.
    pub const DampingRatioHighBouncy: f32 = 0.2;

    /// The fastest spring.
    pub const StiffnessHigh: f32 = 10_000.0;
    /// The default spring's stiffness.
    pub const StiffnessMedium: f32 = 1_500.0;
    /// A spring between the default one and a slow one.
    pub const StiffnessMediumLow: f32 = 400.0;
    /// A slow spring.
    pub const StiffnessLow: f32 = 200.0;
    /// The slowest spring.
    pub const StiffnessVeryLow: f32 = 50.0;
}

/// Compose-style spring animation spec factory.
pub fn spring(damping_ratio: f32, stiffness: f32) -> AnimationType {
    AnimationType::Spring(SpringSpec::new(damping_ratio, stiffness))
}

/// Compose-style tween animation spec factory.
pub fn tween(duration_millis: u64, easing: Easing) -> AnimationType {
    AnimationType::Tween(AnimationSpec::tween(duration_millis, easing))
}

/// Animation type specification.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AnimationType {
    /// Time-based tween animation.
    Tween(AnimationSpec),
    /// Physics-based spring animation.
    Spring(SpringSpec),
}

impl AnimationType {
    /// Add the same start delay regardless of the animation model.
    pub fn with_delay(self, delay_millis: u64) -> Self {
        match self {
            Self::Tween(spec) => Self::Tween(spec.with_delay(delay_millis)),
            Self::Spring(spec) => Self::Spring(spec.with_delay(delay_millis)),
        }
    }
}

impl Default for AnimationType {
    fn default() -> Self {
        Self::Tween(AnimationSpec::default())
    }
}

pub use crate::infinite_transition::{InfiniteTransition, rememberInfiniteTransition};
#[cfg(test)]
use crate::infinite_transition::{InfiniteTransitionAnimation, TransitionAnimationState};

/// Generic animatable value holder.
pub struct Animatable<T: SpringScalar + 'static> {
    inner: Rc<RefCell<AnimatableInner<T>>>,
}

struct AnimatableInner<T: SpringScalar + 'static> {
    state: OwnedMutableState<T>,
    runtime: RuntimeHandle,
    current: T,
    velocity: [f32; SPRING_MAX_DIMENSIONS],
    /// The spring's distance from its target as the last frame left it,
    /// finer than `current` can hold near a large target. It stands only
    /// while the target plus it still gives `current`.
    displacement: [f32; SPRING_MAX_DIMENSIONS],
    start: T,
    target: T,
    animation_type: AnimationType,
    start_time_nanos: Option<u64>,
    last_frame_nanos: Option<u64>,
    sampled_time_nanos: Option<u64>,
    registration: Option<FrameCallbackRegistration>,
}

impl<T: SpringScalar + 'static> AnimatableInner<T> {
    // The time of the last frame of the running animation. The next animation
    // starts there, so a target that changes at each frame loses no time. An
    // animation at rest has none, so the next one starts at its first frame.
    fn running_until(&self) -> Option<u64> {
        self.registration.as_ref()?;
        let sampled = self.sampled_time_nanos.unwrap_or(0);
        self.start_time_nanos.map(|start| start.max(sampled))
    }
}

impl<T: SpringScalar + 'static> Animatable<T> {
    /// Create a new animatable with the given initial value.
    pub fn new(initial: T, runtime: RuntimeHandle) -> Self {
        Self::new_with_animation(initial, AnimationType::default(), runtime)
    }

    /// Create a new animatable already at rest at `initial`, recording
    /// `animation` as the spec currently driving it without scheduling a
    /// frame.
    ///
    /// Building blocks like [`crate::animateValueAsState`] use this instead
    /// of [`Animatable::new`] so that a call site's first render, which
    /// starts already at its target, does not spuriously detect the
    /// caller's spec as "changed" the moment [`Animatable::animation_type`]
    /// is first compared against it (a fresh [`Animatable::new`] always
    /// reports [`AnimationType::default`], regardless of what the call site
    /// actually asked for) and schedule a pointless one-frame animation to
    /// nowhere.
    pub fn new_with_animation(
        initial: T,
        animation: AnimationType,
        runtime: RuntimeHandle,
    ) -> Self {
        let inner = AnimatableInner {
            state: OwnedMutableState::with_runtime_structural_eq(initial.clone(), runtime.clone()),
            runtime,
            current: initial.clone(),
            velocity: [0.0; SPRING_MAX_DIMENSIONS],
            displacement: [0.0; SPRING_MAX_DIMENSIONS],
            start: initial.clone(),
            target: initial,
            animation_type: animation,
            start_time_nanos: None,
            last_frame_nanos: None,
            sampled_time_nanos: None,
            registration: None,
        };
        Self {
            inner: Rc::new(RefCell::new(inner)),
        }
    }

    /// Animate to the target value using the specified animation.
    ///
    /// Retargeting mid-flight keeps the in-flight velocity (springs continue
    /// their physical motion toward the new target).
    pub fn animateTo(&mut self, target: T, animation: AnimationType) {
        self.start_animation(target, animation, None);
    }

    /// Retarget at an input timestamp on the shared animation clock.
    /// Advances the previous animation to that boundary before preserving its velocity
    /// and starting the new target. Older timestamps use the latest sampled time.
    pub fn animate_to_at(&mut self, target: T, animation: AnimationType, time_nanos: u64) {
        let time = {
            let mut inner = self.inner.borrow_mut();
            let time = time_nanos.max(inner.sampled_time_nanos.unwrap_or(0));
            if inner.registration.is_some() {
                Self::advance_inner(&mut inner, time);
            }
            inner.sampled_time_nanos = Some(time);
            time
        };
        self.start_animation(target, animation, Some(time));
    }

    fn start_animation(
        &mut self,
        target: T,
        animation: AnimationType,
        exact_start_time_nanos: Option<u64>,
    ) {
        {
            let mut inner = self.inner.borrow_mut();
            let start_time_nanos = exact_start_time_nanos.or_else(|| inner.running_until());

            if let Some(registration) = inner.registration.take() {
                registration.cancel();
            }

            inner.start = inner.current.clone();
            inner.target = target;
            inner.animation_type = animation;
            inner.start_time_nanos = start_time_nanos;
            if cranpose_ui_graphics::accessibility::platform_accessibility_options().reduce_motion {
                Self::settle_at_target(&mut inner);
                return;
            }
            match animation {
                AnimationType::Spring(spec) => {
                    let delay_nanos = spec.delay_millis.saturating_mul(1_000_000);
                    inner.last_frame_nanos =
                        start_time_nanos.map(|start| start.saturating_add(delay_nanos));
                }
                AnimationType::Tween(_) => {
                    inner.last_frame_nanos = None;
                    inner.velocity = [0.0; SPRING_MAX_DIMENSIONS];
                }
            }
        }

        Self::schedule_frame(&self.inner);
    }

    fn seed_velocity(&self, velocity: &T) {
        let mut inner = self.inner.borrow_mut();
        let dimensions = T::DIMENSIONS.min(SPRING_MAX_DIMENSIONS);
        for (index, slot) in inner.velocity.iter_mut().enumerate().take(dimensions) {
            *slot = velocity.dimension(index);
        }
    }

    /// Animate to `target`, seeding the spring with `velocity` (value units
    /// per second, per dimension) — the gesture-handoff entry point: pass the
    /// release velocity so the animation continues the finger's motion.
    pub fn animate_to_with_velocity(&mut self, target: T, velocity: T, animation: AnimationType) {
        self.seed_velocity(&velocity);
        self.animateTo(target, animation);
    }

    /// Animate from an exact point on the shared frame clock. The first
    /// rendered spring sample integrates every elapsed nanosecond since this
    /// boundary, so input-to-animation handoff is independent of which vsync
    /// first services the callback.
    pub fn animate_to_with_velocity_at(
        &mut self,
        target: T,
        velocity: T,
        animation: AnimationType,
        start_time_nanos: u64,
    ) {
        self.seed_velocity(&velocity);
        self.start_animation(target, animation, Some(start_time_nanos));
    }

    /// The current velocity in value units per second (zero when settled).
    pub fn velocity(&self) -> T {
        T::from_dimensions(self.inner.borrow().velocity)
    }

    /// Return the current animation target.
    pub fn target(&self) -> T {
        self.inner.borrow().target.clone()
    }

    /// Return the animation spec currently driving this animatable.
    pub fn animation_type(&self) -> AnimationType {
        self.inner.borrow().animation_type
    }

    /// Whether a frame callback is currently scheduled: `true` while the
    /// value is mid-flight toward its target, `false` once it has settled.
    /// Mirrors Jetpack Compose's `Animatable.isRunning`.
    pub fn is_running(&self) -> bool {
        self.inner.borrow().registration.is_some()
    }

    /// Pointer identity of the shared inner state, stable across clones of
    /// the same [`Animatable`]. Used to key registration into a parent
    /// collection (e.g. [`crate::transition::Transition`]'s children) by
    /// object identity rather than value equality.
    pub(crate) fn identity(&self) -> usize {
        Rc::as_ptr(&self.inner) as usize
    }

    /// Get the current state.
    pub fn state(&self) -> State<T> {
        self.inner.borrow().state.as_state()
    }

    /// Snap immediately to the target value without animating.
    pub fn snapTo(&mut self, target: T) {
        let mut inner = self.inner.borrow_mut();
        if let Some(registration) = inner.registration.take() {
            registration.cancel();
        }
        inner.target = target;
        Self::settle_at_target(&mut inner);
    }

    /// Brings the value to rest on its target: a snap, a spring that came to
    /// rest, or an animation a person who asked the system for less motion
    /// ends on its first frame. A reader of the state sees one change.
    fn settle_at_target(inner: &mut AnimatableInner<T>) {
        inner.current = inner.target.clone();
        inner.start = inner.target.clone();
        inner.start_time_nanos = None;
        inner.last_frame_nanos = None;
        inner.velocity = [0.0; SPRING_MAX_DIMENSIONS];
        inner.displacement = [0.0; SPRING_MAX_DIMENSIONS];
        inner.state.set_value(inner.target.clone());
    }

    fn schedule_frame(this: &Rc<RefCell<AnimatableInner<T>>>) {
        let runtime = {
            let inner = this.borrow();
            if inner.registration.is_some() {
                return;
            }
            inner.runtime.clone()
        };
        let weak = Rc::downgrade(this);
        let registration = runtime.frame_clock().with_frame_nanos(move |time| {
            if let Some(strong) = weak.upgrade() {
                Self::on_frame(&strong, time);
            }
        });
        this.borrow_mut().registration = Some(registration);
    }

    fn on_frame(this: &Rc<RefCell<AnimatableInner<T>>>, frame_time_nanos: u64) {
        let schedule_next = {
            let mut inner = this.borrow_mut();
            inner.registration = None;
            Self::advance_inner(&mut inner, frame_time_nanos)
        };
        if schedule_next {
            Self::schedule_frame(this);
        }
    }

    fn advance_inner(inner: &mut AnimatableInner<T>, frame_time_nanos: u64) -> bool {
        let frame_time_nanos = frame_time_nanos.max(inner.sampled_time_nanos.unwrap_or(0));
        inner.sampled_time_nanos = Some(frame_time_nanos);
        let mut schedule_next = false;
        match inner.animation_type {
            AnimationType::Tween(spec) => {
                let start_time = inner.start_time_nanos.get_or_insert(frame_time_nanos);
                let elapsed_nanos = frame_time_nanos.saturating_sub(*start_time);
                let delay_nanos = spec.delay_millis.saturating_mul(1_000_000);

                if elapsed_nanos < delay_nanos {
                    schedule_next = true;
                } else {
                    let animation_elapsed = elapsed_nanos - delay_nanos;
                    let duration_nanos = spec.duration_millis * 1_000_000;
                    let duration_nanos = duration_nanos.max(1);
                    let linear_progress =
                        (animation_elapsed as f32 / duration_nanos as f32).clamp(0.0, 1.0);
                    let progress = spec.easing.transform(linear_progress);

                    let new_value = inner.start.lerp(&inner.target, progress);
                    inner.current = new_value.clone();
                    inner.state.set_value(new_value);

                    if linear_progress >= 1.0 {
                        Self::settle_at_target(inner);
                    } else {
                        schedule_next = true;
                    }
                }
            }
            AnimationType::Spring(spec) => {
                let start_time = inner.start_time_nanos.get_or_insert(frame_time_nanos);
                let elapsed_nanos = frame_time_nanos.saturating_sub(*start_time);
                let delay_nanos = spec.delay_millis.saturating_mul(1_000_000);
                if elapsed_nanos < delay_nanos {
                    inner.last_frame_nanos = Some(start_time.saturating_add(delay_nanos));
                    schedule_next = true;
                } else {
                    let last = inner.last_frame_nanos.replace(frame_time_nanos);
                    let dt = last.map_or(0.0, |last| {
                        frame_time_nanos.saturating_sub(last) as f32 / 1_000_000_000.0
                    });

                    let dimensions = T::DIMENSIONS.min(SPRING_MAX_DIMENSIONS);
                    let mut position = [0.0f32; SPRING_MAX_DIMENSIONS];
                    for (index, slot) in position.iter_mut().enumerate().take(dimensions) {
                        let value = inner.current.dimension(index);
                        let target = inner.target.dimension(index);
                        if target + inner.displacement[index] != value {
                            inner.displacement[index] = value - target;
                        }
                        if dt > 0.0 {
                            (inner.displacement[index], inner.velocity[index]) =
                                advance_spring_displacement(
                                    inner.displacement[index],
                                    inner.velocity[index],
                                    spec.damping_ratio,
                                    spec.stiffness,
                                    dt,
                                );
                        }
                        *slot = target + inner.displacement[index];
                    }

                    if dt > 0.0 {
                        inner.current = T::from_dimensions(position);
                        inner.state.set_value(inner.current.clone());
                    }

                    // The first frame has no time to move the spring. A target
                    // beside a spring at rest needs none, so the value lands on
                    // it then. A target that follows a slow finger would find
                    // the spring at rest at every second frame otherwise, so
                    // only every second frame would show a move.
                    let settled = (0..dimensions).all(|index| {
                        inner.velocity[index].abs() < spec.velocity_threshold
                            && inner.displacement[index].abs() < spec.position_threshold
                    });
                    if settled {
                        Self::settle_at_target(inner);
                    } else {
                        schedule_next = true;
                    }
                }
            }
        }
        schedule_next
    }
}

/// [`animateFloatAsState`] with an explicit initial value: the first
/// composition seeds the animation at `initial` and animates toward `target`,
/// so newly appearing content can enter from 0 instead of snapping. The
/// building block for enter transitions (`Crossfade`, `AnimatedVisibility`,
/// morphing popups).
#[track_caller]
pub fn animate_float_as_state_with_initial(
    initial: f32,
    target: f32,
    animation: AnimationType,
    label: &str,
) -> State<f32> {
    let _ = label;
    let caller = cranpose_core::caller_location_key();
    with_current_composer(|composer| {
        let runtime = composer.runtime_handle();
        let anim: Owned<Animatable<f32>> = composer.remember_at(caller, || {
            Animatable::new_with_animation(initial, animation, runtime)
        });
        anim.update(|animatable| {
            let is_new_target = (animatable.target() - target).abs() > f32::EPSILON;
            let is_new_animation = animatable.animation_type() != animation;
            if is_new_target || is_new_animation {
                animatable.animateTo(target, animation);
            }
        });
        anim.with(Animatable::state)
    })
}

/// Generic building block for the whole `animate*AsState` family: any type
/// that implements [`SpringScalar`] (the vector-converter core -- equality
/// plus a fixed-size float decomposition, mirroring Compose's
/// `TwoWayConverter`/`AnimationVector`) gets a fire-and-forget animation for
/// free. [`animateFloatAsState`], [`crate::animateColorAsState`] and the
/// `Dp`/`Offset`/`Size`/`Rect` specializations in
/// [`crate::unit_animation`]/[`crate::geometry_animation`] are all thin
/// wrappers over this one function.
#[track_caller]
pub fn animateValueAsState<T: SpringScalar + PartialEq + 'static>(
    target: T,
    animation: AnimationType,
    label: &str,
) -> State<T> {
    let _ = label;
    let caller = cranpose_core::caller_location_key();
    with_current_composer(|composer| {
        let anim: Owned<Animatable<T>> = composer.remember_at(caller, || {
            Animatable::new_with_animation(target.clone(), animation, composer.runtime_handle())
        });
        anim.update(|animatable| {
            let is_new_target = animatable.target() != target;
            let is_new_animation = animatable.animation_type() != animation;
            if is_new_target || is_new_animation {
                animatable.animateTo(target.clone(), animation);
            }
        });
        anim.with(Animatable::state)
    })
}

/// A float that animates to `target` with `animation` each time `target`
/// changes; the first composition starts at `target`. Compose's
/// `animateFloatAsState`.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn animateFloatAsState(target: f32, animation: AnimationType, label: &str) -> State<f32> {
    animateValueAsState(target, animation, label)
}

impl<T: SpringScalar + 'static> Clone for Animatable<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
        }
    }
}

#[cfg(test)]
#[path = "tests/animation_tests.rs"]
mod tests;
