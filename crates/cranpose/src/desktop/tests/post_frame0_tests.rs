use super::*;

#[test]
fn initial_placeholder_is_skipped_on_headless_and_inline_wayland_only() {
    assert!(!needs_initial_placeholder_frame(
        LaunchVisibility::Headless,
        PlaceholderDisplay::Other,
        PresentMode::Inline,
    ));
    assert!(!needs_initial_placeholder_frame(
        LaunchVisibility::Headless,
        PlaceholderDisplay::Other,
        PresentMode::Thread,
    ));
    assert!(!needs_initial_placeholder_frame(
        LaunchVisibility::Visible,
        PlaceholderDisplay::Wayland,
        PresentMode::Inline,
    ));
    assert!(needs_initial_placeholder_frame(
        LaunchVisibility::Visible,
        PlaceholderDisplay::Wayland,
        PresentMode::Thread,
    ));
    assert!(needs_initial_placeholder_frame(
        LaunchVisibility::Visible,
        PlaceholderDisplay::Other,
        PresentMode::Inline,
    ));
    assert!(needs_initial_placeholder_frame(
        LaunchVisibility::Visible,
        PlaceholderDisplay::Other,
        PresentMode::Thread,
    ));
}

#[test]
fn primary_screen_origin_starts_dirty_and_marks_dirty_again() {
    let mut origin = PrimaryScreenOrigin::default();
    assert_eq!(origin, PrimaryScreenOrigin::Dirty);
    origin = PrimaryScreenOrigin::Synced;
    origin.mark_dirty();
    assert_eq!(origin, PrimaryScreenOrigin::Dirty);
}

#[cfg(target_os = "linux")]
mod linux_theme_probe {
    use std::{
        cell::Cell,
        fs,
        os::unix::fs::PermissionsExt,
        path::{Path, PathBuf},
        process::Command,
        rc::Rc,
        time::{SystemTime, UNIX_EPOCH},
    };

    use cranpose_services::{SystemTheme, default_system_theme, isSystemInDarkTheme};

    use super::*;
    use crate::platform_env::PlatformEnvironment;

    const CASE_ENV: &str = "TEST_THEME_PROBE_CASE";
    const LOG_ENV: &str = "TEST_THEME_PROBE_LOG";
    const TEST_PATH: &str = "desktop::event_loop::post_frame0::tests::linux_theme_probe::theme_at_first_frame_matches_gnome_and_non_gnome_fallback";

    fn write_script(dir: &Path, name: &str, body: &str) {
        let path = dir.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write fake executable");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
            .expect("mark fake executable runnable");
    }

    fn unique_temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-output")
            .join(format!(
                "cranpose-theme-probe-{tag}-{}-{nanos}",
                std::process::id()
            ));
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    fn compose_first_frame_dark(env: Rc<PlatformEnvironment>) -> bool {
        let seen = Rc::new(Cell::new(None));
        let sink = Rc::clone(&seen);
        let _composition = cranpose_ui::run_test_composition(move || {
            let sink = Rc::clone(&sink);
            env.compose_root(move || {
                sink.set(Some(isSystemInDarkTheme()));
            });
        });
        seen.get().expect("first frame observed system theme")
    }

    fn run_child_case(case: &str) {
        let platform_env = PlatformEnvironment::new();
        let mut probe = OptionsProbe::start(OptionsSource::System, || {});
        seed_theme_from_probe_with(&platform_env, &mut probe);
        let first_frame_dark = compose_first_frame_dark(Rc::clone(&platform_env));
        let expected_dark = match case {
            "gnome-dark"
            | "kde-fallback-dark"
            | "env-wins-over-gnome"
            | "probe-timeout-falls-through-to-default" => true,
            "gnome-light-wins-over-dark-gtk" | "no-desktop-fallback-light" => false,
            other => panic!("unexpected theme probe case {other}"),
        };
        assert_eq!(
            first_frame_dark, expected_dark,
            "case {case}: first frame saw wrong theme"
        );
        let expected_theme = if expected_dark {
            SystemTheme::Dark
        } else {
            SystemTheme::Light
        };
        assert_eq!(
            default_system_theme(),
            expected_theme,
            "case {case}: default_system_theme() disagreed with first frame"
        );
    }

