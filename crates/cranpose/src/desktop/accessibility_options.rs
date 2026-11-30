// The display options a desktop reports: what macOS keeps under
// Accessibility, Display; what GNOME keeps in its interface settings; what
// Windows keeps in the registry. Started while the window and GPU open so
// the first composition already lays out at the host's font scale instead of
// rebuilding after it; any slower answer still wakes the loop and applies on
// the next frame. An environment variable sets any of them for a test or a
// desktop with none of the three.

use std::{
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

use cranpose_app_shell::{AppShell, DisplayScale};
use cranpose_render_common::Renderer;
use cranpose_services::AccessibilityOptions;
use winit::event_loop::EventLoopProxy;

use crate::app_launcher::AppSettings;

const INITIAL_PROBE_WAIT: Duration = Duration::from_millis(100);

#[derive(Clone, Copy)]
pub(crate) enum ProbeSource {
    System,
    EnvironmentOnly,
}

// The environment variables a person or a test sets: `1`, `true` or `on`
// turns a switch on, and `CRANPOSE_FONT_SCALE` takes a number.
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

struct ProbeState {
    options: Option<AccessibilityOptions>,
    finished: bool,
    taken: bool,
}

// Reads the system's options on a thread and hands them to the shell once,
// calling `ready` if the shell did not already take them before frame 0.
// A run a robot drives reads only the environment, so a screenshot test
// does not follow the host's text scale or animation switch.
pub(crate) struct OptionsProbe {
    state: Arc<(Mutex<ProbeState>, Condvar)>,
    applied: bool,
}

impl OptionsProbe {
    pub(crate) fn for_launch(
        #[cfg_attr(not(feature = "robot"), allow(unused_variables))] settings: &AppSettings,
        proxy: &EventLoopProxy,
    ) -> Self {
        #[cfg(feature = "robot")]
        let source = if settings.test_driver.is_some() {
            ProbeSource::EnvironmentOnly
        } else {
            ProbeSource::System
        };
        #[cfg(not(feature = "robot"))]
        let source = ProbeSource::System;
        let wake = proxy.clone();
        Self::start(source, move || wake.wake_up())
    }

    pub(crate) fn take_for_window(
        slot: &mut Option<Self>,
        source: ProbeSource,
        proxy: &EventLoopProxy,
        density: f32,
    ) -> (Self, DisplayScale) {
        let mut probe = slot.take().unwrap_or_else(|| {
            let wake = proxy.clone();
            Self::start(source, move || wake.wake_up())
        });
        let scale = probe.initial_display_scale(density);
        (probe, scale)
    }

    pub(crate) fn start(source: ProbeSource, ready: impl FnOnce() + Send + 'static) -> Self {
        if matches!(source, ProbeSource::EnvironmentOnly) {
            let options = with_environment(AccessibilityOptions::default());
            return Self::resolved(options);
        }
        Self::start_with(move || with_environment(system_options()), ready)
    }

    fn resolved(options: AccessibilityOptions) -> Self {
        let state = Arc::new((
            Mutex::new(ProbeState {
                options: Some(options),
                finished: true,
                taken: false,
            }),
            Condvar::new(),
        ));
        Self {
            state,
            applied: false,
        }
    }

    fn start_with(
        probe: impl FnOnce() -> AccessibilityOptions + Send + 'static,
        ready: impl FnOnce() + Send + 'static,
    ) -> Self {
        let state = Arc::new((
            Mutex::new(ProbeState {
                options: None,
                finished: false,
                taken: false,
            }),
            Condvar::new(),
        ));
        let filled = Arc::clone(&state);
        if std::thread::Builder::new()
            .name("cranpose-accessibility-options".to_string())
            .spawn(move || {
                let options = probe();
                let should_wake = if let Ok(mut guard) = filled.0.lock() {
                    guard.options = Some(options);
                    guard.finished = true;
                    filled.1.notify_all();
                    !guard.taken
                } else {
                    false
                };
                if should_wake {
                    ready();
                }
            })
            .is_err()
            && let Ok(mut guard) = state.0.lock()
        {
            guard.finished = true;
            state.1.notify_all();
        }
        Self {
            state,
            applied: false,
        }
    }

    // Waits up to `wait` for the startup probe and takes its options before
    // frame 0 composes. Returns `None` if the probe has not finished in time,
    // leaving `apply` to install them once they arrive.
    pub(crate) fn take_before_first_frame(
        &mut self,
        wait: Duration,
    ) -> Option<AccessibilityOptions> {
        if self.applied {
            return None;
        }
        let deadline = Instant::now() + wait;
        let Ok(mut guard) = self.state.0.lock() else {
            return None;
        };
        while !guard.finished {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            if remaining.is_zero() {
                break;
            }
            let Ok((next, timeout)) = self.state.1.wait_timeout(guard, remaining) else {
                return None;
            };
            guard = next;
            if timeout.timed_out() {
                break;
            }
        }
        let options = guard.options.take()?;
        guard.taken = true;
        drop(guard);
        self.applied = true;
        Some(options)
    }

    // Waits briefly for the startup probe, installs any ready options before
    // frame 0 composes, and returns the display scale for that composition.
    pub(crate) fn initial_display_scale(&mut self, density: f32) -> DisplayScale {
        let Some(options) = self.take_before_first_frame(INITIAL_PROBE_WAIT) else {
            return DisplayScale::density(density);
        };
        cranpose_services::set_platform_accessibility_options(options);
        DisplayScale::linear(density, options.font_scale)
    }

    // Installs the options once they are in, with the font scale and a root
    // render when they differ from the defaults. Returns whether they did.
    pub(crate) fn apply<R>(&mut self, shell: &mut AppShell<R>) -> bool
    where
        R: Renderer,
        R::Error: std::fmt::Debug,
    {
        if self.applied {
            return false;
        }
        let Some(options) = self.state.0.lock().ok().and_then(|mut guard| {
            let options = guard.options.take()?;
            guard.taken = true;
            Some(options)
        }) else {
            return false;
        };
        self.applied = true;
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

// Whether a setting's text says on: `1`, `true`, `on` or `yes`, in any case,
// with the quotes a shell prints around it.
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

// A number a settings tool printed, or nothing when it printed no number.
#[cfg_attr(
    not(any(test, target_os = "linux")),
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

// Parses `gsettings list-recursively org.gnome.desktop.interface` so Linux
// reads all interface options in a single subprocess instead of three.
#[cfg_attr(
    not(any(test, target_os = "linux")),
    allow(
        dead_code,
        reason = "only Linux reads its settings from gsettings output"
    )
)]
pub(crate) fn gnome_interface_options(output: &str) -> AccessibilityOptions {
    let mut options = AccessibilityOptions::default();
    for line in output.lines() {
        let Some(rest) = line
            .trim()
            .strip_prefix("org.gnome.desktop.interface")
            .map(str::trim_start)
        else {
            continue;
        };
        let Some((key, value)) = rest.split_once(char::is_whitespace) else {
            continue;
        };
        let value = value.trim();
        match key {
            "text-scaling-factor" => {
                if let Some(scale) = number_in(value) {
                    options.font_scale = scale;
                }
            }
            "enable-animations" => {
                options.reduce_motion = !flag_is_on(value);
            }
            "gtk-theme" => {
                options.increase_contrast = value.to_ascii_lowercase().contains("highcontrast");
            }
            _ => {}
        }
    }
    options
}

// The text a settings tool prints, or nothing when the tool is absent or
// the key unset.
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

#[cfg(target_os = "linux")]
fn system_options() -> AccessibilityOptions {
    output_of(
        "gsettings",
        &["list-recursively", "org.gnome.desktop.interface"],
    )
    .map_or_else(AccessibilityOptions::default, |text| {
        gnome_interface_options(&text)
    })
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

// The number in a `reg query` line such as
// `    MinAnimate    REG_SZ    0` or `    Flags    REG_DWORD    0x7e`.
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
