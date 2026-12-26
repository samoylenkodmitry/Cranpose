use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{
    Composer, Composition, MemoryApplier, MutableState, Node, SnapshotStateObserver, State,
    location_key, with_current_composer,
};

use super::*;

#[derive(Default)]
struct DummyNode;

impl Node for DummyNode {}

#[test]
fn animate_float_as_state_interpolates_over_time() {
    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let root_key = location_key(file!(), line!(), column!());
    let group_key = location_key(file!(), line!(), column!());
    let state_slot = Rc::new(RefCell::new(None::<State<f32>>));
    let target = Rc::new(RefCell::new(0.0f32));

    let mut pass = {
        let state_slot = Rc::clone(&state_slot);
        let target = Rc::clone(&target);
        move || {
            let state_slot = Rc::clone(&state_slot);
            let target = Rc::clone(&target);
            with_current_composer(|composer| {
                composer.with_group(group_key, |_| {
                    let state =
                        animateFloatAsState(*target.borrow(), AnimationType::default(), "alpha");
                    state_slot.borrow_mut().replace(state);
                });
            });
        }
    };
    composition
        .render(root_key, &mut pass)
        .expect("render succeeds");

    let mut samples = Vec::new();
    let initial = state_slot.borrow().as_ref().expect("state available").get();
    samples.push(initial);
    assert_eq!(samples.as_slice(), &[0.0]);
    assert!(!composition.should_render());

    *target.borrow_mut() = 1.0;

    composition
        .render(root_key, &mut pass)
        .expect("render succeeds");

    let immediate = state_slot.borrow().as_ref().expect("state available").get();
    samples.push(immediate);
    assert_eq!(samples[1], 0.0);
    assert!(composition.should_render());

    let mut frame_time = 0u64;
    let mut saw_midpoint = false;
    for _ in 0..32 {
        if !composition.should_render() {
            break;
        }
        frame_time += 16_666_667;
        runtime.drain_frame_callbacks(frame_time);
        let _ = composition
            .process_invalid_scopes()
            .expect("process invalid scopes succeeds");
        if let Some(state) = state_slot.borrow().as_ref() {
            let value = state.get();
            if value > 0.0 && value < 1.0 {
                saw_midpoint = true;
            }
            samples.push(value);
        }
    }

    let last = *samples.last().expect("at least one value recorded");
    assert!(saw_midpoint, "animation should report intermediate values");
    assert!(
        (last - 1.0).abs() < f32::EPSILON,
        "animation should end at target"
    );
    assert!(!composition.should_render());
}

#[test]
fn animate_float_as_state_invalidates_composition_time_readers() {
    fn render_animation_reader(
        composer: &Composer,
        target: MutableState<f32>,
        rendered_values: &Rc<RefCell<Vec<f32>>>,
    ) {
        {
            let rendered_values = Rc::clone(rendered_values);
            composer.set_recompose_callback(move |composer| {
                render_animation_reader(composer, target, &rendered_values);
            });
        }

        let value = animateFloatAsState(
            target.value(),
            AnimationType::Tween(AnimationSpec::linear(240)),
            "alpha",
        )
        .value();
        rendered_values.borrow_mut().push(value);
        composer.emit_node(|| DummyNode);
    }

    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let root_key = location_key(file!(), line!(), column!());
    let group_key = location_key(file!(), line!(), column!());
    let target = MutableState::with_runtime(0.0f32, runtime.clone());
    let rendered_values = Rc::new(RefCell::new(Vec::<f32>::new()));

    {
        let rendered_values = Rc::clone(&rendered_values);
        composition
            .render(root_key, move || {
                with_current_composer(|composer| {
                    composer.with_group(group_key, |composer| {
                        render_animation_reader(composer, target, &rendered_values);
                    });
                });
            })
            .expect("initial render succeeds");
    }

    assert_eq!(rendered_values.borrow().as_slice(), &[0.0]);

    target.set_value(1.0);
    while composition
        .process_invalid_scopes()
        .expect("process target invalidation")
    {}

    assert!(
        runtime.has_frame_callbacks(),
        "target change should enqueue animation frames"
    );
    assert!(
        composition.should_render(),
        "queued animation frames should keep the composition active"
    );

    let mut frame_time = 0u64;
    for _ in 0..32 {
        if !composition.should_render() {
            break;
        }
        frame_time += 16_666_667;
        runtime.drain_frame_callbacks(frame_time);
        runtime.drain_ui();
        while composition
            .process_invalid_scopes()
            .expect("process invalid scopes succeeds")
        {}
    }

    let rendered = rendered_values.borrow();
    assert!(
        rendered.iter().any(|value| *value > 0.0 && *value < 1.0),
        "composition-time readers should observe intermediate values, got {rendered:?}",
    );
    assert!(
        rendered.len() > 3,
        "animation should invalidate composition readers across frames, got {rendered:?}",
    );
    assert!(
        (*rendered.last().expect("rendered values") - 1.0).abs() < f32::EPSILON,
        "animation should finish at target, got {rendered:?}",
    );
}

