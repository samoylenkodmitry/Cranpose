use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use cranpose_core::{
    DisposableEffectResult, OwnedMutableState, RuntimeHandle, SideEffect, State,
    with_current_composer,
};

use crate::animation::{InfiniteRepeatableSpec, Lerp, RepeatMode, StartOffsetType};

pub(crate) trait InfiniteTransitionAnimation {
    fn on_frame(&self, play_time_nanos: u64);
    fn has_subscribers(&self) -> bool;
}

pub(crate) struct TransitionAnimationState<T: Lerp + Clone + PartialEq + 'static> {
    value_state: OwnedMutableState<T>,
    initial_value: RefCell<T>,
    target_value: RefCell<T>,
    spec: RefCell<InfiniteRepeatableSpec<T>>,
    start_on_next_frame: Cell<bool>,
    play_time_offset_nanos: Cell<u64>,
    subscriber_callback_installed: Cell<bool>,
}

impl<T: Lerp + Clone + PartialEq + 'static> TransitionAnimationState<T> {
    pub(crate) fn new(
        initial_value: T,
        target_value: T,
        spec: InfiniteRepeatableSpec<T>,
        runtime: RuntimeHandle,
    ) -> Self {
        Self {
            value_state: OwnedMutableState::with_runtime_structural_eq(
                initial_value.clone(),
                runtime,
            ),
            initial_value: RefCell::new(initial_value),
            target_value: RefCell::new(target_value),
            spec: RefCell::new(spec),
            start_on_next_frame: Cell::new(true),
            play_time_offset_nanos: Cell::new(0),
            subscriber_callback_installed: Cell::new(false),
        }
    }

    pub(crate) fn state(&self) -> State<T> {
        self.value_state.as_state()
    }

    /// Whether `initial_value`, `target_value` or `spec` differ from what the
    /// animation runs with.
    fn differs(
        &self,
        initial_value: &T,
        target_value: &T,
        spec: &InfiniteRepeatableSpec<T>,
    ) -> bool {
        *self.initial_value.borrow() != *initial_value
            || *self.target_value.borrow() != *target_value
            || *self.spec.borrow() != *spec
    }

    fn update_values(&self, initial_value: T, target_value: T, spec: InfiniteRepeatableSpec<T>) {
        if self.differs(&initial_value, &target_value, &spec) {
            *self.initial_value.borrow_mut() = initial_value.clone();
            *self.target_value.borrow_mut() = target_value;
            *self.spec.borrow_mut() = spec;
            self.start_on_next_frame.set(true);
            self.value_state.set(initial_value);
        }
    }

    fn compute_value(&self, play_time_nanos: u64) -> T {
        let offset = if self.start_on_next_frame.get() {
            self.start_on_next_frame.set(false);
            self.play_time_offset_nanos.set(play_time_nanos);
            play_time_nanos
        } else {
            self.play_time_offset_nanos.get()
        };
        let local_play_time = play_time_nanos.saturating_sub(offset);
        let spec = self.spec.borrow().clone();
        let initial = self.initial_value.borrow();
        let target = self.target_value.borrow();
        compute_repeatable_value(local_play_time, &initial, &target, spec)
    }

    // Restarts `transition`'s loop whenever the value gains a reader, from
    // the first call on: later calls make no callback.
    fn install_subscriber_callback(&self, transition: &Rc<InfiniteTransitionInner>) {
        if !self.subscriber_callback_installed.replace(true) {
            let transition = Rc::downgrade(transition);
            self.value_state.as_state().on_subscriber(move || {
                if let Some(transition) = transition.upgrade() {
                    transition.request_restart();
                }
            });
        }
    }
}

impl<T: Lerp + Clone + PartialEq + 'static> InfiniteTransitionAnimation
    for TransitionAnimationState<T>
{
    fn on_frame(&self, play_time_nanos: u64) {
        let value = self.compute_value(play_time_nanos);
        self.value_state.set(value);
    }

    fn has_subscribers(&self) -> bool {
        self.value_state.as_state().has_subscribers()
    }
}

