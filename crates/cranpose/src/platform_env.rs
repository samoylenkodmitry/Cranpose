use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, mutableStateOf, remember};
use cranpose_services::{SystemTheme, set_platform_system_theme};
use cranpose_ui::{
    Configuration, EdgeInsets, UiModeType, composable, local_configuration, local_ime_insets,
    local_safe_area_insets,
};

const TV_OVERSCAN_SIDE: f32 = 48.0;
const TV_OVERSCAN_EDGE: f32 = 27.0;

#[cfg(feature = "localization")]
#[path = "platform_languages.rs"]
mod languages;

#[derive(Default)]
pub(crate) struct PlatformEnvironment {
    #[cfg(feature = "localization")]
    languages: Rc<languages::SystemLanguagesState>,
    #[cfg(feature = "webview")]
    pub(crate) native_views: crate::native_view::NativeViewHost,
    safe_area: Cell<EdgeInsets>,
    ime_insets: Cell<EdgeInsets>,
    // The insets as content reads them, once the root composed.
    inset_states: Cell<Option<InsetStates>>,
    configuration: Cell<Configuration>,
}

// The insets as states their readers subscribe to: a change composes the
// readers again, not the root.
#[derive(Clone, Copy)]
struct InsetStates {
    safe_area: MutableState<EdgeInsets>,
    ime: MutableState<EdgeInsets>,
}

impl InsetStates {
    fn publish(self, safe_area: EdgeInsets, ime: EdgeInsets) {
        for (state, insets) in [(self.safe_area, safe_area), (self.ime, ime)] {
            if state.get_non_reactive() != insets {
                state.set(insets);
            }
        }
    }
}

impl PlatformEnvironment {
    pub(crate) fn new() -> Rc<Self> {
        Rc::new(Self::default())
    }

    #[cfg(all(feature = "localization", feature = "android", target_os = "android"))]
    pub(crate) fn refresh_languages(&self) -> bool {
        self.languages.refresh()
    }

    // The window's edges the system draws on. A TV keeps content inside the
    // overscan margins the Android TV design guide names, 48 dp at the sides
    // and 27 dp at the top and bottom, as tvOS reports in its safe area.
    pub(crate) fn safe_area(&self) -> EdgeInsets {
        let insets = self.safe_area.get();
        if self.configuration.get().ui_mode_type != UiModeType::Television {
            return insets;
        }
        EdgeInsets {
            left: insets.left.max(TV_OVERSCAN_SIDE),
            top: insets.top.max(TV_OVERSCAN_EDGE),
            right: insets.right.max(TV_OVERSCAN_SIDE),
            bottom: insets.bottom.max(TV_OVERSCAN_EDGE),
        }
    }

    #[cfg_attr(
        not(any(
            target_os = "android",
            target_os = "ios",
            feature = "framebuffer",
            test
        )),
        expect(
            dead_code,
            reason = "only Android, iOS and the framebuffer backend report a safe area"
        )
    )]
    // The content that reads the insets composes again, not the root.
    pub(crate) fn set_safe_area(&self, insets: EdgeInsets) {
        self.safe_area.set(insets);
        self.publish_insets();
    }

    #[cfg_attr(
        not(any(target_os = "android", target_os = "ios")),
        expect(dead_code, reason = "only Android and iOS report keyboard insets")
    )]
    // The content that reads the insets composes again, not the root.
    pub(crate) fn set_ime_insets(&self, insets: EdgeInsets) {
        self.ime_insets.set(insets);
        self.publish_insets();
    }

    fn publish_insets(&self) {
        if let Some(states) = self.inset_states.get() {
            states.publish(self.safe_area(), self.ime_insets.get());
        }
    }

    #[cfg_attr(
        not(target_os = "android"),
        expect(dead_code, reason = "only Android acts on the device kind")
    )]
    pub(crate) fn configuration(&self) -> Configuration {
        self.configuration.get()
    }

    #[cfg_attr(
        not(any(target_os = "android", feature = "watchos", test)),
        expect(dead_code, reason = "only Android and watchOS report a device kind")
    )]
    pub(crate) fn set_configuration(&self, configuration: Configuration) -> bool {
        let changed = self.configuration.replace(configuration) != configuration;
        // A TV keeps content inside its overscan margins.
        self.publish_insets();
        changed
    }

    pub(crate) fn set_system_theme(&self, theme: SystemTheme) -> bool {
        // Compared with the theme already known: detecting one here would
        // run the detection a theme reported at launch exists to skip.
        let changed = cranpose_services::known_system_theme() != Some(theme);
        set_platform_system_theme(theme);
        changed
    }

    pub(crate) fn compose_root(&self, content: impl FnOnce()) {
        let theme = cranpose_services::default_system_theme();
        let launch_args = cranpose_services::launch_args();
        let states = remember(|| InsetStates {
            safe_area: mutableStateOf(self.safe_area()),
            ime: mutableStateOf(self.ime_insets.get()),
        })
        .with(|states| *states);
        self.inset_states.set(Some(states));
        cranpose_core::CompositionLocalProvider(
            [
                local_safe_area_insets().provides_computed(move |_| states.safe_area.get()),
                local_ime_insets().provides_computed(move |_| states.ime.get()),
                local_configuration().provides(self.configuration.get()),
                cranpose_services::local_system_theme().provides(theme),
                cranpose_services::local_launch_args().provides(launch_args),
            ],
            || {
                RootBackHandler();
                #[cfg(any(
                    target_os = "android",
                    target_os = "ios",
                    all(test, not(feature = "framebuffer"))
                ))]
                HeadroomFromPressure();
                let content = || {
                    #[cfg(feature = "webview")]
                    self.native_views.provide(content);
                    #[cfg(not(feature = "webview"))]
                    content();
                };
                #[cfg(feature = "localization")]
                languages::ProvideSystemLanguages(Rc::clone(&self.languages), content);
                #[cfg(not(feature = "localization"))]
                content();
            },
        );
    }
}

