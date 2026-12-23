use crate::AppLauncher;

fn shows_inspector(launcher: &AppLauncher) -> bool {
    launcher.settings.developer_tools.shows_inspector()
}

#[test]
fn the_inspector_shows_in_debug_builds_unless_the_app_says_otherwise() {
    assert_eq!(shows_inspector(&AppLauncher::new()), cfg!(debug_assertions));
    for enabled in [false, true] {
        assert_eq!(
            shows_inspector(&AppLauncher::new().with_developer_inspector(enabled)),
            enabled
        );
    }
}

#[cfg(all(
    feature = "desktop-shell",
    feature = "renderer-wgpu",
    feature = "robot"
))]
#[test]
fn a_robot_hides_the_inspector_unless_the_app_asks_for_it() {
    assert!(!shows_inspector(
        &AppLauncher::new().with_test_driver(|_| {})
    ));
    for enabled in [false, true] {
        let before = AppLauncher::new()
            .with_developer_inspector(enabled)
            .with_test_driver(|_| {});
        let after = AppLauncher::new()
            .with_test_driver(|_| {})
            .with_developer_inspector(enabled);
        assert_eq!(shows_inspector(&before), enabled);
        assert_eq!(shows_inspector(&after), enabled);
    }
}
