//! The display options a desktop reports: what macOS keeps under
//! Accessibility, Display; what GNOME keeps in its interface settings; what
//! Windows keeps in the registry. Read once on a thread at start, so the
//! window does not wait on a process, and applied on the next frame. An
//! environment variable sets any of them for a test or a desktop with none
//! of the three.

use std::{
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

use cranpose_app_shell::AppShell;
use cranpose_render_common::Renderer;
use cranpose_services::{AccessibilityOptions, SystemTheme};

/// The environment variables a person or a test sets: `1`, `true` or `on`
/// turns a switch on, and `CRANPOSE_FONT_SCALE` takes a number.
const FONT_SCALE_VAR: &str = "CRANPOSE_FONT_SCALE";
type SwitchField = fn(&mut AccessibilityOptions) -> &mut bool;
const SWITCH_VARS: [(&str, SwitchField); 4] = [
    ("CRANPOSE_REDUCE_MOTION", |options| {
        &mut options.reduce_motion
    }),
    ("CRANPOSE_REDUCE_TRANSPARENCY", |options| {
        &mut options.reduce_transparency
    }),
    ("CRANPOSE_INCREASE_CONTRAST", |options| {
        &mut options.increase_contrast
    }),
    ("CRANPOSE_BOLD_TEXT", |options| &mut options.bold_text),
];

// Whether the probe reads the host desktop's settings or only environment
// overrides (used by robot-driven screenshot tests).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OptionsSource {
    System,
    // The window's scale holds the desktop's text scale.
    #[cfg_attr(
        not(all(target_os = "linux", feature = "desktop-x11")),
        allow(dead_code, reason = "only an X11 window's scale holds the text scale")
    )]
    SystemWithoutTextScale,
    EnvironmentOnly,
}

// What the background probe read from the desktop: display accessibility
// options and, on Linux GNOME, the theme parsed from the same `gsettings` pass.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ProbeOutcome {
    pub(crate) options: AccessibilityOptions,
    #[cfg_attr(
        not(target_os = "linux"),
        allow(dead_code, reason = "only Linux reads GNOME theme from OptionsProbe")
    )]
    pub(crate) theme: Option<SystemTheme>,
}

/// Reads the system's options on a thread and hands them to the shell once,
/// calling `ready` so the event loop wakes to apply them.
/// A run a robot drives reads only the environment, so a screenshot test
/// does not follow the host's text scale or animation switch.
pub(crate) struct OptionsProbe {
    source: OptionsSource,
    slot: Arc<(Mutex<Option<ProbeOutcome>>, Condvar)>,
    applied: bool,
}

impl OptionsProbe {
    pub(crate) fn start(source: OptionsSource, ready: impl FnOnce() + Send + 'static) -> Self {
        if source == OptionsSource::EnvironmentOnly {
            let outcome = ProbeOutcome {
                options: with_environment(AccessibilityOptions::default()),
                theme: None,
            };
            return Self {
                source,
                slot: Arc::new((Mutex::new(Some(outcome)), Condvar::new())),
                applied: false,
            };
        }
        let slot = Arc::new((Mutex::new(None), Condvar::new()));
        let filled = Arc::clone(&slot);
        let spawned = std::thread::Builder::new()
            .name("cranpose-accessibility-options".to_string())
            .spawn(move || {
                let mut outcome = system_probe();
                if source == OptionsSource::SystemWithoutTextScale {
                    outcome.options.font_scale = AccessibilityOptions::default().font_scale;
                }
                outcome.options = with_environment(outcome.options);
                let (lock, ready_cv) = &*filled;
                if let Ok(mut guard) = lock.lock() {
                    *guard = Some(outcome);
                }
                ready_cv.notify_all();
                ready();
            });
        if spawned.is_err() {
            let outcome = ProbeOutcome {
                options: with_environment(AccessibilityOptions::default()),
                theme: None,
            };
            let (lock, ready_cv) = &*slot;
            if let Ok(mut guard) = lock.lock() {
                *guard = Some(outcome);
            }
            ready_cv.notify_all();
        }
        Self {
            source,
            slot,
            applied: false,
        }
    }

