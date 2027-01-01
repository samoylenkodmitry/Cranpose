use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use cranpose::{
    prelude::*,
    watchos::{Application, NextTick},
};
use web_time::Instant;

#[test]
fn text_rasterization_uses_the_app_render_context() {
    let mut app = Application::new(200, 100, 2.0, &[], || {
        Text("Watch text", Modifier::empty(), TextStyle::default());
    })
    .expect("valid surface");
    app.set_active(true);
    assert!(app.tick(1));
    assert!(
        app.pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| *pixel != [18, 18, 24, 255])
    );
}

#[test]
fn text_draws_in_the_fonts_of_the_app() {
    let caprasimo: &[u8] =
        include_bytes!("../../../apps/desktop-demo/assets/explainer/Caprasimo-Regular.ttf");
    let drawn = |fonts: &[&'static [u8]]| {
        let mut app = Application::new(200, 100, 2.0, fonts, || {
            Text("Watch text", Modifier::empty(), TextStyle::default());
        })
        .expect("valid surface");
        app.set_active(true);
        assert!(app.tick(1));
        app.pixels().to_vec()
    };
    assert!(drawn(&[caprasimo]) != drawn(&[]));
}

#[test]
fn shared_content_renders_and_idle_frames_do_not_present() {
    let mut app = Application::new(80, 60, 1.0, &[], || {
        Spacer(
            Modifier::empty()
                .fill_max_size()
                .background(Color(1.0, 0.0, 0.0, 1.0)),
        );
    })
    .expect("valid surface");
    assert!(!app.tick(0));
    app.set_active(true);
    assert!(app.tick(1));
    assert_eq!(app.pixels().len(), 80 * 60 * 4);
    assert_eq!(&app.pixels()[4 * (30 * 80 + 40)..][..4], &[255, 0, 0, 255]);
    assert!(!app.tick(16_000_001));
    app.resize(100, 70, 2.0).expect("resize");
    assert!(app.tick(32_000_001));
    assert_eq!(app.pixels().len(), 100 * 70 * 4);
    assert_eq!(&app.pixels()[4 * (69 * 100 + 99)..][..4], &[255, 0, 0, 255]);
}

#[test]
fn touch_points_and_crown_reach_shared_modifiers() {
    let clicked = Rc::new(Cell::new(0));
    let delta = Rc::new(Cell::new(0.0));
    let click_sink = Rc::clone(&clicked);
    let crown_sink = Rc::clone(&delta);
    let mut app = Application::new(160, 120, 2.0, &[], move || {
        let click_sink = Rc::clone(&click_sink);
        let crown_sink = Rc::clone(&crown_sink);
        Box(
            Modifier::empty()
                .fill_max_size()
                .on_rotary_scroll_event(move |event| {
                    crown_sink.set(event.vertical_scroll_pixels);
                    true
                }),
            BoxSpec::default(),
            move || {
                let click_sink = Rc::clone(&click_sink);
                Spacer(
                    Modifier::empty()
                        .offset(50.0, 40.0)
                        .width(20.0)
                        .height(20.0)
                        .background(Color(1.0, 0.0, 0.0, 1.0))
                        .clickable(move |_| click_sink.set(click_sink.get() + 1)),
                );
            },
        );
    })
    .expect("valid surface");
    app.set_active(true);
    app.tick(1);
    assert_eq!(
        &app.pixels()[4 * (118 * 160 + 138)..][..4],
        &[255, 0, 0, 255]
    );
    assert_ne!(&app.pixels()[4 * (50 * 160 + 60)..][..4], &[255, 0, 0, 255]);
    assert!(app.crown(1.0, 20));
    assert!(delta.get() < 0.0);
    app.touch(0, 60.0, 50.0);
    app.touch(2, 60.0, 50.0);
    app.tick(32_000_001);
    assert_eq!(clicked.get(), 1);
    app.set_active(false);
    assert!(!app.tick(48_000_001));
    assert!(!app.crown(1.0, 50));
    app.touch(0, 70.0, 50.0);
    app.touch(2, 70.0, 50.0);
    app.set_active(true);
    assert!(app.tick(64_000_001));
    assert_eq!(clicked.get(), 1);
}