#[test]
fn infinite_repeatable_spec_stores_config() {
    let spec = infiniteRepeatable::<f32>(
        AnimationSpec::linear(1200),
        RepeatMode::Reverse,
        StartOffset::default(),
    );
    assert_eq!(spec.animation.duration_millis, 1200);
    assert_eq!(spec.repeat_mode, RepeatMode::Reverse);
    assert_eq!(spec.initial_start_offset, StartOffset::default());
}

#[test]
fn stepped_animation_spec_quantizes_the_tween_fraction() {
    let spec = AnimationSpec::stepped(1_000, 4);

    assert_eq!(spec.duration_millis, 1_000);
    assert_eq!(spec.easing.transform(0.0), 0.0);
    assert_eq!(spec.easing.transform(0.24), 0.0);
    assert_eq!(spec.easing.transform(0.25), 0.25);
    assert_eq!(spec.easing.transform(0.74), 0.5);
    assert_eq!(spec.easing.transform(0.99), 0.75);
    assert_eq!(spec.easing.transform(1.0), 1.0);
}

#[test]
#[should_panic(expected = "step_count must be greater than zero")]
fn stepped_animation_spec_rejects_zero_steps() {
    let _ = AnimationSpec::stepped(1_000, 0);
}

#[test]
fn infinite_transition_state_does_not_invalidate_for_equivalent_values() {
    let composition = Composition::new(MemoryApplier::new());
    let animation = TransitionAnimationState::new(
        0.0,
        0.0,
        infiniteRepeatable(
            AnimationSpec::linear(800),
            RepeatMode::Restart,
            StartOffset::default(),
        ),
        composition.runtime_handle(),
    );
    let invalidations = Rc::new(Cell::new(0usize));
    let observer = SnapshotStateObserver::new(|callback| callback());
    observer.start();
    observer.observe_reads(
        (),
        {
            let invalidations = Rc::clone(&invalidations);
            move |()| invalidations.set(invalidations.get() + 1)
        },
        || animation.state().get(),
    );

    animation.on_frame(16_666_667);

    assert_eq!(invalidations.get(), 0);
}

#[test]
fn animatable_state_does_not_invalidate_for_equivalent_values() {
    let composition = Composition::new(MemoryApplier::new());
    let mut animation = Animatable::new(0.0, composition.runtime_handle());
    let invalidations = Rc::new(Cell::new(0usize));
    let observer = SnapshotStateObserver::new(|callback| callback());
    observer.start();
    observer.observe_reads(
        (),
        {
            let invalidations = Rc::clone(&invalidations);
            move |()| invalidations.set(invalidations.get() + 1)
        },
        || animation.state().get(),
    );

    animation.snapTo(0.0);

    assert_eq!(invalidations.get(), 0);
}

#[test]
fn remember_infinite_transition_retains_label() {
    let mut composition = Composition::new(MemoryApplier::new());
    let root_key = location_key(file!(), line!(), column!());
    let group_key = location_key(file!(), line!(), column!());
    let transition_slot = Rc::new(RefCell::new(None::<InfiniteTransition>));

    {
        let transition_slot = Rc::clone(&transition_slot);
        composition
            .render(root_key, move || {
                let transition_slot = Rc::clone(&transition_slot);
                with_current_composer(|composer| {
                    composer.with_group(group_key, |_| {
                        let transition = rememberInfiniteTransition("demo_label");
                        transition_slot.borrow_mut().replace(transition);
                    });
                });
            })
            .expect("render succeeds");
    }

    let label = {
        let borrowed = transition_slot.borrow();
        borrowed
            .as_ref()
            .expect("transition available")
            .label()
            .to_string()
    };
    assert_eq!(label, "demo_label");
}

