use cranpose_app_shell::SurfaceMut;
use cranpose_render_common::Renderer;
use cranpose_render_wgpu::WgpuRenderer;

pub(crate) enum SurfaceFrame {
    Ready(wgpu::SurfaceTexture),
    Reconfigure,
    Skip,
}

/// The wgpu instance a native window's GPU is opened through.
#[cfg(any(feature = "desktop-shell", all(feature = "ios", target_os = "ios")))]
pub(crate) fn new_instance() -> wgpu::Instance {
    let mut instance_descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    instance_descriptor.backends = wgpu::Backends::all();
    // Windows stretches the last frame of a swapchain made from the window
    // itself to the window's new size until the next one arrives, so a window
    // being resized wobbles. A DirectComposition swapchain is shown at its own
    // size. `WGPU_DX12_PRESENTATION_SYSTEM=Hwnd` restores the old one.
    instance_descriptor.backend_options.dx12.presentation_system =
        wgpu::Dx12SwapchainKind::DxgiFromVisual.with_env();
    wgpu::Instance::new(instance_descriptor)
}

/// The high-performance adapter of `instance`, one that presents to
/// `surface` when one is given.
#[cfg(any(feature = "desktop-shell", all(feature = "ios", target_os = "ios")))]
pub(crate) fn request_adapter(
    instance: &wgpu::Instance,
    surface: Option<&wgpu::Surface<'_>>,
) -> Result<wgpu::Adapter, wgpu::RequestAdapterError> {
    pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: surface,
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    }))
}

#[cfg(any(feature = "desktop-shell", all(feature = "ios", target_os = "ios")))]
pub(crate) fn create_wgpu_surface_and_adapter(
    window: &std::sync::Arc<dyn winit::window::Window>,
) -> Result<(wgpu::Instance, wgpu::Surface<'static>, wgpu::Adapter), crate::app_launcher::LaunchError>
{
    let (instance, surface) = new_surface(window)?;
    let adapter = request_adapter(&instance, Some(&surface));
    // An X server without DRI3, such as Xvfb, takes frames only from a
    // software driver, which an instance that loaded the hardware Vulkan
    // drivers directly left out.
    #[cfg(target_os = "linux")]
    if !adapter
        .as_ref()
        .is_ok_and(|adapter| adapter.get_info().backend == wgpu::Backend::Vulkan)
        && wgpu::hal::vulkan::load_drivers_through_loader()
    {
        drop((adapter, surface, instance));
        let (instance, surface) = new_surface(window)?;
        let adapter = request_adapter(&instance, Some(&surface))
            .map_err(crate::app_launcher::LaunchError::NoAdapter)?;
        return Ok((instance, surface, adapter));
    }
    let adapter = adapter.map_err(crate::app_launcher::LaunchError::NoAdapter)?;
    Ok((instance, surface, adapter))
}

// A new instance and `window`'s surface on it.
#[cfg(any(feature = "desktop-shell", all(feature = "ios", target_os = "ios")))]
fn new_surface(
    window: &std::sync::Arc<dyn winit::window::Window>,
) -> Result<(wgpu::Instance, wgpu::Surface<'static>), crate::app_launcher::LaunchError> {
    let instance = new_instance();
    let surface = instance
        .create_surface(std::sync::Arc::clone(window))
        .map_err(crate::app_launcher::LaunchError::SurfaceCreate)?;
    // Each image comes back with the frame it presented, so a frame draws
    // only what changed since (`render_surface_texture`).
    surface.keep_presented_images(true);
    Ok((instance, surface))
}

// The configuration of a window's root surface: `format` at `width` by
// `height`, the usages a presentable root takes from `caps`, and a display
// view of the format.
pub(crate) fn root_surface_config(
    caps: &wgpu::SurfaceCapabilities,
    format: wgpu::TextureFormat,
    (width, height): (u32, u32),
    present_mode: wgpu::PresentMode,
    alpha_mode: wgpu::CompositeAlphaMode,
    desired_maximum_frame_latency: u32,
) -> wgpu::SurfaceConfiguration {
    wgpu::SurfaceConfiguration {
        usage: cranpose_render_wgpu::presentable_root_usages(caps.usages),
        format,
        width,
        height,
        present_mode,
        alpha_mode,
        color_space: wgpu::SurfaceColorSpace::Auto,
        view_formats: crate::surface_format::display_surface_view_formats(format),
        desired_maximum_frame_latency,
    }
}

// Draws the app into the surface `frame` through a view in the display
// format of the surface's `format`, at `width` by `height` pixels.
pub(crate) fn render_surface_frame(
    renderer: &mut WgpuRenderer,
    frame: &wgpu::SurfaceTexture,
    format: wgpu::TextureFormat,
    (width, height): (u32, u32),
) -> Result<cranpose_render_wgpu::PresentOutcome, cranpose_render_wgpu::WgpuRendererError> {
    renderer.render_surface_texture(frame, &surface_view(frame, format), width, height)
}

// What a synchronous host should do with an acquired surface image after
// `render_surface_frame`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SurfaceRenderAction {
    // The image holds the drawn frame and is ready to present.
    Present,
    // The surface already held the frame; drop the acquired image without presenting.
    Unchanged,
    // Nothing was drawn, the device is still valid, and the frame stays owed.
    Retry,
    // Nothing was drawn because the device is lost or missing; wait for recovery.
    WaitForRecovery,
}

