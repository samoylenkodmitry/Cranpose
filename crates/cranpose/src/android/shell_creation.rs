use std::{cell::RefCell, num::NonZeroU32, rc::Rc, sync::Arc, time::Duration};

use cranpose_app_shell::{AppShell, DisplayScale, default_root_key};
use cranpose_render_wgpu::{FreshFillLimit, WgpuRenderer};

use super::event_loop::{GpuResources, ShellInputs, android_platform_env};

// Allows a full screen of cached or warmed offscreen shader layers to batch
// into a single atlas pass on Android GPUs without frame-by-frame popping,
// while `FillBudget::compile_deferral` caps cold uncompiled shader builds at
// 4 per span so heavy ray-marched compiles never stall the Vulkan driver or
// trip Adreno's KGSL watchdog.
pub(super) const ANDROID_FRESH_FILL_LIMIT: Option<FreshFillLimit> = Some(FreshFillLimit {
    fills: NonZeroU32::new(128).unwrap(),
    span: Duration::from_millis(200),
    idle_bytes: 48 * 1024 * 1024,
});

pub(super) fn create<F: FnMut() + 'static>(
    renderer: WgpuRenderer,
    inputs: &ShellInputs<'_, F>,
    width: u32,
    height: u32,
    density: f32,
) -> AppShell<WgpuRenderer> {
    let content_clone = Rc::clone(inputs.content);
    let gpu = Rc::clone(inputs.gpu);
    let mut content = crate::gpu_context::provide_optional_gpu_context(
        move || gpu.borrow().clone(),
        move || content_clone.borrow_mut()(),
    );
    let density = density.max(f32::EPSILON);
    let platform_env = android_platform_env();
    // The frame loop runs idle prefetch passes while it waits for a frame
    // (`prefetch_while_waiting`): a lazy list leaves them the items
    // beyond its viewport that its scroll does not soon reach.
    cranpose_ui::set_idle_prefetch_passes(true);
    let initial_font_scale = super::font_scale::font_scale_curve();
    cranpose_services::set_platform_accessibility_options(super::accessibility::system_options());
    let mut shell = crate::android_host_window::with_android_host_window_registry(
        inputs.host_window_registry,
        || {
            AppShell::new_with_display_scale(
                renderer,
                default_root_key(),
                move || {
                    platform_env.compose_root(&mut content);
                },
                (width, height),
                (width as f32 / density, height as f32 / density),
                DisplayScale::with_curve(density, initial_font_scale),
            )
        },
    );
    shell.set_semantics_enabled(true);
    shell
        .renderer()
        .set_fresh_fill_limit(ANDROID_FRESH_FILL_LIMIT);
    crate::accessibility::install_inspector(&mut shell, inputs.settings.developer_inspector);
    shell.set_safe_area(android_platform_env().safe_area());
    let tv =
        android_platform_env().configuration().ui_mode_type == cranpose_ui::UiModeType::Television;
    shell.set_dpad_navigation(tv);
    shell
}

// Gives the composition the device in use, so a replaced device reaches it, and has a shell that
// exists draw its content again with it.
pub(super) fn share_gpu_context(
    shared: &RefCell<Option<crate::GpuContext>>,
    instance: &wgpu::Instance,
    resources: &GpuResources,
    shell: Option<&mut AppShell<WgpuRenderer>>,
) {
    let gpu = crate::GpuContext {
        instance: instance.clone(),
        adapter: (*resources.adapter).clone(),
        device: Arc::clone(&resources.device),
        queue: Arc::clone(&resources.queue),
    };
    if shared.borrow().as_ref() == Some(&gpu) {
        return;
    }
    *shared.borrow_mut() = Some(gpu);
    if let Some(shell) = shell {
        shell.request_root_render();
    }
}