#[test]
fn an_animation_with_an_initial_value_enters_from_it_rather_than_snapping() {
    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let root_key = location_key(file!(), line!(), column!());
    let state_slot = Rc::new(RefCell::new(None::<State<f32>>));

    let mut render = {
        let state_slot = Rc::clone(&state_slot);
        move || {
            let state = animate_float_as_state_with_initial(
                0.0,
                1.0,
                AnimationType::Tween(AnimationSpec::linear(240)),
                "enter",
            );
            state_slot.borrow_mut().replace(state);
        }
    };
    composition.render(root_key, &mut render).expect("render");

    let read = || state_slot.borrow().as_ref().expect("state").get();
    assert_eq!(
        read(),
        0.0,
        "the first frame is the initial value, not the target"
    );

    let mut time = 0u64;
    let mut moved = 0.0;
    for _ in 0..32 {
        time += 16_666_667;
        runtime.drain_frame_callbacks(time);
        let _ = composition
            .process_invalid_scopes()
            .expect("process invalid scopes");
        moved = read();
        if moved > 0.0 {
            break;
        }
    }
    assert!(
        moved > 0.0 && moved <= 1.0,
        "the value should have entered toward its target, got {moved}"
    );
}

#[test]
fn infinite_transition_animates_any_interpolable_value() {
    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let root_key = location_key(file!(), line!(), column!());
    let state_slot = Rc::new(RefCell::new(None::<State<f32>>));
    let mut render = {
        let state_slot = Rc::clone(&state_slot);
        move || {
            let transition = rememberInfiniteTransition("value");
            let state = transition.animateValue(
                10.0f32,
                20.0f32,
                infiniteRepeatable(
                    AnimationSpec::linear(1000),
                    RepeatMode::Reverse,
                    StartOffset::default(),
                ),
            );
            state_slot.borrow_mut().replace(state);
        }
    };
    composition
        .render(root_key, &mut render)
        .expect("render succeeds");

    let observer = SnapshotStateObserver::new(|callback| callback());
    let initial = observer.observe_reads(
        (),
        |()| {},
        || state_slot.borrow().as_ref().expect("state available").get(),
    );
    assert_eq!(initial, 10.0, "the animation starts at the value given");
    runtime.drain_ui();
    composition
        .render(root_key, &mut render)
        .expect("subscriber render succeeds");

    let mut time = 0u64;
    let mut seen = initial;
    for _ in 0..32 {
        time += 16_666_667;
        runtime.drain_frame_callbacks(time);
        let _ = composition
            .process_invalid_scopes()
            .expect("process invalid scopes succeeds");
        seen = state_slot.borrow().as_ref().expect("state available").get();
        if (seen - initial).abs() > 0.0001 {
            break;
        }
    }
    assert!(
        seen > initial && seen <= 20.0,
        "the value should have moved toward its target, got {seen}"
    );
}

#[test]
fn infinite_transition_animates_float_over_time() {
    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let root_key = location_key(file!(), line!(), column!());
    let state_slot = Rc::new(RefCell::new(None::<State<f32>>));
    let mut render = {
        let state_slot = Rc::clone(&state_slot);
        move || {
            let transition = rememberInfiniteTransition("pulse");
            let state = transition.animateFloat(
                0.0,
                1.0,
                infiniteRepeatable(
                    AnimationSpec::linear(1000),
                    RepeatMode::Reverse,
                    StartOffset::default(),
                ),
                "pulse",
            );
            state_slot.borrow_mut().replace(state);
        }
    };
    composition
        .render(root_key, &mut render)
        .expect("render succeeds");

    let observer = SnapshotStateObserver::new(|callback| callback());
    let initial = observer.observe_reads(
        (),
        |()| {},
        || state_slot.borrow().as_ref().expect("state available").get(),
    );
    assert_eq!(initial, 0.0);
    assert!(
        state_slot
            .borrow()
            .as_ref()
            .expect("state available")
            .has_subscribers()
    );
    runtime.drain_ui();
    composition
        .render(root_key, &mut render)
        .expect("subscriber render succeeds");

    let mut time = 0u64;
    let mut saw_change = false;
    for _ in 0..32 {
        time += 16_666_667;
        runtime.drain_frame_callbacks(time);
        let _ = composition
            .process_invalid_scopes()
            .expect("process invalid scopes succeeds");
        let value = state_slot.borrow().as_ref().expect("state available").get();
        if (value - initial).abs() > 0.0001 {
            saw_change = true;
            break;
        }
    }

    assert!(saw_change, "infinite transition should animate over time");
}

