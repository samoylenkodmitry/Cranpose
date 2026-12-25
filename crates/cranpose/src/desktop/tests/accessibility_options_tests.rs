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
fn gnome_interface_listing_reads_options_and_theme_in_one_pass() {
    let listing = "\
org.gnome.desktop.interface color-scheme 'prefer-dark'
org.gnome.desktop.interface enable-animations false
org.gnome.desktop.interface gtk-theme 'HighContrastInverse'
org.gnome.desktop.interface text-scaling-factor 1.5000000000000004
org.gnome.desktop.interface.extra text-scaling-factor 2.0
";
    let outcome = gnome_interface_probe(listing);
    assert!((outcome.options.font_scale - 1.5).abs() < 1e-6);
    assert!(outcome.options.reduce_motion);
    assert!(outcome.options.increase_contrast);
    assert!(!outcome.options.reduce_transparency);
    assert!(!outcome.options.bold_text);
    assert_eq!(outcome.theme, Some(SystemTheme::Dark));

    // `color-scheme` wins over `gtk-theme` regardless of line order.
    let color_first = "\
org.gnome.desktop.interface color-scheme 'default'
org.gnome.desktop.interface gtk-theme 'Adwaita-dark'
";
    let gtk_first = "\
org.gnome.desktop.interface gtk-theme 'Adwaita-dark'
org.gnome.desktop.interface color-scheme 'default'
";
    assert_eq!(
        gnome_interface_probe(color_first).theme,
        Some(SystemTheme::Light)
    );
    assert_eq!(
        gnome_interface_probe(gtk_first).theme,
        Some(SystemTheme::Light)
    );

    // `gtk-theme` supplies dark when `color-scheme` is absent or unknown.
    let gtk_only = "org.gnome.desktop.interface gtk-theme 'Adwaita-dark'\n";
    assert_eq!(
        gnome_interface_probe(gtk_only).theme,
        Some(SystemTheme::Dark)
    );

    // Never guesses `Light` when neither key names a theme.
    let defaults = gnome_interface_probe("org.gnome.desktop.interface gtk-theme 'Adwaita'\n");
    assert_eq!(defaults.options, AccessibilityOptions::default());
    assert_eq!(defaults.theme, None);
}

#[test]
fn probe_without_system_read_is_immediately_ready_once() {
    let mut probe = OptionsProbe::start(OptionsSource::EnvironmentOnly, || {});
    let waited = probe
        .wait_ready(Duration::from_millis(50))
        .expect("environment-only probe is immediately ready");
    assert_eq!(waited.theme, None);
    assert!(probe.take_ready().is_some());
    assert!(probe.take_ready().is_none());
}

#[test]
fn take_or_start_discards_probe_from_different_source() {
    let mut slot = Some(OptionsProbe::start(OptionsSource::System, || {}));
    let mut probe = OptionsProbe::take_or_start(&mut slot, OptionsSource::EnvironmentOnly, || {});
    assert_eq!(probe.source(), OptionsSource::EnvironmentOnly);
    assert!(slot.is_none());
    assert!(probe.take_ready().is_some());
}
