use super::*;

#[test]
fn a_settings_tool_answer_reads_as_a_switch() {
    assert!(flag_is_on("1"));
    assert!(flag_is_on("true"));
    assert!(flag_is_on(" 'on' "));
    assert!(!flag_is_on("0"));
    assert!(!flag_is_on("false"));
    assert!(!flag_is_on(""));
}

#[test]
fn a_settings_tool_answer_reads_as_a_number() {
    assert_eq!(number_in("1.25"), Some(1.25));
    assert_eq!(number_in("uint32 2"), Some(2.0));
    assert_eq!(number_in("'Adwaita'"), None);
    assert_eq!(number_in("0"), None);
}

#[test]
fn a_registry_line_reads_as_a_number() {
    let text = "\r\nHKEY_CURRENT_USER\\Control Panel\\Desktop\\WindowMetrics\r\n    MinAnimate    REG_SZ    0\r\n";
    assert_eq!(registry_value(text), Some(0.0));
    let flags = "HKEY_CURRENT_USER\\Control Panel\\Accessibility\\HighContrast\n    Flags    REG_DWORD    0x7f\n";
    assert_eq!(registry_value(flags), Some(127.0));
    assert_eq!(
        registry_value("ERROR: The system was unable to find the specified registry key or value."),
        None
    );
}

#[test]
fn the_environment_wins_over_the_system() {
    let options = AccessibilityOptions::default();
    let mut set = options;
    for (name, field) in SWITCH_VARS {
        let _ = name;
        *field(&mut set) = true;
    }
    assert!(set.reduce_motion && set.reduce_transparency && set.increase_contrast && set.bold_text);
}

#[test]
fn gnome_interface_output_reads_all_options_at_once() {
    let output = "\
org.gnome.desktop.interface color-scheme 'prefer-dark'\n\
org.gnome.desktop.interface enable-animations false\n\
org.gnome.desktop.interface gtk-theme 'HighContrastInverse'\n\
org.gnome.desktop.interface text-scaling-factor 1.5000000000000004\n\
org.gnome.desktop.wm.preferences theme 'Other'\n";
    let options = gnome_interface_options(output);
    assert!(
        (options.font_scale - 1.5).abs() < 1e-5,
        "expected font_scale ~1.5, got {}",
        options.font_scale
    );
    assert!(
        options.reduce_motion,
        "enable-animations false should turn reduce_motion on"
    );
    assert!(
        options.increase_contrast,
        "HighContrastInverse theme should turn increase_contrast on"
    );
    assert!(
        !options.reduce_transparency,
        "reduce_transparency should stay off by default"
    );
    assert!(!options.bold_text, "bold_text should stay off by default");

    let normal = "\
org.gnome.desktop.interface enable-animations true\n\
org.gnome.desktop.interface gtk-theme 'Nordic'\n\
org.gnome.desktop.interface text-scaling-factor 0\n";
    let fallback = gnome_interface_options(normal);
    assert_eq!(fallback, AccessibilityOptions::default());
}

#[test]
fn options_probe_hands_ready_options_before_frame_zero_once() {
    let expected = AccessibilityOptions {
        font_scale: 1.5,
        reduce_motion: true,
        ..AccessibilityOptions::default()
    };
    let woke = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let woke_clone = Arc::clone(&woke);
    let mut probe = OptionsProbe::start_with(
        move || expected,
        move || {
            woke_clone.store(true, std::sync::atomic::Ordering::SeqCst);
        },
    );

    assert_eq!(
        probe.take_before_first_frame(Duration::from_secs(1)),
        Some(expected)
    );
    assert_eq!(
        probe.take_before_first_frame(Duration::from_millis(1)),
        None
    );

    let mut shell = AppShell::new(
        cranpose_render_wgpu::WgpuRenderer::new(&[]),
        cranpose_core::location_key(file!(), line!(), column!()),
        || {},
    );
    assert!(
        !probe.apply(&mut shell),
        "already-taken startup probe must not re-apply on a later frame"
    );
}

#[test]
fn slow_options_probe_wakes_and_applies_after_timeout() {
    let expected = AccessibilityOptions {
        font_scale: 1.75,
        increase_contrast: true,
        ..AccessibilityOptions::default()
    };
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let probe_gate = Arc::clone(&gate);
    let woke = Arc::new((Mutex::new(false), Condvar::new()));
    let wake_done = Arc::clone(&woke);
    let mut probe = OptionsProbe::start_with(
        move || {
            let mut released = probe_gate.0.lock().unwrap();
            while !*released {
                released = probe_gate.1.wait(released).unwrap();
            }
            drop(released);
            expected
        },
        move || {
            let mut done = wake_done.0.lock().unwrap();
            *done = true;
            drop(done);
            wake_done.1.notify_all();
        },
    );

    assert_eq!(
        probe.take_before_first_frame(Duration::from_millis(1)),
        None
    );

    {
        let mut released = gate.0.lock().unwrap();
        *released = true;
        drop(released);
        gate.1.notify_all();
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    {
        let mut done = woke.0.lock().unwrap();
        while !*done {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "probe did not wake after finishing");
            let (next, _) = woke.1.wait_timeout(done, remaining).unwrap();
            done = next;
        }
        drop(done);
    }

    let previous = cranpose_services::platform_accessibility_options();
    cranpose_services::set_platform_accessibility_options(AccessibilityOptions::default());
    let mut shell = AppShell::new(
        cranpose_render_wgpu::WgpuRenderer::new(&[]),
        cranpose_core::location_key(file!(), line!(), column!()),
        || {},
    );
    assert!(
        probe.apply(&mut shell),
        "timed-out startup probe must apply once its background read finishes"
    );
    let scale = shell.app_context().enter(cranpose_ui::current_font_scale);
    assert!(
        (scale - 1.75).abs() < 1e-5,
        "expected font_scale ~1.75 after late probe apply, got {scale}"
    );
    assert!(
        !probe.apply(&mut shell),
        "applied probe must not re-apply on later frames"
    );
    cranpose_services::set_platform_accessibility_options(previous);
}