#[test]
fn easing_linear_is_identity() {
    assert_eq!(Easing::LinearEasing.transform(0.0), 0.0);
    assert_eq!(Easing::LinearEasing.transform(0.5), 0.5);
    assert_eq!(Easing::LinearEasing.transform(1.0), 1.0);
}

#[test]
fn easing_bounds_are_correct() {
    let easings = [
        Easing::LinearEasing,
        Easing::EaseIn,
        Easing::EaseOut,
        Easing::EaseInOut,
        Easing::FastOutSlowInEasing,
    ];

    for easing in easings {
        let start = easing.transform(0.0);
        let end = easing.transform(1.0);
        assert!(
            (start - 0.0).abs() < 0.01,
            "Start should be ~0 for {easing:?}"
        );
        assert!((end - 1.0).abs() < 0.01, "End should be ~1 for {easing:?}");
    }
}

#[test]
fn animation_spec_default_has_reasonable_values() {
    let spec = AnimationSpec::default();
    assert_eq!(spec.duration_millis, 300);
    assert_eq!(spec.easing, Easing::FastOutSlowInEasing);
    assert_eq!(spec.delay_millis, 0);
}

#[test]
fn spring_spec_default_is_critically_damped() {
    let spec = SpringSpec::default();
    assert_eq!(spec.damping_ratio, 1.0);
}

#[test]
fn spring_spec_bouncy_has_low_damping() {
    let spec = SpringSpec::bouncy();
    assert_eq!(spec.damping_ratio, 0.5);
    assert!(
        spec.damping_ratio < 1.0,
        "Bouncy spring should be under-damped"
    );
}

#[test]
fn spring_spec_stiff_has_high_stiffness() {
    let spec = SpringSpec::stiff();
    assert_eq!(spec.stiffness, 3000.0);
    assert!(spec.stiffness > SpringSpec::default().stiffness);
}

#[test]
fn tween_factory_creates_tween_animation_type() {
    assert_eq!(
        tween(450, Easing::FastOutSlowInEasing),
        AnimationType::Tween(AnimationSpec::tween(450, Easing::FastOutSlowInEasing))
    );
}

#[test]
fn animation_type_delay_updates_tween_and_spring_specs() {
    let tween = tween(450, Easing::FastOutSlowInEasing).with_delay(37);
    let spring = spring(Spring::DampingRatioLowBouncy, Spring::StiffnessMedium).with_delay(83);

    assert!(matches!(
        tween,
        AnimationType::Tween(AnimationSpec {
            delay_millis: 37,
            ..
        })
    ));
    assert!(matches!(
        spring,
        AnimationType::Spring(SpringSpec {
            delay_millis: 83,
            ..
        })
    ));
}

fn drive_spring(
    animatable: &Animatable<f32>,
    composition: &Composition<MemoryApplier>,
    frames: usize,
) -> Vec<(u64, f32)> {
    let runtime = composition.runtime_handle();
    let mut samples = vec![(0u64, animatable.state().get())];
    let mut frame_time = 0u64;
    for _ in 0..frames {
        frame_time += 16_666_667;
        runtime.drain_frame_callbacks(frame_time);
        samples.push((frame_time, animatable.state().get()));
    }
    samples
}

#[test]
fn snapping_lands_exactly_and_cancels_the_animation_that_was_running() {
    let composition: Composition<MemoryApplier> = Composition::new(MemoryApplier::new());
    let mut animatable = Animatable::new(0.0f32, composition.runtime_handle());
    animatable.animateTo(100.0, AnimationType::Spring(SpringSpec::default_spring()));

    let mid = drive_spring(&animatable, &composition, 3);
    let before = mid.last().expect("samples").1;
    assert!(
        before > 0.0 && before < 100.0,
        "the spring should be mid-flight, got {before}"
    );

    animatable.snapTo(42.0);
    assert_eq!(animatable.state().get(), 42.0);
    assert_eq!(animatable.target(), 42.0);

    let after = drive_spring(&animatable, &composition, 10);
    for (time, value) in after {
        assert_eq!(value, 42.0, "a snapped value moved at {time}ns");
    }
}

