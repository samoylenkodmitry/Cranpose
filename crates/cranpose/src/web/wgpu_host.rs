use std::{cell::RefCell, rc::Rc, sync::Arc};

use cranpose_render_wgpu::{AtlasViewportBounds, WgpuRenderer};
use wasm_bindgen::JsValue;
use web_sys::HtmlCanvasElement;

use super::{
    backend_host::CanvasMetrics,
    backend_preference::{
        ResolvedWebBackend, WebBackendPreference, limit_webgl_extensions,
        required_limits_for_web_backend,
    },
    device_loss::WebDeviceLoss,
    pipeline_landing::{GpuTarget, PipelineLanding},
    renderer::WebRenderer,
};
use crate::{app_launcher::AppSettings, wgpu_surface::present_initial_placeholder_frame};

#[derive(Debug)]
struct BrowserDisplayHandle;

impl wgpu::rwh::HasDisplayHandle for BrowserDisplayHandle {
    fn display_handle(&self) -> Result<wgpu::rwh::DisplayHandle<'_>, wgpu::rwh::HandleError> {
        Ok(wgpu::rwh::DisplayHandle::web())
    }
}

pub(super) struct WgpuStart {
    pub(super) renderer: WebRenderer,
    pub(super) actual_width: u32,
    pub(super) actual_height: u32,
    pub(super) effective_scale: f64,
    pub(super) surface: Rc<wgpu::Surface<'static>>,
    pub(super) surface_config: Rc<RefCell<wgpu::SurfaceConfiguration>>,
    pub(super) device_loss: Rc<WebDeviceLoss>,
    pub(super) landing: Rc<PipelineLanding>,
}

pub(super) async fn start(
    window: &web_sys::Window,
    canvas: &HtmlCanvasElement,
    settings: &AppSettings,
    preference: WebBackendPreference,
    backend: &ResolvedWebBackend,
    metrics: &CanvasMetrics,
) -> Result<WgpuStart, JsValue> {
    let (Some(backends), Some(expected_backend)) =
        (backend.wgpu_backends(), backend.expected_wgpu_backend())
    else {
        return Err(JsValue::from_str("non-GPU backend passed to wgpu startup"));
    };
    let pending_cache = (!super::pipeline_landing::recording_requested())
        .then(|| super::gpu_cache::begin_load(expected_backend));
    limit_webgl_extensions(settings.gpu_requirements);
    let mut descriptor =
        wgpu::InstanceDescriptor::new_with_display_handle(Box::new(BrowserDisplayHandle));
    descriptor.backends = backends;
    let instance = wgpu::Instance::new(descriptor);

    let (buffer_width, buffer_height) = metrics.buffer;
    // Sized before its context exists, the canvas gets its drawing buffer
    // at this size; sized after, WebGL makes it again, and waits for every
    // program the page's snippet links (`first_screen_glsl`).
    if canvas.width() != buffer_width {
        canvas.set_width(buffer_width);
    }
    if canvas.height() != buffer_height {
        canvas.set_height(buffer_height);
    }
    let surface = instance
        .create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone()))
        .map_err(|e| format!("failed to create surface: {e:?}"))?;
    // WebGL keeps its frame in wgpu's own texture; a WebGPU canvas keeps
    // none, and its frames draw whole.
    surface.keep_presented_images(true);

    let OpenedDevice {
        adapter,
        device,
        queue,
        atlas_viewport_bounds,
    } = open_device(&instance, &surface, settings.gpu_requirements).await?;
    let adapter_info = adapter.get_info();
    log::info!(
        "Web backend preference={:?}, selected backend={:?}, max_texture_dimension_2d={}, atlas_viewport={:?}",
        preference,
        adapter_info.backend,
        adapter.limits().max_texture_dimension_2d,
        atlas_viewport_bounds
    );
    let backend_attr = if adapter_info.backend == wgpu::Backend::BrowserWebGpu {
        "webgpu"
    } else {
        "gl"
    };
    let _ = canvas.set_attribute("data-cranpose-backend", backend_attr);

    let surface_config = configure_surface(&surface, &adapter, (buffer_width, buffer_height))?;

    // The renderer starts, and with it the first screen's recorded
    // pipelines, before the surface: the page reads nothing back from the
    // GPU process until its first frame, so on WebGL the GPU process links
    // their programs, one at a time, while the page sets up its surface and
    // composes. On a Mate 20 X the gauntlet's programs started linking
    // 30-40 ms sooner, and its first content in a cold Chrome came about
    // 35 ms sooner.
    let fonts = settings.resolve_fonts();
    fold_glass_on_mobile_devices(window);
    let mut renderer = crate::gpu_memory_budget::apply(WgpuRenderer::with_text_fonts(fonts));
    let (device, queue) = (Arc::new(device), Arc::new(queue));
    let device_loss = WebDeviceLoss::new(
        crate::GpuContext {
            instance: instance.clone(),
            adapter: adapter.clone(),
            device: Arc::clone(&device),
            queue: Arc::clone(&queue),
        },
        settings.gpu_requirements,
        adapter_info.backend,
    );
    renderer.set_device_lost_handler(device_loss.handler());
    let landing = open_pipeline_landing(
        Arc::clone(&device),
        Arc::clone(&queue),
        &adapter,
        &surface_config,
        atlas_viewport_bounds,
        preference,
        early_context_canvas(canvas, settings.gpu_requirements),
    );
    landing.start(&mut renderer, pending_cache).await;

    surface.configure(&device, &surface_config);

    let (actual_width, actual_height, effective_scale) = present_initial_frame(
        adapter_info.backend,
        &surface,
        &device,
        &queue,
        &surface_config,
        metrics,
    );
    log_canvas_ready(metrics, actual_width, actual_height, effective_scale);
    Ok(WgpuStart {
        renderer: WebRenderer::wgpu(renderer),
        actual_width,
        actual_height,
        effective_scale,
        surface: Rc::new(surface),
        surface_config: Rc::new(RefCell::new(surface_config)),
        device_loss,
        landing,
    })
}

