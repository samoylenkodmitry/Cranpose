#[cfg(any(
    all(feature = "android", target_os = "android", feature = "renderer-wgpu"),
    all(
        feature = "web-shell",
        target_arch = "wasm32",
        any(feature = "renderer-wgpu", feature = "renderer-pixels")
    )
))]
use cranpose::{AppFonts, AppLauncher};

cranpose::app_capabilities!();

#[cfg(any(
    all(feature = "android", target_os = "android", feature = "renderer-wgpu"),
    all(
        feature = "web-shell",
        target_arch = "wasm32",
        any(feature = "renderer-wgpu", feature = "renderer-pixels")
    )
))]
fn create_app() -> AppLauncher<AppFonts> {
    let dev_controls = cranpose::launch_args().string("test_screen").is_none();
    AppLauncher::new()
        .with_capabilities(&CAPABILITIES)
        .with_title("Cranpose Demo")
        .with_size(800, 600)
        .with_web_fill_viewport(true)
        .with_fonts(desktop_demo::fonts::DEMO_FONTS)
        .with_fps_counter(dev_controls)
        .with_frame_pacing_controls(dev_controls)
}

cranpose::android_main! {
    launcher: create_app(),
    content: android_content,
}

#[cfg(all(feature = "android", target_os = "android", feature = "renderer-wgpu"))]
fn android_content() {
    match cranpose::launch_args().string("test_screen") {
        Some("surface_prefix") => {
            desktop_demo::test_screens::surface_prefix_repro::SurfacePrefixReproScreen();
        }
        Some("accessibility_navigation") => {
            desktop_demo::test_screens::accessibility_navigation::AccessibilityNavigationScreen();
        }
        _ => desktop_demo::app::combined_app(),
    }
}

#[cfg(all(feature = "web-shell", target_arch = "wasm32"))]
use wasm_bindgen::prelude::*;

#[cfg(all(feature = "web-shell", target_arch = "wasm32"))]
#[global_allocator]
static HEAP: cranpose::web::Heap = cranpose::web::Heap::new();

#[cfg(all(feature = "web-shell", target_arch = "wasm32"))]
#[wasm_bindgen(start)]
pub fn web_init() {
    wasm_logger::init(wasm_logger::Config::new(log::Level::Info));
    console_error_panic_hook::set_once();
    log::info!("Cranpose demo starting in browser");
}

#[cfg(all(feature = "web-shell", target_arch = "wasm32"))]
#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = cranposeXr, js_name = enter)]
    fn page_enter_xr();
}

// Called by the page's script: whether this browser can start an immersive WebXR session.
#[cfg(all(feature = "web-shell", target_arch = "wasm32"))]
#[wasm_bindgen]
pub fn xr_supported(supported: bool) {
    desktop_demo::app::xr::set_immersive_entry(supported.then_some(page_enter_xr as fn()));
}

// Called by the page's script when an immersive session starts or ends.
#[cfg(all(feature = "web-shell", target_arch = "wasm32"))]
#[wasm_bindgen]
pub fn xr_presenting(on: bool) {
    desktop_demo::app::xr::set_presenting(on);
}

// Called by the page's script before each XR frame with both eyes' poses and fields of view;
// see `desktop_demo::app::xr::set_views`.
#[cfg(all(feature = "web-shell", target_arch = "wasm32"))]
#[wasm_bindgen]
pub fn xr_views(data: &[f32]) {
    desktop_demo::app::xr::set_views(data);
}

/// Every page the demo can start on, as URL queries, for the browser robots.
#[cfg(all(feature = "web-shell", target_arch = "wasm32"))]
#[wasm_bindgen]
pub fn demo_startup_pages() -> Vec<String> {
    desktop_demo::app::startup_pages().collect()
}

#[cfg(all(feature = "web-shell", target_arch = "wasm32"))]
#[wasm_bindgen]
pub async fn run_app(
    initial_tab: Option<String>,
    initial_shader_section: Option<String>,
) -> Result<(), JsValue> {
    log::info!("Initializing Cranpose app");

    let accessibility_robot = initial_tab.as_deref() == Some("accessibility_robot");
    let webgl_msaa_case = initial_tab
        .as_deref()
        .and_then(desktop_demo::test_screens::webgl_msaa_parity::WebglMsaaCase::from_tab_name);
    let mut launcher = create_app();
    let startup = if accessibility_robot || webgl_msaa_case.is_some() {
        launcher = launcher
            .with_fps_counter(false)
            .with_frame_pacing_controls(false);
        None
    } else {
        let requested_tab = initial_tab
            .as_deref()
            .and_then(desktop_demo::app::DemoTab::from_startup_name);
        let requested_shader_section = initial_shader_section
            .as_deref()
            .and_then(desktop_demo::app::ShaderSection::from_startup_name);
        let startup = desktop_demo::app::StartupSelection::from_requested(
            requested_tab,
            requested_shader_section,
        );

        if let Some(requested) = initial_tab.as_deref() {
            match requested_tab {
                Some(tab) => {
                    log::info!(
                        "Applying startup tab override: requested='{}' resolved='{}'",
                        requested,
                        tab.label()
                    );
                }
                None => {
                    log::warn!(
                        "Ignoring unknown startup tab override '{requested}'; continuing with default tab"
                    );
                }
            }
        }
        if let Some(requested) = initial_shader_section.as_deref() {
            match requested_shader_section {
                Some(section) if startup.initial_shader_section == Some(section) => {
                    log::info!(
                        "Applying startup shader section override: requested='{}' resolved='{}'",
                        requested,
                        section.label()
                    );
                }
                Some(section) => {
                    log::warn!(
                        "Ignoring startup shader section override '{}' ('{}') because the active startup tab is '{}'",
                        requested,
                        section.label(),
                        startup
                            .initial_tab
                            .unwrap_or(desktop_demo::app::DemoTab::Counter)
                            .label()
                    );
                }
                None => {
                    log::warn!(
                        "Ignoring unknown startup shader section override '{requested}'; continuing with default shaders content"
                    );
                }
            }
        }
        Some(startup)
    };

    launcher
        .run_web("cranpose-canvas", move || {
            match (startup, webgl_msaa_case) {
                (Some(startup), _) => desktop_demo::app::combined_app_with_startup(startup),
                (None, Some(case)) => {
                    desktop_demo::test_screens::webgl_msaa_parity::WebglMsaaParityScreen(case);
                }
                (None, None) => {
                    desktop_demo::test_screens::accessibility_robot::AccessibilityRobotScreen();
                }
            }
        })
        .await
}