// Classifies `result` from `render_surface_frame`, logging cancellations and
// errors under `context`.
pub(crate) fn surface_render_action(
    result: Result<cranpose_render_wgpu::PresentOutcome, cranpose_render_wgpu::WgpuRendererError>,
    device: Option<&wgpu::Device>,
    context: &str,
) -> SurfaceRenderAction {
    use cranpose_render_wgpu::{CancelReason, PresentOutcome};
    let retry_or_wait = || {
        if device.is_some_and(wgpu::Device::is_valid) {
            SurfaceRenderAction::Retry
        } else {
            SurfaceRenderAction::WaitForRecovery
        }
    };
    match result {
        Ok(PresentOutcome::Presented) => SurfaceRenderAction::Present,
        Ok(PresentOutcome::Unchanged) => SurfaceRenderAction::Unchanged,
        Ok(PresentOutcome::NotRun | PresentOutcome::Cancelled(CancelReason::DeviceLost)) => {
            SurfaceRenderAction::WaitForRecovery
        }
        Ok(PresentOutcome::Cancelled(reason)) => {
            log::debug!("{context} frame cancelled: {reason:?}");
            retry_or_wait()
        }
        Err(error) => {
            log::error!("{context} render error: {error:?}");
            retry_or_wait()
        }
    }
}

// The view a frame draws into the surface `frame` through: in the display
// format of the surface's `format`.
pub(crate) fn surface_view(
    frame: &wgpu::SurfaceTexture,
    format: wgpu::TextureFormat,
) -> wgpu::TextureView {
    frame.texture.create_view(&wgpu::TextureViewDescriptor {
        format: Some(crate::surface_format::display_surface_view_format(format)),
        ..Default::default()
    })
}

pub(crate) fn current_surface_texture(surface: &wgpu::Surface<'_>, context: &str) -> SurfaceFrame {
    match surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(frame) => SurfaceFrame::Ready(frame),
        wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
            log::debug!("{context} surface suboptimal, rendering current frame");
            SurfaceFrame::Ready(frame)
        }
        wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Outdated => {
            SurfaceFrame::Reconfigure
        }
        wgpu::CurrentSurfaceTexture::Timeout => {
            log::debug!("{context} surface timeout, skipping frame");
            SurfaceFrame::Skip
        }
        wgpu::CurrentSurfaceTexture::Occluded => {
            log::debug!("{context} surface occluded, skipping frame");
            SurfaceFrame::Skip
        }
        wgpu::CurrentSurfaceTexture::Validation => {
            log::error!("{context} surface validation error, skipping frame");
            SurfaceFrame::Skip
        }
    }
}