#[test]
fn spring_integrates_per_frame_delta_not_total_elapsed() {
    let composition: Composition<MemoryApplier> = Composition::new(MemoryApplier::new());
    let mut animatable = Animatable::new(0.0f32, composition.runtime_handle());
    animatable.animateTo(100.0, AnimationType::Spring(SpringSpec::default_spring()));

    let samples = drive_spring(&animatable, &composition, 30);

    let at_50ms = samples
        .iter()
        .find(|(t, _)| *t >= 50_000_000)
        .expect("sample at 50ms")
        .1;
    assert!(
        (30.0..=75.0).contains(&at_50ms),
        "critically damped spring at 50ms should be mid-flight (analytic ≈57.6), got {at_50ms}"
    );

    let last = samples.last().expect("samples").1;
    assert!(
        (last - 100.0).abs() < 0.5,
        "spring should settle at the target, got {last}"
    );
}

#[test]
fn a_spring_step_taken_in_displacement_matches_the_step_taken_in_value() {
    for (damping, stiffness) in [(1.0, 500.0), (0.43, 164.8), (1.6, 300.0)] {
        let (value, value_velocity) = advance_spring(20.0, 3.0, 50.0, damping, stiffness, 0.016);
        let (displacement, velocity) =
            advance_spring_displacement(-30.0, 3.0, damping, stiffness, 0.016);
        assert!(
            (value - (50.0 + displacement)).abs() < 1e-4,
            "damping {damping}: value {value} against displacement {displacement}"
        );
        assert_eq!(value_velocity, velocity, "damping {damping}");
    }
}

#[test]
fn a_spring_displacement_keeps_a_move_finer_than_a_large_value_holds() {
    let frame = 1.0 / 60.0;
    let target = 1_000_000.0f32;
    let resolution = 0.0625;
    let (value, _) = advance_spring(target + resolution, -0.6, target, 1.0, 500.0, frame);
    let (displacement, _) = advance_spring_displacement(resolution, -0.6, 1.0, 500.0, frame);

    assert_eq!(
        value,
        target + resolution,
        "a million cannot hold this frame's move"
    );
    assert!(
        displacement < 0.06,
        "the displacement must keep the move toward rest, got {displacement}"
    );
}

fn frames_until_rest(
    animatable: &Animatable<f32>,
    composition: &Composition<MemoryApplier>,
    frame_nanos: u64,
    frames: usize,
) -> Option<usize> {
    let runtime = composition.runtime_handle();
    (1..=frames).find(|&frame| {
        runtime.drain_frame_callbacks(frame as u64 * frame_nanos);
        !animatable.is_running()
    })
}

#[test]
fn a_spring_comes_to_rest_beside_a_large_target_at_display_rate() {
    let composition: Composition<MemoryApplier> = Composition::new(MemoryApplier::new());
    let mut animatable = Animatable::new(999_000.0f32, composition.runtime_handle());
    animatable.animateTo(
        1_000_000.0,
        AnimationType::Spring(SpringSpec::new(1.0, 500.0)),
    );

    let rest = frames_until_rest(&animatable, &composition, 16_666_667, 300);

    assert!(
        rest.is_some(),
        "a spring a million pixels out must still come to rest, stuck at {}",
        animatable.state().get()
    );
    assert_eq!(animatable.state().get(), 1_000_000.0);
}

#[test]
fn a_spring_comes_to_rest_when_frames_arrive_microseconds_apart() {
    let composition: Composition<MemoryApplier> = Composition::new(MemoryApplier::new());
    let mut animatable = Animatable::new(0.0f32, composition.runtime_handle());
    animatable.animateTo(285.5, AnimationType::Spring(SpringSpec::new(1.0, 500.0)));

    let rest = frames_until_rest(&animatable, &composition, 50_000, 40_000);

    assert!(
        rest.is_some(),
        "two seconds of 50us frames must bring the spring to rest, stuck at {}",
        animatable.state().get()
    );
    assert_eq!(animatable.state().get(), 285.5);
}

#[test]
fn spring_retarget_preserves_value_space_velocity() {
    let soft = SpringSpec::new(1.0, 50.0);
    let composition: Composition<MemoryApplier> = Composition::new(MemoryApplier::new());
    let mut animatable = Animatable::new(0.0f32, composition.runtime_handle());
    animatable.animateTo(100.0, AnimationType::Spring(soft));

    drive_spring(&animatable, &composition, 4);
    let velocity_before = animatable.velocity();
    assert!(
        velocity_before > 100.0,
        "mid-flight spring should carry substantial velocity, got {velocity_before}"
    );

    animatable.animateTo(-50.0, AnimationType::Spring(soft));
    let velocity_after = animatable.velocity();
    assert_eq!(
        velocity_before, velocity_after,
        "retargeting must not rescale the in-flight velocity"
    );

    let value_at_retarget = animatable.state().get();
    let runtime = composition.runtime_handle();
    runtime.drain_frame_callbacks(5 * 16_666_667);
    runtime.drain_frame_callbacks(6 * 16_666_667);
    let value_after = animatable.state().get();
    assert!(
        value_after > value_at_retarget,
        "carried velocity should keep the value moving in its direction first \
         ({value_at_retarget} -> {value_after})"
    );
}

