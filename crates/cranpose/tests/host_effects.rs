use std::{
    cell::Cell,
    rc::Rc,
    sync::{Mutex, MutexGuard, PoisonError},
};

use cranpose::{
    SystemBarAppearance,
    SystemBarIcons::{self, Dark, FollowSystem, Light},
    liquid::{LiquidColors, LiquidPalette, LiquidTheme, LiquidThemeSpec, SchemeMode},
};
use cranpose_core::rememberMutableStateOf;
use cranpose_services::system_bar_icons;
use cranpose_ui::run_test_composition;
use cranpose_ui_graphics::Color;

// The bars belong to the process, so one test at a time shows a theme or asks for icons.
pub(crate) fn system_bars() -> MutexGuard<'static, ()> {
    static BARS: Mutex<()> = Mutex::new(());
    BARS.lock().unwrap_or_else(PoisonError::into_inner)
}

#[test]
fn keeping_the_screen_on_composes_enabled_and_disabled() {
    for enabled in [false, true] {
        run_test_composition(move || cranpose::KeepScreenOn(enabled));
    }
    cranpose_services::set_keep_screen_on(false);
}

#[test]
fn system_bar_icons_return_to_the_system_when_the_composition_goes() {
    let _bars = system_bars();
    run_test_composition(|| SystemBarAppearance(Light));
    assert_eq!(
        system_bar_icons(),
        FollowSystem,
        "system bar icons outlived the composition that asked for them"
    );
}

#[test]
fn a_theme_with_a_fixed_scheme_asks_for_icons_that_show_on_it() {
    let _bars = system_bars();
    let custom = LiquidPalette::Custom(LiquidColors::dark(Color::RED));
    for (spec, icons) in [
        (LiquidThemeSpec::system(SchemeMode::Dark), Light),
        (LiquidThemeSpec::system(SchemeMode::Light), Dark),
        (LiquidThemeSpec::system(SchemeMode::Auto), FollowSystem),
        (
            LiquidThemeSpec {
                palette: custom,
                ..Default::default()
            },
            Light,
        ),
    ] {
        let composition = run_test_composition(move || LiquidTheme(spec.clone(), || {}));
        assert_eq!(system_bar_icons(), icons);
        drop(composition);
        assert_eq!(system_bar_icons(), FollowSystem);
    }
}

#[test]
fn the_bars_follow_the_outermost_theme_as_its_scheme_changes_and_it_leaves() {
    let _bars = system_bars();
    let state = Rc::new(Cell::new(None));
    let shared = Rc::clone(&state);
    let mut composition = run_test_composition(move || {
        let scheme = rememberMutableStateOf(|| Some(SchemeMode::Dark));
        shared.set(Some(scheme));
        if let Some(scheme) = scheme.get() {
            LiquidTheme(LiquidThemeSpec::system(scheme), || {
                LiquidTheme(LiquidThemeSpec::system(SchemeMode::Light), || {});
            });
        }
    });
    let scheme = state.get().expect("the test content composed");
    assert_eq!(system_bar_icons(), Light);
    for (next, icons) in [
        (Some(SchemeMode::Light), Dark),
        (Some(SchemeMode::Auto), FollowSystem),
        (Some(SchemeMode::Dark), Light),
        (None, FollowSystem),
    ] {
        scheme.set(next);
        composition
            .process_invalid_scopes()
            .expect("the new scheme composes");
        assert_eq!(system_bar_icons(), icons, "after a change to {next:?}");
    }
}

#[test]
fn a_theme_that_follows_the_system_leaves_the_bars_to_the_other_themes() {
    let _bars = system_bars();
    let composition = run_test_composition(|| {
        LiquidTheme(LiquidThemeSpec::system(SchemeMode::Dark), || {});
        LiquidTheme(LiquidThemeSpec::default(), || {});
    });
    assert_eq!(system_bar_icons(), Light);
    drop(composition);
    assert_eq!(system_bar_icons(), FollowSystem);
}

#[test]
fn the_icons_an_app_asks_for_win_over_its_theme() {
    let _bars = system_bars();
    let dark = || LiquidThemeSpec::system(SchemeMode::Dark);
    for icons in [Dark, FollowSystem] {
        let inside = run_test_composition(move || {
            LiquidTheme(dark(), move || SystemBarAppearance(icons));
        });
        assert_eq!(system_bar_icons(), icons, "asked for inside the theme");
        drop(inside);
        let before = run_test_composition(move || {
            SystemBarAppearance(icons);
            LiquidTheme(dark(), || {});
        });
        assert_eq!(system_bar_icons(), icons, "asked for before the theme");
        drop(before);
    }

    let state = Rc::new(Cell::new(None));
    let shared = Rc::clone(&state);
    let mut composition = run_test_composition(move || {
        let app = rememberMutableStateOf(|| Some(Dark));
        shared.set(Some(app));
        LiquidTheme(dark(), move || {
            if let Some(icons) = app.get() {
                SystemBarAppearance(icons);
            }
        });
    });
    assert_eq!(system_bar_icons(), Dark);
    state
        .get()
        .expect("the test content composed")
        .set(None::<SystemBarIcons>);
    composition
        .process_invalid_scopes()
        .expect("the app's call leaves");
    assert_eq!(
        system_bar_icons(),
        Light,
        "the theme's icons did not return after the app's call left"
    );
}

#[test]
fn a_back_handler_composes_and_releases_its_interception() {
    let pressed = Rc::new(Cell::new(0usize));
    let counter = Rc::clone(&pressed);
    run_test_composition(move || {
        let counter = Rc::clone(&counter);
        cranpose::BackHandler(true, move || counter.set(counter.get() + 1));
    });
    assert_eq!(pressed.get(), 0, "nothing pressed back, yet it fired");
    assert!(
        !cranpose_services::back_interception_enabled(),
        "back interception outlived the composition that asked for it"
    );
}

#[test]
fn a_lifecycle_effect_composes_and_sees_nothing_until_the_host_says_so() {
    let events = Rc::new(Cell::new(0usize));
    let counter = Rc::clone(&events);
    run_test_composition(move || {
        let counter = Rc::clone(&counter);
        cranpose::LifecycleEffect((), move |_event| counter.set(counter.get() + 1));
    });
    assert_eq!(
        events.get(),
        0,
        "a lifecycle event arrived with no host to send one"
    );
}

#[test]
fn a_frame_effect_composes_running_and_stopped() {
    let frames = Rc::new(Cell::new(0usize));
    for running in [false, true] {
        let counter = Rc::clone(&frames);
        run_test_composition(move || {
            let counter = Rc::clone(&counter);
            cranpose::FrameEffect((), running, move |_nanos| counter.set(counter.get() + 1));
        });
    }
    assert_eq!(
        frames.get(),
        0,
        "a frame was delivered without one being dispatched"
    );
}

#[test]
fn the_update_state_is_readable_from_composition_and_starts_unknown() {
    run_test_composition(|| {
        let status = cranpose::rememberAppUpdateState();
        assert_eq!(
            status.get(),
            cranpose_services::AppUpdateStatus::default(),
            "an update was reported with no backend to report one"
        );
    });
}

#[test]
fn a_window_state_reports_the_size_it_was_created_with() {
    run_test_composition(|| {
        let state = cranpose::rememberWindowState(320.0, 240.0);
        assert_eq!(
            state.size_non_reactive(),
            cranpose_ui::Size::new(320.0, 240.0)
        );
    });
}