fn open_pipeline_landing(
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    adapter: &wgpu::Adapter,
    config: &wgpu::SurfaceConfiguration,
    atlas_viewport_bounds: AtlasViewportBounds,
    preference: WebBackendPreference,
    canvas_id: String,
) -> Rc<PipelineLanding> {
    let surface_format = crate::surface_format::display_surface_view_format(config.format);
    Rc::new(PipelineLanding::new(
        GpuTarget {
            target: cranpose_render_wgpu::GpuTarget::on_adapter(
                adapter,
                device,
                queue,
                surface_format,
            ),
            surface_size: (config.width, config.height),
            atlas_viewport_bounds,
        },
        preference,
        canvas_id,
    ))
}

// The `id` of `canvas` where the page's snippet may make its context ahead of
// the app, or empty. An app with GPU requirements of its own asks its context
// for every extension, and each ask would wait for the snippet's links.
fn early_context_canvas(
    canvas: &HtmlCanvasElement,
    requirements: crate::GpuRequirements,
) -> String {
    if requirements == crate::GpuRequirements::default() {
        canvas.id()
    } else {
        String::new()
    }
}

fn configure_surface(
    surface: &wgpu::Surface<'static>,
    adapter: &wgpu::Adapter,
    buffer_size: (u32, u32),
) -> Result<wgpu::SurfaceConfiguration, JsValue> {
    let surface_caps = surface.get_capabilities(adapter);
    let surface_format =
        crate::surface_format::select_display_surface_format(&surface_caps.formats)
            .ok_or_else(|| JsValue::from_str("web surface reports no supported formats"))?;
    let alpha_mode = surface_caps
        .alpha_modes
        .first()
        .copied()
        .ok_or_else(|| JsValue::from_str("web surface reports no supported alpha modes"))?;
    let present_mode = crate::present_mode::select_present_mode(&surface_caps);
    Ok(crate::wgpu_surface::root_surface_config(
        &surface_caps,
        surface_format,
        buffer_size,
        present_mode,
        alpha_mode,
        2,
    ))
}

fn present_initial_frame(
    backend: wgpu::Backend,
    surface: &wgpu::Surface<'static>,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    surface_config: &wgpu::SurfaceConfiguration,
    metrics: &CanvasMetrics,
) -> (u32, u32, f64) {
    if backend == wgpu::Backend::BrowserWebGpu {
        present_initial_placeholder_frame(
            surface,
            device,
            queue,
            surface_config.format,
            "web initial present",
        );
    }
    (
        surface_config.width,
        surface_config.height,
        metrics.render_scale,
    )
}