    pub(crate) fn source(&self) -> OptionsSource {
        self.source
    }

    pub(crate) fn take_or_start(
        slot: &mut Option<Self>,
        source: OptionsSource,
        ready: impl FnOnce() + Send + 'static,
    ) -> Self {
        slot.take()
            .filter(|probe| probe.source() == source)
            .unwrap_or_else(|| Self::start(source, ready))
    }

    // Waits up to `timeout` for the background probe to finish without
    // consuming the options slot, returning immediately when already ready.
    #[cfg_attr(
        not(target_os = "linux"),
        allow(dead_code, reason = "only Linux waits on OptionsProbe for GNOME theme")
    )]
    pub(crate) fn wait_ready(&mut self, timeout: Duration) -> Option<ProbeOutcome> {
        let (lock, ready_cv) = &*self.slot;
        let mut guard = lock.lock().ok()?;
        if let Some(outcome) = *guard {
            return Some(outcome);
        }
        if timeout.is_zero() {
            return None;
        }
        let deadline = Instant::now() + timeout;
        while guard.is_none() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let Ok((next, wait)) = ready_cv.wait_timeout(guard, remaining) else {
                return None;
            };
            guard = next;
            if wait.timed_out() {
                break;
            }
        }
        *guard
    }

    // Takes the options without blocking when the probe finished before the
    // first composition, installs them on the platform, and returns the
    // initial display scale for the shell.
    pub(crate) fn initial_display_scale(
        &mut self,
        density: f32,
    ) -> cranpose_app_shell::DisplayScale {
        let font_scale = match self.take_ready() {
            Some(options) => {
                cranpose_services::set_platform_accessibility_options(options);
                options.font_scale
            }
            None => 1.0,
        };
        cranpose_app_shell::DisplayScale::linear(density, font_scale)
    }

    // Takes the options without blocking when the probe finished before the
    // first composition, so the initial layout uses the host's font scale.
    pub(crate) fn take_ready(&mut self) -> Option<AccessibilityOptions> {
        if self.applied {
            return None;
        }
        let (lock, _) = &*self.slot;
        let outcome = lock.lock().ok().and_then(|mut slot| slot.take())?;
        self.applied = true;
        Some(outcome.options)
    }

    /// Installs the options once they are in, with the font scale and a root
    /// render when they differ from the defaults. Returns whether they did.
    pub(crate) fn apply<R>(&mut self, shell: &mut AppShell<R>) -> bool
    where
        R: Renderer,
        R::Error: std::fmt::Debug,
    {
        let Some(options) = self.take_ready() else {
            return false;
        };
        let changed = crate::accessibility::apply_accessibility_options(shell, options);
        if changed {
            shell.set_font_scale(options.font_scale);
        }
        changed
    }
}

fn with_environment(mut options: AccessibilityOptions) -> AccessibilityOptions {
    if let Some(scale) = std::env::var(FONT_SCALE_VAR)
        .ok()
        .and_then(|value| value.trim().parse::<f32>().ok())
    {
        options.font_scale = scale;
    }
    for (name, field) in SWITCH_VARS {
        if let Ok(value) = std::env::var(name) {
            *field(&mut options) = flag_is_on(&value);
        }
    }
    options
}

/// Whether a setting's text says on: `1`, `true`, `on` or `yes`, in any case,
/// with the quotes a shell prints around it.
pub(crate) fn flag_is_on(value: &str) -> bool {
    matches!(
        value
            .trim()
            .trim_matches('\'')
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "1" | "true" | "on" | "yes"
    )
}

/// A number a settings tool printed, or nothing when it printed no number.
#[cfg_attr(
    not(target_os = "linux"),
    allow(
        dead_code,
        reason = "only Linux reads its settings from a tool's output"
    )
)]
pub(crate) fn number_in(value: &str) -> Option<f32> {
    value
        .split_whitespace()
        .last()
        .and_then(|word| word.trim_matches('\'').parse::<f32>().ok())
        .filter(|number| number.is_finite() && *number > 0.0)
}

