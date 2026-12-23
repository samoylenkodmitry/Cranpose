use cranpose_app_shell::AppShell;

// The shell of the window this platform gives the app.
#[cfg(cranpose_web_runtime)]
pub(crate) type PlatformShell = AppShell<crate::web::renderer::WebRenderer>;
#[cfg(not(cranpose_web_runtime))]
pub(crate) type PlatformShell = AppShell<cranpose_render_wgpu::WgpuRenderer>;
