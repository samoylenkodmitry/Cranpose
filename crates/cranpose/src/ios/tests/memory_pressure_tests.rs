use std::sync::{Arc, Mutex};

use cranpose_services::{MemoryPressure, observe_memory_pressure};

#[test]
fn uikit_memory_warning_publishes_critical_pressure_and_tightens_headroom() {
    let seen: Arc<Mutex<Vec<MemoryPressure>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let _observer = observe_memory_pressure(move |report| {
        sink.lock().expect("pressure log lock").push(report);
    });

    super::register();
    super::register();

    #[cfg(feature = "renderer-wgpu")]
    let composition = {
        let env = crate::platform_env::PlatformEnvironment::new();
        let composition = cranpose_ui::run_test_composition(move || {
            env.compose_root(|| {});
        });
        assert_eq!(
            composition.with_app_context(cranpose_ui::current_memory_headroom),
            cranpose_ui::MemoryHeadroom::Ample
        );
        composition
    };

    super::post_memory_warning_notification();

    assert_eq!(
        *seen.lock().expect("pressure log lock"),
        vec![MemoryPressure::Critical],
        "registering twice must still deliver one critical report per warning"
    );

    #[cfg(feature = "renderer-wgpu")]
    assert!(
        crate::platform_env::tests::pump_until(&composition, || {
            composition.with_app_context(cranpose_ui::current_memory_headroom)
                == cranpose_ui::MemoryHeadroom::Tight
        }),
        "UIKit memory warning must tighten memory headroom"
    );
}