/// The text a settings tool prints, or nothing when the tool is absent or
/// the key unset.
fn output_of(program: &str, args: &[&str]) -> Option<String> {
    let output = cranpose_services::windowless_command(program)
        .args(args)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[cfg(target_os = "macos")]
fn system_options() -> AccessibilityOptions {
    let switch = |key: &str| {
        output_of("defaults", &["read", "com.apple.universalaccess", key])
            .is_some_and(|value| flag_is_on(&value))
    };
    AccessibilityOptions {
        reduce_motion: switch("reduceMotion"),
        reduce_transparency: switch("reduceTransparency"),
        increase_contrast: switch("increaseContrast"),
        ..AccessibilityOptions::default()
    }
}

#[cfg_attr(
    not(target_os = "linux"),
    allow(
        dead_code,
        reason = "only Linux reads GNOME interface settings from gsettings"
    )
)]
pub(crate) fn gnome_interface_probe(text: &str) -> ProbeOutcome {
    let mut options = AccessibilityOptions::default();
    let mut color_scheme = None;
    let mut gtk_theme = None;
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("org.gnome.desktop.interface ") else {
            continue;
        };
        let Some((key, value)) = rest.split_once(' ') else {
            continue;
        };
        match key {
            "text-scaling-factor" => {
                if let Some(scale) = number_in(value) {
                    options.font_scale = scale;
                }
            }
            "enable-animations" => {
                options.reduce_motion = !flag_is_on(value);
            }
            "color-scheme" => {
                color_scheme = cranpose_services::theme::theme_from_text(value);
            }
            "gtk-theme" => {
                options.increase_contrast = value.to_ascii_lowercase().contains("highcontrast");
                gtk_theme = cranpose_services::theme::theme_from_text(value);
            }
            _ => {}
        }
    }
    ProbeOutcome {
        options,
        theme: color_scheme.or(gtk_theme),
    }
}

#[cfg(target_os = "linux")]
fn system_probe() -> ProbeOutcome {
    output_of(
        "gsettings",
        &["list-recursively", "org.gnome.desktop.interface"],
    )
    .map_or_else(ProbeOutcome::default, |text| gnome_interface_probe(&text))
}

#[cfg(not(target_os = "linux"))]
fn system_probe() -> ProbeOutcome {
    ProbeOutcome {
        options: system_options(),
        theme: None,
    }
}

#[cfg(target_os = "windows")]
fn system_options() -> AccessibilityOptions {
    let value = |key: &str, name: &str| {
        output_of("reg", &["query", key, "/v", name]).and_then(|text| registry_value(&text))
    };
    AccessibilityOptions {
        font_scale: value(r"HKCU\Software\Microsoft\Accessibility", "TextScaleFactor")
            .map_or(1.0, |percent| percent / 100.0),
        reduce_motion: value(r"HKCU\Control Panel\Desktop\WindowMetrics", "MinAnimate")
            .is_some_and(|minimize| minimize == 0.0),
        reduce_transparency: value(
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            "EnableTransparency",
        )
        .is_some_and(|transparency| transparency == 0.0),
        increase_contrast: value(r"HKCU\Control Panel\Accessibility\HighContrast", "Flags")
            .is_some_and(|flags| (flags as u32) & 1 != 0),
        ..AccessibilityOptions::default()
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn system_options() -> AccessibilityOptions {
    AccessibilityOptions::default()
}

/// The number in a `reg query` line such as
/// `    MinAnimate    REG_SZ    0` or `    Flags    REG_DWORD    0x7e`.
#[cfg_attr(
    not(target_os = "windows"),
    allow(
        dead_code,
        reason = "only Windows reads its settings from the registry"
    )
)]
pub(crate) fn registry_value(text: &str) -> Option<f32> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace().rev();
            let value = words.next()?;
            let kind = words.next()?;
            kind.starts_with("REG_").then_some(value)
        })
        .find_map(|value| match value.strip_prefix("0x") {
            Some(hex) => u32::from_str_radix(hex, 16)
                .ok()
                .map(|number| number as f32),
            None => value.parse::<f32>().ok(),
        })
}

#[cfg(test)]
#[path = "tests/accessibility_options_tests.rs"]
mod tests;