#[test]
fn invalid_surface_and_input_are_rejected() {
    assert!(Application::new(0, 10, 1.0, &[], || {}).is_err());
    assert!(Application::new(10, 10, f32::NAN, &[], || {}).is_err());
    assert!(Application::new(u32::MAX, u32::MAX, 1.0, &[], || {}).is_err());
    let mut app = Application::new(10, 10, 1.0, &[], || {}).expect("surface");
    assert!(app.resize(0, 10, 1.0).is_err());
    assert_eq!(app.width(), 10);
    assert!(!app.crown(f32::NAN, 0));
    app.touch(99, 0.0, 0.0);
}

#[test]
fn an_app_out_of_the_foreground_is_paused_and_one_off_the_screen_is_stopped() {
    use LifecycleState::{Paused, Resumed, Started, Stopped};
    let mut app = Application::new(10, 10, 1.0, &[], || {}).expect("surface");
    // The lifecycle state is the process's: off the screen it is known.
    app.set_visible(false);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let _observer = observe_lifecycle(move |event| {
        sink.lock().expect("events").push(event.to);
    });
    let expect = |app: &mut Application, step: fn(&mut Application), states: &[_]| {
        step(app);
        let mut seen = seen.lock().expect("events");
        assert_eq!(seen.as_slice(), states);
        seen.clear();
    };
    // The app comes back to the foreground from the background.
    expect(&mut app, |app| app.set_active(true), &[Started, Resumed]);
    // The wrist goes down: the app stays on the screen, and comes back.
    expect(&mut app, |app| app.set_active(false), &[Paused]);
    expect(&mut app, |app| app.set_active(true), &[Resumed]);
    // The watch returns to the clock from the foreground.
    expect(&mut app, |app| app.set_visible(false), &[Paused, Stopped]);
    expect(&mut app, |app| app.set_active(false), &[]);
    // The scene comes back inactive, then active.
    expect(&mut app, |app| app.set_visible(true), &[Started]);
    expect(&mut app, |app| app.set_visible(true), &[]);
    expect(&mut app, |app| app.set_active(true), &[Resumed]);
}

#[test]
fn content_reads_that_it_runs_on_a_watch() {
    let seen = Rc::new(Cell::new(UiModeType::Normal));
    let sink = Rc::clone(&seen);
    let mut app = Application::new(100, 100, 2.0, &[], move || {
        sink.set(local_configuration().current().ui_mode_type);
    })
    .expect("valid surface");
    app.set_active(true);
    app.tick(1);
    assert_eq!(seen.get(), UiModeType::Watch);
}

#[test]
fn the_safe_area_reaches_content() {
    let seen = Rc::new(Cell::new(EdgeInsets::default()));
    let sink = Rc::clone(&seen);
    let mut app = Application::new(100, 100, 2.0, &[], move || {
        sink.set(local_safe_area_insets().current());
    })
    .expect("valid surface");
    app.set_active(true);
    app.tick(1);
    assert_eq!(seen.get(), EdgeInsets::default());
    // The clock's edge; a broken edge counts as none.
    app.set_safe_area(0.0, 32.0, -4.0, f32::NAN);
    app.tick(16_000_001);
    assert_eq!(seen.get(), EdgeInsets::from_components(0.0, 32.0, 0.0, 0.0));
}

// A composition counter that equals itself while it counts, so the reader
// that holds it skips when nothing it reads changed.
#[derive(Clone, Default)]
struct Count(Rc<Cell<u32>>);