fn compute_repeatable_value<T: Lerp + Clone>(
    play_time_nanos: u64,
    initial: &T,
    target: &T,
    spec: InfiniteRepeatableSpec<T>,
) -> T {
    let duration_ms = spec.animation.duration_millis.max(1) as i64;
    let delay_ms = spec.animation.delay_millis as i64;
    let mut play_time_ms = (play_time_nanos / 1_000_000) as i64;

    match spec.initial_start_offset.offset_type {
        StartOffsetType::Delay => {
            play_time_ms -= spec.initial_start_offset.offset_millis;
        }
        StartOffsetType::FastForward => {
            play_time_ms += spec.initial_start_offset.offset_millis;
        }
    }

    if play_time_ms < 0 {
        return initial.clone();
    }

    let iteration_duration = (delay_ms + duration_ms).max(1);
    let iteration = play_time_ms / iteration_duration;
    let iteration_time = play_time_ms % iteration_duration;

    let reverse = matches!(spec.repeat_mode, RepeatMode::Reverse) && iteration % 2 != 0;
    let (start, end) = if reverse {
        (target, initial)
    } else {
        (initial, target)
    };

    if iteration_time < delay_ms {
        return start.clone();
    }

    let linear_progress = ((iteration_time - delay_ms) as f32 / duration_ms as f32).clamp(0.0, 1.0);
    let eased = spec.animation.easing.transform(linear_progress);
    start.lerp(end, eased)
}

/// Animations that repeat for as long as their composable stays composed,
/// from [`rememberInfiniteTransition`]: a spinner, a pulse. Compose's
/// `InfiniteTransition`.
#[derive(Clone)]
pub struct InfiniteTransition {
    inner: Rc<InfiniteTransitionInner>,
}

struct InfiniteTransitionInner {
    label: String,
    animations: RefCell<Vec<Rc<dyn InfiniteTransitionAnimation>>>,
    run_token: OwnedMutableState<u64>,
    loop_active: Cell<bool>,
    restart_pending: Cell<bool>,
    origin_nanos: Cell<Option<u64>>,
    runtime: RuntimeHandle,
}

impl InfiniteTransition {
    fn new(label: &str, runtime: RuntimeHandle) -> Self {
        Self {
            inner: Rc::new(InfiniteTransitionInner {
                label: label.to_string(),
                animations: RefCell::new(Vec::new()),
                run_token: OwnedMutableState::with_runtime(0u64, runtime.clone()),
                loop_active: Cell::new(true),
                restart_pending: Cell::new(false),
                origin_nanos: Cell::new(None),
                runtime,
            }),
        }
    }

    /// The name the transition was remembered under, for tools.
    pub fn label(&self) -> &str {
        &self.inner.label
    }

    #[track_caller]
    fn run(&self) {
        let run_key = self.inner.run_token.get();
        let weak: Weak<InfiniteTransitionInner> = Rc::downgrade(&self.inner);
        cranpose_core::__launched_effect_impl(
            cranpose_core::caller_location_key().scoped(cranpose_core::location_key!()),
            std::panic::Location::caller().into(),
            run_key,
            move |scope| {
                if let Some(inner) = weak.upgrade() {
                    inner.loop_active.set(true);
                }
                async move {
                    struct LoopGuard(Weak<InfiniteTransitionInner>);
                    impl Drop for LoopGuard {
                        fn drop(&mut self) {
                            if let Some(inner) = self.0.upgrade() {
                                inner.loop_active.set(false);
                            }
                        }
                    }
                    let _guard = LoopGuard(Weak::clone(&weak));
                    let clock = scope.runtime().frame_clock();

                    loop {
                        let Some(inner) = weak.upgrade() else {
                            break;
                        };
                        inner.restart_pending.set(false);

                        if inner.animations.borrow().is_empty() || !inner.has_subscribers() {
                            break;
                        }

                        let now = clock.next_perpetual_frame().await;
                        inner.on_frame(inner.play_time(now));
                    }
                }
            },
        );
    }

    /// A float that runs from `initial_value` to `target_value` and over
    /// again as `animation_spec` says, while the transition is composed.
    /// Compose's `InfiniteTransition.animateFloat`.
    #[expect(non_snake_case, reason = "names follow Compose's casing")]
    #[track_caller]
    pub fn animateFloat(
        &self,
        initial_value: f32,
        target_value: f32,
        animation_spec: InfiniteRepeatableSpec<f32>,
        label: &str,
    ) -> State<f32> {
        let _ = label;
        self.animateValue(initial_value, target_value, animation_spec)
    }

