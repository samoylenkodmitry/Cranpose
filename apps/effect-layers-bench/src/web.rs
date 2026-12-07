use std::{cell::RefCell, rc::Rc, sync::Arc, time::Duration};

use cranpose_app_shell::AppShell;
use cranpose_render_wgpu::{GpuTarget, WgpuRenderer, optional_device_features};
use wasm_bindgen::{JsCast as _, closure::Closure, prelude::*};
use wasm_bindgen_futures::JsFuture;
use web_sys::HtmlCanvasElement;

use crate::{
    layout::{DEFAULT_DENSITY, EffectLayersSpec, GPU_LOGICAL_HEIGHT, GPU_LOGICAL_WIDTH},
    report::{FramePhase, LaunchMetadata, LaunchTracker},
    wgpu_shell::{FirstFrameMode, frame_sample_from_stats, init_effect_shell},
};

const FRAME_STEP: Duration = Duration::from_nanos(16_666_667);
const WASM_PAGE_BYTES: u64 = 64 * 1024;
const MAX_SETTLE_FRAMES: usize = 96;

fn wasm_linear_bytes() -> u64 {
    (core::arch::wasm32::memory_size(0) as u64).saturating_mul(WASM_PAGE_BYTES)
}

type RafSlot = Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>>;

async fn next_animation_frame(window: &web_sys::Window) -> Result<(), JsValue> {
    let promise = web_sys::js_sys::Promise::new(&mut |resolve, _reject| {
        let cb: RafSlot = Rc::new(RefCell::new(None));
        let cb_slot = Rc::clone(&cb);
        let closure = Closure::once(move |_ts: f64| {
            let _ = resolve.call0(&JsValue::NULL);
            let _ = cb_slot.borrow_mut().take();
        });
        let _ = window.request_animation_frame(closure.as_ref().unchecked_ref());
        *cb.borrow_mut() = Some(closure);
    });
    let _ = JsFuture::from(promise).await?;
    Ok(())
}

fn draw_web_frame(
    surface: &wgpu::Surface<'_>,
    queue: &wgpu::Queue,
    shell: &mut AppShell<WgpuRenderer>,
    tracker: &mut LaunchTracker,
    is_webgl: bool,
    presented: &mut usize,
    phase: FramePhase,
) -> Result<bool, JsValue> {
    shell.update_after_exact_interval(FRAME_STEP);
    let frame = match surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(frame)
        | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
        other => {
            return Err(JsValue::from_str(&format!(
                "get_current_texture returned {other:?}"
            )));
        }
    };
    let view = frame
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    let kept = is_webgl && *presented > 0;
    let render_res = if is_webgl {
        shell
            .renderer()
            .render_swapchain_image_for_tests(&frame.texture, &view, 0, 1, kept)
    } else {
        shell
            .renderer()
            .render_cleared_image_for_tests(&frame.texture, &view)
    };
    render_res.map_err(|e| JsValue::from_str(&format!("render failed: {e:?}")))?;
    queue.present(frame);
    *presented += 1;

    let stats = shell
        .renderer()
        .last_frame_stats()
        .ok_or_else(|| JsValue::from_str("missing frame stats"))?;
    let wasm_bytes = wasm_linear_bytes();
    let gpu_bytes = stats
        .retained_texture_bytes
        .saturating_add(stats.transient_texture_bytes);
    tracker.note_footprint_sample(wasm_bytes.saturating_add(gpu_bytes));
    tracker.record(
        frame_sample_from_stats(&stats, gpu_bytes, wasm_bytes),
        phase,
    );
    Ok(stats.pipelines_settled())
}

struct WebGpuSession {
    surface: wgpu::Surface<'static>,
    adapter: wgpu::Adapter,
    adapter_info: wgpu::AdapterInfo,
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    format: wgpu::TextureFormat,
}

async fn open_web_surface(
    window: &web_sys::Window,
    backends: wgpu::Backends,
    phys_w: u32,
    phys_h: u32,
) -> Result<WebGpuSession, JsValue> {
    let document = window
        .document()
        .ok_or_else(|| JsValue::from_str("no document"))?;
    let body = document
        .body()
        .ok_or_else(|| JsValue::from_str("no document body"))?;
    let canvas: HtmlCanvasElement = document
        .create_element("canvas")?
        .dyn_into::<HtmlCanvasElement>()?;
    canvas.set_id("effect-launch-canvas");
    canvas.set_width(phys_w);
    canvas.set_height(phys_h);
    let _ = canvas.set_attribute(
        "style",
        &format!("width:{GPU_LOGICAL_WIDTH}px;height:{GPU_LOGICAL_HEIGHT}px"),
    );
    body.set_inner_html("");
    body.append_child(&canvas)?;

    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = backends;
    let instance = wgpu::Instance::new(desc);
    let surface = instance
        .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
        .map_err(|e| JsValue::from_str(&format!("create_surface failed: {e:?}")))?;
    surface.keep_presented_images(true);

    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            ..Default::default()
        })
        .await
        .map_err(|e| JsValue::from_str(&format!("request_adapter failed: {e:?}")))?;
    let adapter_info = adapter.get_info();
    let limits = if adapter_info.backend == wgpu::Backend::Gl {
        wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits())
    } else {
        wgpu::Limits::default().using_resolution(adapter.limits())
    };
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("effect-layers-launch-web"),
            required_features: optional_device_features(&adapter),
            required_limits: limits,
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::Off,
        })
        .await
        .map_err(|e| JsValue::from_str(&format!("request_device failed: {e:?}")))?;
    let device = Arc::new(device);
    let queue = Arc::new(queue);

    let caps = surface.get_capabilities(&adapter);
    let format = caps
        .formats
        .iter()
        .copied()
        .find(|f| !f.is_srgb())
        .or_else(|| caps.formats.first().copied())
        .ok_or_else(|| JsValue::from_str("surface offered no texture formats"))?;
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width: phys_w,
        height: phys_h,
        present_mode: wgpu::PresentMode::Fifo,
        desired_maximum_frame_latency: 2,
        alpha_mode: caps
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Opaque),
        color_space: wgpu::SurfaceColorSpace::Auto,
        view_formats: vec![],
    };
    surface.configure(&device, &config);
    Ok(WebGpuSession {
        surface,
        adapter,
        adapter_info,
        device,
        queue,
        format,
    })
}