    fn run_isolated_case(
        case: &str,
        scripts: &[(&str, &str)],
        extra_env: &[(&str, &str)],
    ) -> String {
        let dir = unique_temp_dir(case);
        let log_file = dir.join("calls.log");
        for (name, body) in scripts {
            write_script(&dir, name, body);
        }
        let mut cmd = Command::new(std::env::current_exe().expect("test binary"));
        cmd.arg("--exact")
            .arg(TEST_PATH)
            .arg("--nocapture")
            .env(CASE_ENV, case)
            .env(LOG_ENV, &log_file)
            .env("PATH", &dir)
            .env_remove("GTK_THEME")
            .env_remove("QT_STYLE_OVERRIDE")
            .env_remove("XDG_CURRENT_DESKTOP");
        for (key, value) in extra_env {
            cmd.env(key, value);
        }
        let output = cmd.output().expect("spawn isolated theme probe child");
        let calls = fs::read_to_string(&log_file).unwrap_or_default();
        drop(fs::remove_dir_all(&dir));
        assert!(
            output.status.success(),
            "case {case} failed ({}):\nstdout:\n{}\nstderr:\n{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        calls
    }

    fn verify_gnome_and_kde_cases() {
        // 1. GNOME dark from OptionsProbe: only one `gsettings list-recursively` call.
        let calls = run_isolated_case(
            "gnome-dark",
            &[(
                "gsettings",
                "echo \"gsettings $*\" >> \"$TEST_THEME_PROBE_LOG\"\n\
                 printf \"org.gnome.desktop.interface color-scheme 'prefer-dark'\\n\
                 org.gnome.desktop.interface gtk-theme 'Adwaita'\\n\"",
            )],
            &[],
        );
        assert_eq!(
            calls.lines().collect::<Vec<_>>(),
            vec!["gsettings list-recursively org.gnome.desktop.interface"],
            "GNOME dark must come from OptionsProbe without extra gsettings calls"
        );

        // 2. GNOME `color-scheme 'default'` beats dark `gtk-theme` regardless of line order.
        let calls = run_isolated_case(
            "gnome-light-wins-over-dark-gtk",
            &[(
                "gsettings",
                "echo \"gsettings $*\" >> \"$TEST_THEME_PROBE_LOG\"\n\
                 printf \"org.gnome.desktop.interface gtk-theme 'Adwaita-dark'\\n\
                 org.gnome.desktop.interface color-scheme 'default'\\n\"",
            )],
            &[],
        );
        assert_eq!(
            calls.lines().collect::<Vec<_>>(),
            vec!["gsettings list-recursively org.gnome.desktop.interface"]
        );

        // 3. Non-GNOME / KDE fallback: GNOME yields `None` (never guesses `Light`),
        // falls through to `kreadconfig6`, and skips redundant `gsettings get`.
        let calls = run_isolated_case(
            "kde-fallback-dark",
            &[
                (
                    "gsettings",
                    "echo \"gsettings $*\" >> \"$TEST_THEME_PROBE_LOG\"\n\
                     printf \"org.gnome.desktop.interface gtk-theme 'Adwaita'\\n\"",
                ),
                (
                    "kreadconfig6",
                    "echo \"kreadconfig6 $*\" >> \"$TEST_THEME_PROBE_LOG\"\n\
                     printf \"BreezeDark\\n\"",
                ),
            ],
            &[],
        );
        let gsettings_calls: Vec<_> = calls
            .lines()
            .filter(|line| line.starts_with("gsettings "))
            .collect();
        assert_eq!(
            gsettings_calls,
            vec!["gsettings list-recursively org.gnome.desktop.interface"],
            "must not re-run gsettings get after OptionsProbe returned None"
        );
        assert!(
            calls.lines().any(|line| line.starts_with("kreadconfig6 ")),
            "must fall through to KDE config when GNOME reports no theme; calls={calls:?}"
        );
    }

    fn verify_env_and_timeout_cases() {
        // 4. Neither GNOME nor KDE installed -> Light matching `default_system_theme()`.
        let calls = run_isolated_case("no-desktop-fallback-light", &[], &[]);
        assert!(
            calls.is_empty(),
            "no-desktop fallback should not invoke missing theme probes; calls={calls:?}"
        );

        // 5. Environment override (`GTK_THEME`) takes precedence over GNOME `gsettings`.
        let calls = run_isolated_case(
            "env-wins-over-gnome",
            &[(
                "gsettings",
                "printf \"org.gnome.desktop.interface color-scheme 'default'\\n\"",
            )],
            &[("GTK_THEME", "Adwaita:dark")],
        );
        assert!(
            calls.is_empty(),
            "GTK_THEME override should not depend on gsettings output; calls={calls:?}"
        );

        // 6. If `OptionsProbe` does not finish within the 200 ms timeout, Frame 0
        // does not guess `Light`: it falls through to `default_system_theme()`,
        // which queries the system synchronously and still renders `Dark`.
        let calls = run_isolated_case(
            "probe-timeout-falls-through-to-default",
            &[(
                "gsettings",
                "echo \"gsettings $*\" >> \"$TEST_THEME_PROBE_LOG\"\n\
                 if [ \"$1\" = \"list-recursively\" ]; then\n\
                   if [ -x /usr/bin/sleep ]; then /usr/bin/sleep 0.35; else /bin/sleep 0.35; fi\n\
                 fi\n\
                 printf \"'prefer-dark'\\n\"",
            )],
            &[],
        );
        assert!(
            calls
                .lines()
                .any(|line| line == "gsettings get org.gnome.desktop.interface color-scheme"),
            "on probe timeout, Frame 0 must fall through to default_system_theme(); calls={calls:?}"
        );
    }

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "subprocess test harness dispatches isolated theme case via test-private env marker"
    )]
    fn theme_at_first_frame_matches_gnome_and_non_gnome_fallback() {
        if let Ok(case) = std::env::var(CASE_ENV) {
            run_child_case(&case);
            return;
        }
        verify_gnome_and_kde_cases();
        verify_env_and_timeout_cases();
    }
}