#[test]
fn spring_retargeted_every_frame_tracks_a_moving_target() {
    let spec = SpringSpec::new(1.0, 1050.0);
    let composition: Composition<MemoryApplier> = Composition::new(MemoryApplier::new());
    let mut animatable = Animatable::new(0.0f32, composition.runtime_handle());
    let runtime = composition.runtime_handle();

    let mut frame_time = 0u64;
    let mut target = 0.0f32;
    for _ in 0..30 {
        target += 10.0;
        let velocity = animatable.velocity();
        animatable.animate_to_with_velocity(target, velocity, AnimationType::Spring(spec));
        frame_time += 16_666_667;
        runtime.drain_frame_callbacks(frame_time);
    }

    let tracked = animatable.state().get();
    assert!(
        tracked > target - 80.0,
        "spring must track a per-frame-retargeted ramp (target {target}, got {tracked})"
    );

    let velocity = animatable.velocity();
    animatable.animate_to_with_velocity(target, velocity, AnimationType::Spring(spec));
    for _ in 0..60 {
        frame_time += 16_666_667;
        runtime.drain_frame_callbacks(frame_time);
    }
    let settled = animatable.state().get();
    assert!(
        (settled - target).abs() < 0.5,
        "spring should settle at the final target, got {settled} vs {target}"
    );
}

// What each of 60 frames shows of an animation whose target moves on by `step`
// before it. The value ends on the last target and asks for no frame then.
fn follow(animation: AnimationType, step: f32) -> Vec<f32> {
    let composition: Composition<MemoryApplier> = Composition::new(MemoryApplier::new());
    let mut animatable = Animatable::new(0.0f32, composition.runtime_handle());
    let runtime = composition.runtime_handle();
    let mut frames = (1_u64..).map(|frame| frame * 16_666_667);
    let mut target = 0.0;
    let mut shown = Vec::new();
    for time in frames.by_ref().take(60) {
        target += step;
        animatable.animateTo(target, animation);
        runtime.drain_frame_callbacks(time);
        shown.push(animatable.state().get());
    }
    for time in frames.take(300) {
        runtime.drain_frame_callbacks(time);
    }
    assert_eq!(animatable.state().get(), target, "the value at rest");
    assert!(
        !animatable.is_running() && !runtime.has_transient_frame_callbacks(),
        "an animation at rest asks for no frame"
    );
    shown
}

fn assert_moves_at_every_frame(shown: &[f32]) {
    assert!(
        shown.is_sorted_by(|before, after| before < after),
        "a frame showed the value of the one before: {shown:?}"
    );
}

// Each step of a slow finger is smaller than the distance at which a spring
// comes to rest. The spring starts from rest then at each step.
#[test]
fn a_spring_that_follows_a_slow_target_moves_at_every_frame() {
    let spring = spring(Spring::DampingRatioNoBouncy, Spring::StiffnessVeryLow);
    assert_moves_at_every_frame(&follow(spring, 0.001));
    assert_moves_at_every_frame(&follow(spring, 10.0));
}

// A tween that takes over from a running one goes on from its last frame.
#[test]
fn a_tween_that_follows_a_target_moves_at_every_frame() {
    let tween = AnimationType::Tween(AnimationSpec::linear(300));
    assert_moves_at_every_frame(&follow(tween, 0.001));
    assert_moves_at_every_frame(&follow(tween, 10.0));
}

#[test]
fn animate_to_with_velocity_seeds_gesture_handoff() {
    let composition: Composition<MemoryApplier> = Composition::new(MemoryApplier::new());
    let mut animatable = Animatable::new(0.0f32, composition.runtime_handle());

    animatable.animate_to_with_velocity(
        0.0,
        800.0,
        AnimationType::Spring(SpringSpec::new(1.0, 200.0)),
    );

    let samples = drive_spring(&animatable, &composition, 90);
    let peak = samples
        .iter()
        .map(|(_, value)| *value)
        .fold(f32::MIN, f32::max);
    assert!(
        peak > 15.0,
        "seeded velocity should carry the value away from the anchor, peak {peak}"
    );
    let last = samples.last().expect("samples").1;
    assert!(
        last.abs() < 0.5,
        "spring should return to the anchor, got {last}"
    );
}