impl PartialEq for Count {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Count {
    fn add(&self) {
        self.0.set(self.0.get() + 1);
    }
}

#[composable]
fn SafeAreaReader(compositions: Count, seen: Rc<Cell<EdgeInsets>>) {
    compositions.add();
    seen.set(local_safe_area_insets().current());
}

#[test]
fn a_safe_area_change_composes_its_readers_and_not_the_root() {
    let (roots, readers) = (Count::default(), Count::default());
    let seen = Rc::new(Cell::new(EdgeInsets::default()));
    let (root, reader, sink) = (roots.clone(), readers.clone(), Rc::clone(&seen));
    let mut app = Application::new(100, 100, 2.0, &[], move || {
        root.add();
        SafeAreaReader(reader.clone(), Rc::clone(&sink));
    })
    .expect("valid surface");
    app.set_active(true);
    app.tick(1);
    let (root_compositions, reader_compositions) = (roots.0.get(), readers.0.get());

    app.set_safe_area(0.0, 32.0, 0.0, 0.0);
    app.tick(16_000_001);
    assert_eq!(seen.get(), EdgeInsets::from_components(0.0, 32.0, 0.0, 0.0));
    assert_eq!(
        readers.0.get(),
        reader_compositions + 1,
        "the reader composes again"
    );
    assert_eq!(roots.0.get(), root_compositions, "the root does not");
}

/// The scroll indicator draws where its list stands: after the crown moves the
/// list, the next frame carries the moved thumb, the same picture a frame
/// drawn from scratch gives.
#[test]
fn the_scroll_indicator_follows_the_list_the_crown_moves() {
    use cranpose::{
        round_scaling_list::CentreAnchor,
        widgets::wear::{
            ScreenScaffold, ScreenScaffoldSpec, ScrollIndicatorSpec, WearScalingLazyColumn,
            WearScalingLazyColumnSpec, rememberWearScalingListState,
        },
    };
    let mut app = Application::new(200, 200, 1.0, &[], || {
        let list = rememberWearScalingListState(CentreAnchor::default());
        ScreenScaffold(
            Modifier::empty().fill_max_size(),
            list,
            ScreenScaffoldSpec::default().indicator(ScrollIndicatorSpec::default().alpha(1.0)),
            move || {
                WearScalingLazyColumn(
                    Modifier::empty().fill_max_size(),
                    list,
                    WearScalingLazyColumnSpec::default(),
                    |scope| {
                        scope.items(30, |_| {
                            Spacer(
                                Modifier::empty()
                                    .fill_max_width()
                                    .height(40.0)
                                    .background(Color(0.2, 0.4, 0.8, 1.0)),
                            );
                        });
                    },
                );
            },
        );
    })
    .expect("valid surface");
    app.set_active(true);
    let mut now = 0u64;
    let mut frames = |app: &mut Application, count: u64| {
        for _ in 0..count {
            now += 16_666_667;
            app.tick(now);
        }
        now
    };
    let start = frames(&mut app, 30);
    let before = app.pixels().to_vec();
    for step in 0..20u64 {
        app.crown(-3.0, start / 1_000_000 + step * 16);
        frames(&mut app, 1);
    }
    frames(&mut app, 60);
    let scrolled = app.pixels().to_vec();
    assert_ne!(before, scrolled, "the crown moves the list");
    // A resize there and back lays out and draws every node again.
    app.resize(202, 200, 1.0).expect("resize");
    frames(&mut app, 2);
    app.resize(200, 200, 1.0).expect("resize");
    frames(&mut app, 2);
    assert!(
        scrolled == app.pixels(),
        "after the scroll, the frame differs from the same screen drawn from scratch"
    );
}

/// The sprites of the current picture, `SPRITE_FLOATS` numbers each.
fn sprite_records(app: &mut Application) -> Vec<Vec<f32>> {
    use cranpose::watchos::SPRITE_FLOATS;
    app.sprites()
        .sprites()
        .as_chunks::<SPRITE_FLOATS>()
        .0
        .iter()
        .map(|sprite| sprite.to_vec())
        .collect()
}

fn kind_of(sprite: &[f32]) -> f32 {
    sprite[cranpose::watchos::field::KIND]
}

/// Shapes reach SpriteKit as numbers and text as a texture, which is uploaded
/// once, kept while the picture stays, and kept again when the text moves by
/// whole pixels: the quad moves and nothing is drawn again.
#[test]
fn sprites_carry_shapes_as_numbers_and_text_as_a_kept_texture() {
    use cranpose::watchos::field;
    const TEXTURE: f32 = 0.0;
    const FILL: f32 = 1.0;
    const ARC: f32 = 3.0;
    let shift_sink: Rc<Cell<Option<MutableState<f32>>>> = Rc::new(Cell::new(None));
    let sink = Rc::clone(&shift_sink);
    let mut app = Application::new(120, 120, 2.0, &[], move || {
        let shift = remember(|| mutableStateOf(0.0_f32)).with(|state| *state);
        sink.set(Some(shift));
        Box(
            Modifier::empty().fill_max_size(),
            BoxSpec::default(),
            move || {
                Canvas(Modifier::empty().fill_max_size(), |scope| {
                    scope.draw_rect(Brush::solid(Color(0.1, 0.2, 0.3, 1.0)));
                    scope.draw_arc(
                        Brush::solid(Color(1.0, 1.0, 1.0, 1.0)),
                        Point::new(30.0, 30.0),
                        20.0,
                        0.0,
                        1.0,
                        Stroke::new(4.0),
                    );
                });
                Text(
                    "Score",
                    Modifier::empty().offset(shift.value(), 10.0),
                    TextStyle::default(),
                );
            },
        );
    })
    .expect("valid surface");
    app.set_active(true);
    assert!(app.tick(1));
    let first = sprite_records(&mut app);
    let kinds: Vec<f32> = first.iter().map(|sprite| kind_of(sprite)).collect();
    assert!(kinds.contains(&FILL), "the background is a fill: {kinds:?}");
    assert!(kinds.contains(&ARC), "the arc is an arc: {kinds:?}");
    assert_eq!(
        app.sprites().uploads().len(),
        1,
        "the text is drawn into one texture"
    );
    let text = first
        .iter()
        .position(|sprite| kind_of(sprite) == TEXTURE)
        .expect("the text is a texture sprite");

    assert!(
        !app.tick(16_000_001),
        "an unchanged picture presents nothing"
    );
    assert_eq!(sprite_records(&mut app), first);

    shift_sink.get().expect("composed").set(3.0);
    assert!(app.tick(32_000_001));
    let moved = sprite_records(&mut app);
    assert!(
        app.sprites().uploads().is_empty(),
        "text moved by whole pixels keeps its texture"
    );
    assert_eq!(moved[text][field::KIND + 1], first[text][field::KIND + 1]);
    assert_eq!(moved[text][field::FRAME], first[text][field::FRAME] + 6.0);
}

/// A texture no sprite shows any more is released once it has gone unused
/// for a while, so text that changes every frame keeps a bounded set.
#[test]
fn sprites_release_textures_nothing_shows() {
    let count_sink: Rc<Cell<Option<MutableState<u32>>>> = Rc::new(Cell::new(None));
    let sink = Rc::clone(&count_sink);
    let mut app = Application::new(120, 60, 1.0, &[], move || {
        let count = remember(|| mutableStateOf(0_u32)).with(|state| *state);
        sink.set(Some(count));
        Text(
            format!("{}", count.value()),
            Modifier::empty(),
            TextStyle::default(),
        );
    })
    .expect("valid surface");
    app.set_active(true);
    let count = {
        app.tick(1);
        count_sink.get().expect("composed")
    };
    let mut uploaded = 0usize;
    let mut released = 0usize;
    for frame in 1..=200u32 {
        count.set(frame);
        app.tick(u64::from(frame) * 16_666_667 + 1);
        let sprites = app.sprites();
        uploaded += sprites.uploads().len();
        released += sprites.releases().len();
    }
    assert_eq!(uploaded, 200, "every new number is a new texture");
    assert!(
        released > 100,
        "old numbers are let go: {released} of {uploaded}"
    );
    assert!(
        uploaded - released <= 64,
        "{} textures stay alive",
        uploaded - released
    );
}

/// A sprite is cut to the whole pixels its clip leaves, as the rasterizer
/// cuts the shape.
#[test]
fn sprites_are_cut_to_their_clip() {
    let mut app = Application::new(200, 200, 2.0, &[], || {
        Box(
            Modifier::empty().width(20.0).height(20.0).clip_to_bounds(),
            BoxSpec::default(),
            || {
                Canvas(Modifier::empty().fill_max_size(), |scope| {
                    scope.draw_circle(
                        Brush::solid(Color(1.0, 0.0, 0.0, 1.0)),
                        Point::new(10.0, 10.0),
                        40.0,
                    );
                });
            },
        );
    })
    .expect("valid surface");
    app.set_active(true);
    app.tick(1);
    use cranpose::watchos::field;
    for sprite in sprite_records(&mut app) {
        let frame = &sprite[field::FRAME..field::FRAME + 4];
        assert!(
            frame[0] >= 0.0
                && frame[1] >= 0.0
                && frame[0] + frame[2] <= 40.0
                && frame[1] + frame[3] <= 40.0,
            "a sprite reaches past its 40-pixel clip: {frame:?}"
        );
    }
}

// A host stops its frame loop on whatever `next_tick` gives besides the next
// frame, so these follow a resting host through its wakes.

fn sweeping() {
    let transition = cranpose_animation::rememberInfiniteTransition("sweep");
    let spec = cranpose_animation::infiniteRepeatable(
        cranpose_animation::AnimationSpec::linear(100),
        cranpose_animation::RepeatMode::Restart,
        cranpose_animation::StartOffset::default(),
    );
    let fraction = transition.animateFloat(0.0, 1.0, spec, "fraction").value();
    Spacer(
        Modifier::empty()
            .fill_max_width_fraction(fraction)
            .fill_max_height()
            .background(Color(1.0, 0.0, 0.0, 1.0)),
    );
}

#[test]
fn a_still_screen_needs_no_tick_until_woken() {
    let mut app = Application::new(80, 60, 1.0, &[], || {
        Spacer(
            Modifier::empty()
                .fill_max_size()
                .background(Color(1.0, 0.0, 0.0, 1.0)),
        );
    })
    .expect("valid surface");
    app.set_active(true);
    assert!(app.tick(1));
    sleeps_after_its_trim(&mut app, 1);
}

// Ticks `app`, last ticked at `frame_time`, once at the time of its trim at
// rest, as a host that wakes there does: then it needs no tick until woken.
#[expect(
    clippy::disallowed_methods,
    reason = "the test waits for the trim's time as a host does"
)]
fn sleeps_after_its_trim(app: &mut Application, frame_time: u64) {
    let NextTick::At(at) = app.next_tick() else {
        panic!("a resting app asks for a tick at its trim");
    };
    std::thread::sleep(at.saturating_duration_since(Instant::now()));
    app.tick(frame_time + 1);
    assert_eq!(app.next_tick(), NextTick::OnWake);
}