struct WebRunOptions {
    is_webgl: bool,
    async_pipelines: bool,
    rest_count: usize,
    timeout_ms: f64,
}

async fn settle_and_rest_web(
    window: &web_sys::Window,
    session: &WebGpuSession,
    shell: &mut AppShell<WgpuRenderer>,
    tracker: &mut LaunchTracker,
    opts: WebRunOptions,
) -> Result<(), JsValue> {
    let performance = window
        .performance()
        .ok_or_else(|| JsValue::from_str("no window.performance"))?;
    let deadline = performance.now() + opts.timeout_ms;
    let mut presented = 0usize;
    let mut settled_streak = 0usize;

    while settled_streak < 2 {
        if presented >= MAX_SETTLE_FRAMES || performance.now() > deadline {
            return Err(JsValue::from_str(&format!(
                "web effect launch did not settle after {presented} frames: {:?}",
                shell.renderer().last_frame_stats()
            )));
        }
        let settled = draw_web_frame(
            &session.surface,
            &session.queue,
            shell,
            tracker,
            opts.is_webgl,
            &mut presented,
            FramePhase::Settling,
        )?;
        if settled {
            if tracker.settled_frame.is_none() {
                tracker.settled_frame = Some(presented - 1);
            }
            settled_streak += 1;
        } else {
            settled_streak = 0;
            if opts.async_pipelines
                && let Some(delivered) = session.device.deliver_background_pipelines()
            {
                delivered.await;
                shell.renderer().background_pipelines_landed();
            }
        }
        next_animation_frame(window).await?;
    }

    for _ in 0..opts.rest_count {
        let settled = draw_web_frame(
            &session.surface,
            &session.queue,
            shell,
            tracker,
            opts.is_webgl,
            &mut presented,
            FramePhase::Resting,
        )?;
        if !settled {
            return Err(JsValue::from_str("resting frame lost pipeline readiness"));
        }
        next_animation_frame(window).await?;
    }
    Ok(())
}

#[wasm_bindgen]
pub async fn run_effect_launch(
    backend_name: String,
    start: String,
    layers: usize,
    shader_variants: usize,
    rest_frames: usize,
    timeout_ms: f64,
) -> Result<String, JsValue> {
    console_error_panic_hook::set_once();

    let backends = match backend_name.as_str() {
        "webgpu" => wgpu::Backends::BROWSER_WEBGPU,
        "webgl" | "gl" => wgpu::Backends::GL,
        other => {
            return Err(JsValue::from_str(&format!(
                "unknown backend {other} (expected webgpu or webgl)"
            )));
        }
    };
    let platform = if backend_name == "webgpu" {
        "web-webgpu"
    } else {
        "web-webgl"
    };
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("no browser window"))?;
    let scale = DEFAULT_DENSITY as u32;
    let phys_w = GPU_LOGICAL_WIDTH * scale;
    let phys_h = GPU_LOGICAL_HEIGHT * scale;
    let session = open_web_surface(&window, backends, phys_w, phys_h).await?;

    let is_webgl = session.adapter_info.backend == wgpu::Backend::Gl;
    let async_pipelines = !is_webgl && session.device.compile_pipelines_in_background();
    let spec = EffectLayersSpec {
        layers,
        shader_variants,
    };
    let first_frame = if async_pipelines {
        FirstFrameMode::AsyncWeb
    } else {
        FirstFrameMode::Standard
    };
    let mut shell = init_effect_shell(
        GpuTarget::on_adapter(
            &session.adapter,
            Arc::clone(&session.device),
            Arc::clone(&session.queue),
            session.format,
        ),
        spec,
        (phys_w, phys_h),
        first_frame,
    );

    let mut tracker = LaunchTracker::new();
    let rest_count = rest_frames.max(3);
    settle_and_rest_web(
        &window,
        &session,
        &mut shell,
        &mut tracker,
        WebRunOptions {
            is_webgl,
            async_pipelines,
            rest_count,
            timeout_ms,
        },
    )
    .await?;

    let resting_wasm = wasm_linear_bytes();
    let resting_gpu = tracker.memory.resting_retained_texture_bytes;
    let resting_total = resting_wasm.saturating_add(resting_gpu);
    let report = tracker.finish(
        LaunchMetadata {
            platform: platform.to_owned(),
            start,
            adapter: format!(
                "{} ({:?})",
                session.adapter_info.name, session.adapter_info.device_type
            ),
            backend: format!("{:?}", session.adapter_info.backend),
            width: phys_w,
            height: phys_h,
            density: DEFAULT_DENSITY,
            layers,
            shader_variants,
            rest_frames: rest_count,
            pid: 0,
        },
        Some(resting_total),
        None,
        "wasm_linear_plus_textures",
        Some(resting_gpu),
    );
    Ok(report.to_json_line())
}