#[test]
fn exact_spring_start_integrates_from_the_event_clock_after_its_delay() {
    let composition: Composition<MemoryApplier> = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let mut animatable = Animatable::new(0.0f32, runtime.clone());
    let start = 100_000_000;

    animatable.animate_to_with_velocity_at(
        100.0,
        0.0,
        AnimationType::Spring(SpringSpec::new(1.0, 200.0).with_delay(20)),
        start,
    );

    runtime.drain_frame_callbacks(start + 10_000_000);
    assert_eq!(animatable.state().get(), 0.0);
    runtime.drain_frame_callbacks(start + 20_000_000);
    assert_eq!(animatable.state().get(), 0.0);
    runtime.drain_frame_callbacks(start + 36_666_667);
    assert!(
        animatable.state().get() > 0.0,
        "the first post-delay frame must integrate elapsed event-clock time"
    );
}

#[test]
fn tween_to_spring_transition_discards_the_stale_spring_clock() {
    let composition: Composition<MemoryApplier> = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let mut animatable = Animatable::new(0.0f32, runtime.clone());

    animatable.animate_to_with_velocity(
        100.0,
        500.0,
        AnimationType::Spring(SpringSpec::new(1.0, 200.0)),
    );
    runtime.drain_frame_callbacks(16_666_667);
    runtime.drain_frame_callbacks(33_333_334);
    assert!(animatable.velocity().abs() > 1.0);

    animatable.animateTo(50.0, AnimationType::Tween(AnimationSpec::linear(1)));
    runtime.drain_frame_callbacks(50_000_001);
    runtime.drain_frame_callbacks(51_000_001);
    assert_eq!(animatable.state().get(), 50.0);
    assert_eq!(animatable.velocity(), 0.0);

    animatable.animateTo(75.0, AnimationType::Spring(SpringSpec::new(1.0, 200.0)));
    runtime.drain_frame_callbacks(67_666_668);
    assert_eq!(
        animatable.state().get(),
        50.0,
        "a fresh spring uses its first callback as its clock origin"
    );
    runtime.drain_frame_callbacks(84_333_335);
    assert!(animatable.state().get() > 50.0);
}

#[test]
fn an_animation_that_starts_at_its_target_with_its_own_spec_stays_idle() {
    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let root_key = location_key(file!(), line!(), column!());
    let mut render = || {
        animate_float_as_state_with_initial(
            1.0,
            1.0,
            AnimationType::Tween(AnimationSpec::linear(700)),
            "settled",
        );
    };
    composition.render(root_key, &mut render).expect("render");
    assert!(
        !runtime.has_frame_callbacks(),
        "a value that starts at its target has nothing to animate, whatever its spec"
    );
}

#[test]
fn an_animatable_reports_the_spec_currently_driving_it() {
    let composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let mut animatable = Animatable::new(0.0f32, runtime);

    assert_eq!(animatable.animation_type(), AnimationType::default());

    let spring = AnimationType::Spring(SpringSpec::default());
    animatable.animateTo(1.0, spring);
    assert_eq!(
        animatable.animation_type(),
        spring,
        "the animatable kept reporting the spec it replaced"
    );
}

#[test]
fn a_surviving_animation_keeps_its_state_when_a_same_statement_neighbor_leaves() {
    fn through_helper(target: f32) -> State<f32> {
        animateFloatAsState(target, AnimationType::default(), "first")
    }

    let mut composition = Composition::new(MemoryApplier::new());
    let root_key = location_key(file!(), line!(), column!());
    let second_state = Rc::new(RefCell::new(None::<State<f32>>));
    let enabled = Rc::new(RefCell::new(true));

    let mut pass = {
        let second_state = Rc::clone(&second_state);
        let enabled = Rc::clone(&enabled);
        move || {
            let second_state = Rc::clone(&second_state);
            let enabled = Rc::clone(&enabled);
            let (_first, second) = (
                enabled.borrow().then_some(100.0).map(through_helper),
                animateFloatAsState(200.0, AnimationType::default(), "second"),
            );
            second_state.borrow_mut().replace(second);
            let _ = &second_state;
        }
    };

    composition
        .render(root_key, &mut pass)
        .expect("initial composition");
    let read = |slot: &Rc<RefCell<Option<State<f32>>>>| {
        slot.borrow().as_ref().expect("state recorded").value()
    };
    assert_eq!(read(&second_state), 200.0);

    *enabled.borrow_mut() = false;
    composition
        .render(root_key, &mut pass)
        .expect("drop the first animation");
    assert_eq!(
        read(&second_state),
        200.0,
        "the surviving animation's target did not change, so it must keep its \
         own settled state, not adopt the vanished neighbor's and re-animate"
    );
}