pub(crate) struct OpenedDevice {
    pub(crate) adapter: wgpu::Adapter,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    pub(crate) atlas_viewport_bounds: AtlasViewportBounds,
}

// Opens a device on an adapter that draws to `surface`, with the features and
// limits the app asks for: at startup and after a device is lost.
pub(crate) async fn open_device(
    instance: &wgpu::Instance,
    surface: &wgpu::Surface<'static>,
    requirements: crate::GpuRequirements,
) -> Result<OpenedDevice, String> {
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        })
        .await
        .map_err(|e| format!("failed to find suitable adapter: {e:?}"))?;
    let backend = adapter.get_info().backend;
    let required_limits = requirements.limits_on(
        &adapter,
        required_limits_for_web_backend(backend, adapter.limits()),
    );
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("Main Device"),
            required_features: cranpose_render_wgpu::optional_device_features(&adapter)
                | requirements.features_on(&adapter),
            required_limits,
            default_queue: wgpu::QueueDescriptor::default(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            trace: wgpu::Trace::Off,
        })
        .await
        .map_err(|e| format!("failed to create device: {e:?}"))?;
    let atlas_viewport_bounds = probe_atlas_viewport_bounds(&device, backend).await;
    Ok(OpenedDevice {
        adapter,
        device,
        queue,
        atlas_viewport_bounds,
    })
}

// Probes once whether a BrowserWebGpu device accepts a render-pass viewport
// extending past its attachment bounds: Chrome 135+ allows it so all layer
// surface atlases share one fixed power-of-two clip viewport, while WebKit
// (Safari on macOS and every iOS browser) rejects it and drops the frame.
async fn probe_atlas_viewport_bounds(
    device: &wgpu::Device,
    backend: wgpu::Backend,
) -> AtlasViewportBounds {
    if backend != wgpu::Backend::BrowserWebGpu {
        return AtlasViewportBounds::FixedLimit;
    }
    let (probe, scope) = encode_viewport_probe(device);
    let error = scope.pop().await;
    probe.destroy();
    if error.is_none() {
        AtlasViewportBounds::FixedLimit
    } else {
        AtlasViewportBounds::WithinTarget
    }
}

// Encodes a pass whose viewport is larger than its target, which it gives
// back with the scope that holds its error. Out of line: a WebGL2 page
// probes nothing.
#[inline(never)]
fn encode_viewport_probe(device: &wgpu::Device) -> (wgpu::Texture, wgpu::ErrorScopeGuard) {
    let probe = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Cranpose Viewport Probe"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        texture_binding_view_dimension: None,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = probe.create_view(&wgpu::TextureViewDescriptor::default());
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Cranpose Viewport Probe Encoder"),
    });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Cranpose Viewport Probe Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_viewport(0.0, 0.0, 2.0, 2.0, 0.0, 1.0);
    }
    let _ = encoder.finish();
    (probe, scope)
}

// Turns the liquid glass material folds on when the page runs on a phone or
// tablet: a user agent that says so, or iPadOS Safari, which reports a
// desktop one but takes touch. Their tile-based GPUs are where the folds
// repay their compiles: a Mali-G76 shades a full-screen unfolded glass in
// about half a second and a folded one within the frame.
fn fold_glass_on_mobile_devices(window: &web_sys::Window) {
    let navigator = window.navigator();
    let agent = navigator.user_agent().unwrap_or_default();
    if agent.contains("Mobi")
        || agent.contains("Android")
        || (agent.contains("Macintosh") && navigator.max_touch_points() > 1)
    {
        cranpose_ui_graphics::set_glass_material_folds(true);
    }
}

fn log_canvas_ready(
    metrics: &CanvasMetrics,
    actual_width: u32,
    actual_height: u32,
    effective_scale: f64,
) {
    let (width, height) = metrics.css;
    let eff_pct = (effective_scale * 100.0).round() as u32;
    let dev_pct = (metrics.scale_factor * 100.0).round() as u32;
    log::info!(
        "Web canvas css={width}x{height}, buffer={actual_width}x{actual_height}, effective_scale={}.{:02}, device_scale={}.{:02}",
        eff_pct / 100,
        eff_pct % 100,
        dev_pct / 100,
        dev_pct % 100,
    );
}
