use std::{cell::Cell, rc::Rc};

use cranpose_ui::{Configuration, EdgeInsets, UiModeType, local_safe_area_insets};

use super::PlatformEnvironment;

// The safe area content reads under a platform that reports `reported` on a
// device of `kind`.
fn content_safe_area(kind: UiModeType, reported: EdgeInsets) -> EdgeInsets {
    let env = PlatformEnvironment::new();
    env.set_configuration(Configuration { ui_mode_type: kind });
    env.set_safe_area(reported);
    let seen = Rc::new(Cell::new(EdgeInsets::default()));
    let sink = Rc::clone(&seen);
    let _composition = cranpose_ui::run_test_composition(move || {
        let sink = Rc::clone(&sink);
        env.compose_root(move || sink.set(local_safe_area_insets().current()));
    });
    seen.get()
}

#[test]
fn a_tv_keeps_content_inside_its_overscan_margins() {
    assert_eq!(
        content_safe_area(UiModeType::Television, EdgeInsets::default()),
        EdgeInsets::from_components(48.0, 27.0, 48.0, 27.0)
    );
    assert_eq!(
        content_safe_area(
            UiModeType::Television,
            EdgeInsets::from_components(80.0, 60.0, 80.0, 60.0)
        ),
        EdgeInsets::from_components(80.0, 60.0, 80.0, 60.0),
        "a wider reported margin stands"
    );
    assert_eq!(
        content_safe_area(UiModeType::Normal, EdgeInsets::default()),
        EdgeInsets::default(),
        "other devices keep what the platform reports"
    );
}

#[cfg(any(target_os = "android", target_os = "ios", not(feature = "framebuffer")))]
pub(crate) fn pump_until(
    composition: &cranpose_ui::TestComposition,
    done: impl Fn() -> bool,
) -> bool {
    let runtime = composition.runtime_handle();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while std::time::Instant::now() < deadline {
        composition.with_app_context(|| runtime.drain_ui());
        if done() {
            return true;
        }
        std::thread::yield_now();
    }
    done()
}

#[cfg(not(feature = "framebuffer"))]
#[test]
fn memory_pressure_switches_headroom_to_tight_and_ignores_ui_hidden() {
    use cranpose_services::{MemoryPressure, publish_memory_pressure};
    use cranpose_ui::{MemoryHeadroom, current_memory_headroom};

    let env = PlatformEnvironment::new();
    let composition = cranpose_ui::run_test_composition(move || {
        env.compose_root(|| {});
    });
    assert_eq!(
        composition.with_app_context(current_memory_headroom),
        MemoryHeadroom::Ample
    );

    publish_memory_pressure(MemoryPressure::UiHidden);
    composition.with_app_context(|| composition.runtime_handle().drain_ui());
    assert_eq!(
        composition.with_app_context(current_memory_headroom),
        MemoryHeadroom::Ample
    );

    publish_memory_pressure(MemoryPressure::Critical);
    assert!(
        pump_until(&composition, || {
            composition.with_app_context(current_memory_headroom) == MemoryHeadroom::Tight
        }),
        "critical memory pressure must tighten memory headroom"
    );
}