#[test]
fn exact_retarget_matches_a_frame_sampled_at_the_input_boundary() {
    for motion in [
        spring(0.85, 650.0),
        spring(1.0, 300.0).with_delay(20),
        tween(100, Easing::LinearEasing),
    ] {
        let control: Composition<MemoryApplier> = Composition::new(MemoryApplier::new());
        let subject: Composition<MemoryApplier> = Composition::new(MemoryApplier::new());
        let mut expected = Animatable::new(0.0f32, control.runtime_handle());
        let mut actual = Animatable::new(0.0f32, subject.runtime_handle());
        expected.animate_to_with_velocity_at(100.0, 0.0, motion, 0);
        actual.animate_to_at(100.0, motion, 0);
        for (boundary, target) in [(45_000_000, -80.0), (75_000_000, 120.0), (110_000_000, 0.0)] {
            control.runtime_handle().drain_frame_callbacks(boundary);
            let value = expected.state().get();
            let velocity = expected.velocity();
            expected.animate_to_with_velocity_at(target, velocity, motion, boundary);
            actual.animate_to_at(target, motion, boundary);
            assert!((actual.state().get() - value).abs() < 0.0001);
            assert!((actual.velocity() - velocity).abs() < 0.0001);
            for offset in [5_000_000, 10_000_000] {
                control
                    .runtime_handle()
                    .drain_frame_callbacks(boundary + offset);
                subject
                    .runtime_handle()
                    .drain_frame_callbacks(boundary + offset);
                assert!((actual.state().get() - expected.state().get()).abs() < 0.0001);
            }
        }
        control
            .runtime_handle()
            .drain_frame_callbacks(2_000_000_000);
        subject
            .runtime_handle()
            .drain_frame_callbacks(2_000_000_000);
        assert_eq!(actual.state().get(), 0.0);
        assert_eq!(actual.state().get(), expected.state().get());
        assert!(!actual.is_running());
    }
}

#[test]
fn exact_retarget_never_rewinds_an_already_sampled_animation() {
    let composition: Composition<MemoryApplier> = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let mut animatable = Animatable::new(0.0f32, runtime.clone());
    animatable.animate_to_at(100.0, tween(100, Easing::LinearEasing), 0);
    runtime.drain_frame_callbacks(50_000_000);
    assert_eq!(animatable.state().get(), 50.0);
    animatable.animate_to_at(150.0, tween(100, Easing::LinearEasing), 25_000_000);
    assert_eq!(animatable.state().get(), 50.0);
    runtime.drain_frame_callbacks(75_000_000);
    assert_eq!(animatable.state().get(), 75.0);
}

#[test]
fn less_motion_ends_an_animation_on_its_first_frame() {
    let composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    cranpose_ui_graphics::accessibility::set_platform_accessibility_options(
        cranpose_ui_graphics::accessibility::AccessibilityOptions {
            reduce_motion: true,
            ..cranpose_ui_graphics::accessibility::AccessibilityOptions::default()
        },
    );
    let mut still = Animatable::new(0.0f32, runtime.clone());
    still.animateTo(1.0, tween(300, Easing::LinearEasing));
    let settled = (still.state().value(), still.is_running());
    cranpose_ui_graphics::accessibility::set_platform_accessibility_options(
        cranpose_ui_graphics::accessibility::AccessibilityOptions::default(),
    );
    assert_eq!(
        settled,
        (1.0, false),
        "the value is the target at once and nothing runs"
    );

    let mut moving = Animatable::new(0.0f32, runtime);
    moving.animateTo(1.0, tween(300, Easing::LinearEasing));
    assert!(
        moving.is_running(),
        "with motion on the tween runs over its frames"
    );
    assert_eq!(moving.state().value(), 0.0);
}