    /// [`animateFloat`](Self::animateFloat) for any value that interpolates.
    /// Compose's `InfiniteTransition.animateValue`.
    #[expect(non_snake_case, reason = "names follow Compose's casing")]
    #[track_caller]
    pub fn animateValue<T: Lerp + Clone + PartialEq + 'static>(
        &self,
        initial_value: T,
        target_value: T,
        animation_spec: InfiniteRepeatableSpec<T>,
    ) -> State<T> {
        let caller = cranpose_core::caller_location_key();
        // Only the first pass makes the state: later passes copy nothing for it.
        let animation_state = cranpose_core::remember(|| {
            Rc::new(TransitionAnimationState::new(
                initial_value.clone(),
                target_value.clone(),
                animation_spec.clone(),
                with_current_composer(cranpose_core::Composer::runtime_handle),
            ))
        })
        .with(Rc::clone);

        // Most passes ask for the values the animation already runs with,
        // and register no effect to apply them.
        if animation_state.differs(&initial_value, &target_value, &animation_spec) {
            let animation_state_for_effect = Rc::clone(&animation_state);
            SideEffect(move || {
                animation_state_for_effect.update_values(
                    initial_value,
                    target_value,
                    animation_spec,
                );
            });
        }

        animation_state.install_subscriber_callback(&self.inner);
        let animation_any: Rc<dyn InfiniteTransitionAnimation> =
            Rc::<TransitionAnimationState<T>>::clone(&animation_state);
        let transition_inner = Rc::clone(&self.inner);
        let animation_id = Rc::as_ptr(&animation_state) as usize;
        cranpose_core::__disposable_effect_impl(
            caller.scoped(cranpose_core::location_key!()),
            animation_id,
            move |_scope| {
                transition_inner.add_animation(Rc::clone(&animation_any));
                let transition_inner = Rc::clone(&transition_inner);
                let animation_any = Rc::clone(&animation_any);
                DisposableEffectResult::new(move || {
                    transition_inner.remove_animation(&animation_any);
                })
            },
        );

        animation_state.state()
    }
}

impl InfiniteTransitionInner {
    // Play time measured from the first frame this transition ever saw.
    // The driving loop stops while nothing reads its values and starts
    // again when a reader returns; every animation's play-time offset was
    // captured on this one timeline, so a restarted loop must keep it.
    fn play_time(&self, now_nanos: u64) -> u64 {
        let origin = match self.origin_nanos.get() {
            Some(origin) => origin,
            None => {
                self.origin_nanos.set(Some(now_nanos));
                now_nanos
            }
        };
        now_nanos.saturating_sub(origin)
    }

    fn add_animation(&self, animation: Rc<dyn InfiniteTransitionAnimation>) {
        let mut list = self.animations.borrow_mut();
        let was_empty = list.is_empty();
        let already_present = list.iter().any(|item| Rc::ptr_eq(item, &animation));
        if !already_present {
            list.push(animation);
        }
        if was_empty && !list.is_empty() && !self.loop_active.get() {
            self.run_token
                .update(|value| *value = value.wrapping_add(1));
        }
    }

    fn remove_animation(&self, animation: &Rc<dyn InfiniteTransitionAnimation>) {
        let mut list = self.animations.borrow_mut();
        let was_empty = list.is_empty();
        if let Some(index) = list.iter().position(|item| Rc::ptr_eq(item, animation)) {
            list.remove(index);
        }
        let is_empty = list.is_empty();
        drop(list);

        if !was_empty && is_empty {
            self.run_token
                .update(|value| *value = value.wrapping_add(1));
        }
    }

    fn on_frame(&self, play_time_nanos: u64) {
        // Each animation is borrowed alone, so its frame can reach the
        // transition without a copy of the whole list.
        for index in 0.. {
            let Some(animation) = self.animations.borrow().get(index).cloned() else {
                break;
            };
            animation.on_frame(play_time_nanos);
        }
    }

    fn has_subscribers(&self) -> bool {
        self.animations
            .borrow()
            .iter()
            .any(|animation| animation.has_subscribers())
    }

    fn request_restart(self: Rc<Self>) {
        if self.loop_active.get() || self.restart_pending.replace(true) {
            return;
        }
        let runtime = self.runtime.clone();
        runtime.enqueue_ui_task(Box::new(move || {
            self.run_token
                .update(|value| *value = value.wrapping_add(1));
        }));
    }
}

/// Remembers an [`InfiniteTransition`] named `label`, whose animations run
/// while the caller stays composed. Compose's `rememberInfiniteTransition`.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberInfiniteTransition(label: &str) -> InfiniteTransition {
    let transition = cranpose_core::remember(|| {
        InfiniteTransition::new(
            label,
            with_current_composer(cranpose_core::Composer::runtime_handle),
        )
    })
    .with(Clone::clone);
    transition.run();
    transition
}