#[test]
fn an_animation_needs_every_frame() {
    let mut app = Application::new(80, 60, 1.0, &[], sweeping).expect("valid surface");
    app.set_active(true);
    app.tick(1);
    assert_eq!(app.next_tick(), NextTick::NextFrame);
}

#[test]
fn an_inactive_app_needs_no_tick_while_it_animates() {
    let mut app = Application::new(80, 60, 1.0, &[], sweeping).expect("valid surface");
    app.set_active(true);
    app.tick(1);
    app.set_active(false);
    assert_eq!(app.next_tick(), NextTick::OnWake);
}

#[test]
fn a_delay_wakes_a_resting_host_and_its_change_shows() {
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    let mut app = Application::new(40, 30, 1.0, &[], || {
        let done = rememberMutableStateOf(|| false);
        LaunchedEffect((), async move |_| {
            delay(Duration::from_millis(20)).await;
            done.set(true);
        });
        let color = if done.get() {
            Color(0.0, 1.0, 0.0, 1.0)
        } else {
            Color(1.0, 0.0, 0.0, 1.0)
        };
        Spacer(Modifier::empty().fill_max_size().background(color));
    })
    .expect("valid surface");
    let woken = Arc::new(AtomicBool::new(false));
    let sink = Arc::clone(&woken);
    app.set_frame_waker(move || sink.store(true, Ordering::Release));
    app.set_active(true);
    app.tick(1);
    assert_ne!(app.next_tick(), NextTick::NextFrame);

    let center = |app: &mut Application| -> [u8; 4] {
        let at = 4 * (15 * 40 + 20);
        app.pixels()[at..at + 4].try_into().expect("four bytes")
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut frame_time = 1;
    while center(&mut app) != GREEN {
        assert!(Instant::now() < deadline, "the delay never woke the host");
        let due = match app.next_tick() {
            NextTick::NextFrame => true,
            NextTick::At(at) => Instant::now() >= at,
            NextTick::OnWake => woken.swap(false, Ordering::AcqRel),
        };
        if due {
            frame_time += 16_000_000;
            app.tick(frame_time);
        } else {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    sleeps_after_its_trim(&mut app, frame_time);
}

#[cfg(feature = "video")]
#[test]
fn video_capabilities_report_unavailable_on_watchos_and_pixels_renderer() {
    assert!(!video_surface_supported());
    assert!(!media_capabilities().video);
    let mut app = Application::new(80, 60, 1.0, &[], || {
        Spacer(
            Modifier::empty()
                .fill_max_size()
                .background(Color(0.0, 0.0, 0.0, 1.0)),
        );
    })
    .expect("valid surface");
    app.set_active(true);
    assert!(app.tick(1));
}

#[test]
fn sprite_cache_honors_device_process_memory_limit() {
    struct TinyLimit;
    impl DeviceInfo for TinyLimit {
        fn total_memory_bytes(&self) -> Option<u64> {
            Some(8)
        }
    }

    clear_platform_device_info();
    set_platform_device_info(Rc::new(TinyLimit));
    let show: Rc<std::cell::RefCell<Option<MutableState<bool>>>> =
        Rc::new(std::cell::RefCell::new(None));
    let show_slot = Rc::clone(&show);
    let mut app = Application::new(120, 80, 1.0, &[], move || {
        let visible = remember(|| mutableStateOf(true)).with(|state| *state);
        *show_slot.borrow_mut() = Some(visible);
        if visible.get() {
            Box(
                Modifier::empty()
                    .size_points(40.0, 20.0)
                    .graphics_layer(|| GraphicsLayer {
                        rotation_z: 25.0,
                        ..GraphicsLayer::default()
                    })
                    .background(Color(0.9, 0.3, 0.2, 1.0)),
                BoxSpec::default(),
                || {},
            );
        }
    })
    .expect("valid surface");
    app.set_active(true);
    assert!(app.tick(1), "initial watchos frame ticks");
    let first_id = app
        .sprites()
        .uploads()
        .first()
        .expect("rotated box uploads a sprite texture")
        .id;
    assert!(
        app.last_sprites().texture_bytes() > 0,
        "initial watchos frame reports retained texture bytes"
    );

    show.borrow().expect("visible state recorded").set(false);
    assert!(app.tick(16_666_667), "hidden watchos frame ticks");
    let after = app.sprites();
    let released = after.releases().contains(&first_id);
    let remaining_bytes = after.texture_bytes();
    clear_platform_device_info();
    assert!(
        released,
        "tight process memory limit releases unused watchos sprite texture {first_id} immediately"
    );
    assert_eq!(
        remaining_bytes, 0,
        "retained watchos sprite texture bytes drop to zero under a 1-byte budget"
    );
}