#[cfg(all(
    not(target_arch = "wasm32"),
    any(feature = "desktop-shell", all(feature = "ios", target_os = "ios"))
))]
pub(crate) fn configure_initial_surface(
    surface: &wgpu::Surface<'_>,
    device: &wgpu::Device,
    config: &wgpu::SurfaceConfiguration,
) {
    crate::gpu_loss::lose_initial_device_if_requested(device);
    surface.configure(device, config);
}

pub(crate) fn present_initial_placeholder_frame(
    surface: &wgpu::Surface<'_>,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    format: wgpu::TextureFormat,
    context: &str,
) -> bool {
    present_initial_placeholder_frame_cleared_to(
        surface,
        device,
        queue,
        format,
        context,
        cranpose_render_wgpu::frame_clear_color(false),
    )
}

pub(crate) fn present_initial_placeholder_frame_cleared_to(
    surface: &wgpu::Surface<'_>,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    format: wgpu::TextureFormat,
    context: &str,
    clear: wgpu::Color,
) -> bool {
    let SurfaceFrame::Ready(frame) = current_surface_texture(surface, context) else {
        return false;
    };
    let view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
        format: Some(format.remove_srgb_suffix()),
        ..Default::default()
    });
    cranpose_render_wgpu::clear_to_background(device, queue, &view, clear);
    queue.present(frame);
    // No renderer follows this picture, so no image may take a copy of it.
    surface.forget_presented_images();
    true
}

// What a platform asks of a surface of the app before a frame takes an image.
pub(crate) trait PresentSurface {
    // Whether the surface holds a scene root that can be drawn.
    fn has_scene(&mut self) -> bool;
    // Whether the surface still owes the display a frame.
    fn needs_redraw(&self) -> bool;
    // Whether the surface already shows the app's scene at its buffer size
    // (`WgpuRenderer::shows_scene`).
    fn shows_scene(&mut self) -> bool;
}

// Renderer check behind `PresentSurface::shows_scene`.
pub(crate) trait ShowsScene {
    fn shows_scene_at(&mut self, width: u32, height: u32) -> bool;
}

impl ShowsScene for WgpuRenderer {
    fn shows_scene_at(&mut self, width: u32, height: u32) -> bool {
        self.shows_scene(width, height)
    }
}

impl<R> PresentSurface for SurfaceMut<'_, R>
where
    R: Renderer<Scene = cranpose_render_common::graph_scene::Scene> + ShowsScene,
    R::Error: std::fmt::Debug,
{
    fn has_scene(&mut self) -> bool {
        self.renderer().scene().root_layer().is_some()
    }

    fn needs_redraw(&self) -> bool {
        SurfaceMut::needs_redraw(self)
    }

    fn shows_scene(&mut self) -> bool {
        let (width, height) = self.buffer_size();
        self.renderer().shows_scene_at(width, height)
    }
}

// What a frame does with the surface: takes an image and presents it, or
// takes none because the surface already shows the app's scene, or because
// nothing asked for a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PresentStep {
    Present,
    Shown,
    Unasked,
}

// A frame takes an image once the surface holds a scene root and owes a redraw
// or was dirtied.
pub(crate) fn surface_present_step(
    surface_dirty: bool,
    update_visual_changed: bool,
    surface: &mut impl PresentSurface,
) -> PresentStep {
    if !surface.has_scene() {
        PresentStep::Unasked
    } else if surface_dirty {
        PresentStep::Present
    } else if !update_visual_changed && !surface.needs_redraw() {
        PresentStep::Unasked
    } else if surface.shows_scene() {
        PresentStep::Shown
    } else {
        PresentStep::Present
    }
}

#[cfg(test)]
#[path = "tests/wgpu_surface_tests.rs"]
mod tests;
