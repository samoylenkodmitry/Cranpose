use super::DeclaredSize;
use crate::native_window::NativeWindowOptions;

#[test]
fn external_resize_stays_when_declared_size_is_unchanged() {
    let initial = NativeWindowOptions::new("Editor", 1280.0, 760.0);
    let mut declared = DeclaredSize::from_options(&initial);

    let mut live = initial;
    live.width = 900.0;
    live.height = 600.0;

    let mut requested = NativeWindowOptions::new("Editor", 1280.0, 760.0);
    declared.reconcile(&live, &mut requested);

    assert_eq!(requested, live);
}

#[test]
fn title_update_after_external_resize_keeps_live_size() {
    let initial = NativeWindowOptions::new("Editor", 1280.0, 760.0);
    let mut declared = DeclaredSize::from_options(&initial);

    let mut live = initial;
    live.width = 960.0;
    live.height = 640.0;

    let mut requested = NativeWindowOptions::new("Editor - Connected", 1280.0, 760.0);
    declared.reconcile(&live, &mut requested);

    assert_eq!(requested.title, "Editor - Connected");
    assert_eq!(requested.width, 960.0);
    assert_eq!(requested.height, 640.0);
}

#[test]
fn programmatic_size_change_overrides_external_resize() {
    let initial = NativeWindowOptions::new("Panel", 800.0, 600.0);
    let mut declared = DeclaredSize::from_options(&initial);

    let mut live = initial;
    live.width = 920.0;
    live.height = 680.0;

    let mut same = NativeWindowOptions::new("Panel", 800.0, 600.0);
    declared.reconcile(&live, &mut same);
    assert_eq!((same.width, same.height), (920.0, 680.0));

    let mut resized = NativeWindowOptions::new("Panel", 1040.0, 600.0);
    declared.reconcile(&live, &mut resized);
    assert_eq!((resized.width, resized.height), (1040.0, 600.0));
}

#[test]
fn state_bound_window_can_return_to_initial_size_programmatically() {
    let initial = NativeWindowOptions::new("Editor", 1280.0, 760.0);
    let mut declared = DeclaredSize::from_options(&initial);

    let mut live = initial;
    live.width = 900.0;
    live.height = 600.0;

    let mut synced_from_state = NativeWindowOptions::new("Editor", 900.0, 600.0);
    declared.reconcile(&live, &mut synced_from_state);
    assert_eq!(synced_from_state, live);

    let mut reset_to_initial = NativeWindowOptions::new("Editor", 1280.0, 760.0);
    declared.reconcile(&live, &mut reset_to_initial);
    assert_eq!(
        (reset_to_initial.width, reset_to_initial.height),
        (1280.0, 760.0)
    );
}