/// The way out of the dialog or the menu on top, in a scope of its own. It
/// reads the popup registry's revision; read from the root scope, every popup
/// that opened would recompose the whole app, which registers the popup again
/// and bumps the revision again, with no end.
#[composable]
fn RootBackHandler() {
    let modal_open = cranpose_ui::modal_depth() > 0;
    let popup_open = cranpose_ui::dismissable_popup_open();
    crate::PredictiveBackHandler(
        modal_open || popup_open,
        |step| {
            cranpose_ui::dispatch_modal_back_progress(match step {
                crate::BackGesture::Started(event) | crate::BackGesture::Progressed(event) => {
                    Some(event.progress)
                }
                crate::BackGesture::Cancelled => None,
            });
        },
        || {
            if !cranpose_ui::dispatch_modal_back() {
                cranpose_ui::dismiss_top_popup();
            }
        },
    );
}

#[cfg(any(
    target_os = "android",
    target_os = "ios",
    all(test, not(feature = "framebuffer"))
))]
fn is_tight_pressure(report: cranpose_services::MemoryPressure) -> bool {
    matches!(
        report,
        cranpose_services::MemoryPressure::Low | cranpose_services::MemoryPressure::Critical
    )
}

#[cfg(all(
    feature = "renderer-wgpu",
    any(
        all(feature = "android", target_os = "android"),
        all(feature = "ios", target_os = "ios")
    )
))]
pub(crate) struct PressureSignal {
    pending: std::sync::Arc<std::sync::atomic::AtomicBool>,
    _observer: cranpose_services::MemoryPressureObserver,
}

#[cfg(all(
    feature = "renderer-wgpu",
    any(
        all(feature = "android", target_os = "android"),
        all(feature = "ios", target_os = "ios")
    )
))]
impl PressureSignal {
    pub(crate) fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let pending = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&pending);
        let observer = cranpose_services::observe_memory_pressure(move |report| {
            if is_tight_pressure(report) {
                flag.store(true, std::sync::atomic::Ordering::Release);
                wake();
            }
        });
        Self {
            pending,
            _observer: observer,
        }
    }

    pub(crate) fn take(&self) -> bool {
        self.pending
            .swap(false, std::sync::atomic::Ordering::AcqRel)
    }

    #[cfg(target_os = "ios")]
    pub(crate) fn clear(&self) {
        self.pending
            .store(false, std::sync::atomic::Ordering::Release);
    }
}

#[cfg(all(
    feature = "renderer-wgpu",
    any(
        all(feature = "android", target_os = "android"),
        all(feature = "ios", target_os = "ios")
    )
))]
pub(crate) fn apply_memory_pressure(
    shell: &mut cranpose_app_shell::AppShell<cranpose_render_wgpu::WgpuRenderer>,
) {
    shell
        .app_context()
        .enter(|| cranpose_ui::set_memory_headroom(cranpose_ui::MemoryHeadroom::Tight));
    shell.trim_for_memory_pressure();
    shell.renderer().release_idle_memory(true);
}

// Turns platform memory pressure into the headroom lazy layouts and text caches
// read: tight after a low or critical warning until a minute passes cleanly. A
// host that measures its heap reports that headroom straight to its shell.
#[cfg(any(
    target_os = "android",
    target_os = "ios",
    all(test, not(feature = "framebuffer"))
))]
#[composable]
pub(crate) fn HeadroomFromPressure() {
    let reports = cranpose_services::rememberMemoryPressure();
    let tight_reports = cranpose_core::rememberMutableStateOf(|| 0u32);
    cranpose_core::CollectEvents(reports, (), move |report| {
        if is_tight_pressure(report) {
            cranpose_ui::set_memory_headroom(cranpose_ui::MemoryHeadroom::Tight);
            tight_reports.set(tight_reports.get().wrapping_add(1));
        }
    });
    let reported = tight_reports.value();
    cranpose_core::LaunchedEffect(reported, async move |_| {
        if reported > 0 {
            cranpose_core::delay(TIGHT_AFTER_PRESSURE).await;
            cranpose_ui::set_memory_headroom(cranpose_ui::MemoryHeadroom::Ample);
        }
    });
}

// How long a low or critical memory warning keeps headroom tight.
#[cfg(any(
    target_os = "android",
    target_os = "ios",
    all(test, not(feature = "framebuffer"))
))]
const TIGHT_AFTER_PRESSURE: std::time::Duration = std::time::Duration::from_secs(60);

#[cfg(test)]
#[path = "tests/platform_env_tests.rs"]
pub(crate) mod tests;
