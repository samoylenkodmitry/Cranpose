use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

use cranpose::prelude::{Box as UiBox, BoxSpec, Color, Modifier};
use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_render_wgpu::{GpuTarget, WgpuRenderer, optional_device_features};
use wasm_bindgen::{JsCast as _, closure::Closure, prelude::*};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::HtmlCanvasElement;

use crate::{
    layout::{
        DEFAULT_DENSITY, DEFAULT_DENSITY_SCALE, EffectLayersScreen, EffectLayersSpec,
        GPU_LOGICAL_HEIGHT, GPU_LOGICAL_WIDTH,
    },
    report::{FootprintSnapshot, FramePhase, LaunchMetadata, LaunchTracker, StepOutcome},
    wgpu_shell::{
        FirstFrameMode, SettleState, StepMemory, init_effect_shell, record_wgpu_step, step_outcome,
    },
};

const WASM_PAGE_BYTES: u64 = 64 * 1024;
const WEB_SETTLED_STREAK: usize = 2;

fn wasm_linear_bytes() -> u64 {
    (core::arch::wasm32::memory_size(0) as u64).saturating_mul(WASM_PAGE_BYTES)
}

fn process_elapsed_ms(performance: &web_sys::Performance, launch_offset_ms: f64) -> f64 {
    (launch_offset_ms + performance.now()).max(0.0)
}

type RafSlot = Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>>;

async fn next_animation_frame(window: &web_sys::Window) -> Result<(), JsValue> {
    let promise = web_sys::js_sys::Promise::new(&mut |resolve, _reject| {
        let cb: RafSlot = Rc::new(RefCell::new(None));
        let cb_slot = Rc::clone(&cb);
        let closure = Closure::once(move |_ts: f64| {
            drop(resolve.call0(&JsValue::NULL));
            drop(cb_slot.borrow_mut().take());
        });
        drop(window.request_animation_frame(closure.as_ref().unchecked_ref()));
        *cb.borrow_mut() = Some(closure);
    });
    drop(JsFuture::from(promise).await?);
    Ok(())
}

struct WebFrameContext<'a> {
    surface: &'a wgpu::Surface<'a>,
    queue: &'a wgpu::Queue,
    performance: &'a web_sys::Performance,
    launch_offset_ms: f64,
    span_ms: u64,
}

enum WebFrameStep {
    SpanEnded,
    Recorded { settled: bool },
}

fn present_web_frame(
    surface: &wgpu::Surface<'_>,
    queue: &wgpu::Queue,
    shell: &mut AppShell<WgpuRenderer>,
    frame_time_nanos: u64,
) -> Result<
    (
        cranpose_render_wgpu::PresentOutcome,
        Option<cranpose_render_wgpu::RenderStatsSnapshot>,
    ),
    JsValue,
> {
    shell.update_at_frame_time_nanos(frame_time_nanos);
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
    let present = shell
        .renderer()
        .render_surface_texture(&frame, &view, frame.texture.width(), frame.texture.height())
        .map_err(|e| JsValue::from_str(&format!("render failed: {e:?}")))?;
    let stats = shell.renderer().last_frame_stats();
    if present == cranpose_render_wgpu::PresentOutcome::Presented && stats.is_none() {
        return Err(JsValue::from_str(
            "missing frame stats after presented frame",
        ));
    }
    if step_outcome(present, stats.as_ref()) == StepOutcome::Presented {
        queue.present(frame);
    } else {
        drop(frame);
    }
    Ok((present, stats))
}

fn draw_web_frame(
    ctx: &WebFrameContext<'_>,
    shell: &mut AppShell<WgpuRenderer>,
    tracker: &mut LaunchTracker,
    settle: &mut SettleState,
) -> Result<WebFrameStep, JsValue> {
    let now_ms = process_elapsed_ms(ctx.performance, ctx.launch_offset_ms);
    let frame_time_nanos = (now_ms * 1_000_000.0) as u64;
    let (present, stats) = present_web_frame(ctx.surface, ctx.queue, shell, frame_time_nanos)?;
    let outcome = step_outcome(present, stats.as_ref());

    let elapsed_ms = process_elapsed_ms(ctx.performance, ctx.launch_offset_ms) as u64;
    if elapsed_ms >= ctx.span_ms {
        return Ok(WebFrameStep::SpanEnded);
    }

    let wasm_bytes = wasm_linear_bytes();
    let gpu_bytes = stats.as_ref().map_or_else(
        || {
            tracker
                .memory
                .resting_retained_texture_bytes
                .saturating_add(tracker.memory.resting_transient_texture_bytes)
        },
        |s| {
            s.retained_texture_bytes
                .saturating_add(s.transient_texture_bytes)
        },
    );
    let _: StepOutcome = record_wgpu_step(
        tracker,
        present,
        stats.as_ref(),
        StepMemory {
            gpu_allocated_bytes: gpu_bytes,
            wasm_memory_bytes: wasm_bytes,
        },
        settle.phase,
        elapsed_ms,
    );
    let settled = settle
        .advance(tracker, outcome, None, stats.as_ref(), elapsed_ms)
        .map_err(JsValue::from_str)?;
    Ok(WebFrameStep::Recorded { settled })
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
    drop(canvas.set_attribute(
        "style",
        &format!("width:{GPU_LOGICAL_WIDTH}px;height:{GPU_LOGICAL_HEIGHT}px"),
    ));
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
            ..Default::default()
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
        .find(|f| !f.has_srgb_suffix())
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
    async_pipelines: bool,
    rest_count: usize,
    span_secs: u32,
    launch_offset_ms: f64,
    mode: LaunchMode,
}

fn advance_post_settled_pipelines(
    session: &WebGpuSession,
    shell: &mut AppShell<WgpuRenderer>,
    landed: &Rc<Cell<bool>>,
    started_background: &mut bool,
    async_pipelines: bool,
    phase: FramePhase,
    settled: bool,
) -> bool {
    if !*started_background && async_pipelines {
        shell.renderer().compile_pipelines_in_background();
        *started_background = true;
    }
    if async_pipelines && let Some(compiling) = session.device.take_background_pipelines() {
        let landed_flag = Rc::clone(landed);
        spawn_local(async move {
            compiling.await;
            landed_flag.set(true);
        });
    }
    if phase == FramePhase::Settling
        && !settled
        && async_pipelines
        && session.device.deliver_background_pipelines().is_none()
        && shell
            .renderer()
            .last_frame_stats()
            .is_some_and(|s| s.repainted_pixels == 0)
    {
        landed.set(true);
    }
    phase == FramePhase::Resting
}

async fn run_web_span(
    window: &web_sys::Window,
    session: &WebGpuSession,
    shell: &mut AppShell<WgpuRenderer>,
    tracker: &mut LaunchTracker,
    opts: WebRunOptions,
) -> Result<u64, JsValue> {
    let performance = window
        .performance()
        .ok_or_else(|| JsValue::from_str("no window.performance"))?;
    let span_ms = u64::from(opts.span_secs) * 1000;
    let ctx = WebFrameContext {
        surface: &session.surface,
        queue: &session.queue,
        performance: &performance,
        launch_offset_ms: opts.launch_offset_ms,
        span_ms,
    };
    let delivering = Rc::new(Cell::new(false));
    let landed = Rc::new(Cell::new(false));
    let mut started_background = false;
    let mut settle = SettleState::new(WEB_SETTLED_STREAK);

    while (process_elapsed_ms(&performance, opts.launch_offset_ms) as u64) < span_ms {
        if landed.replace(false) {
            shell.renderer().background_pipelines_landed();
        }
        let settled = match draw_web_frame(&ctx, shell, tracker, &mut settle)? {
            WebFrameStep::SpanEnded => break,
            WebFrameStep::Recorded { settled } => settled,
        };
        if opts.mode == LaunchMode::PostSettledReuse {
            if advance_post_settled_pipelines(
                session,
                shell,
                &landed,
                &mut started_background,
                opts.async_pipelines,
                settle.phase,
                settled,
            ) {
                break;
            }
        } else if settle.phase == FramePhase::Settling
            && !settled
            && opts.async_pipelines
            && !delivering.get()
            && let Some(delivered) = session.device.deliver_background_pipelines()
        {
            delivering.set(true);
            let delivering_flag = Rc::clone(&delivering);
            let landed_flag = Rc::clone(&landed);
            spawn_local(async move {
                delivered.await;
                delivering_flag.set(false);
                landed_flag.set(true);
            });
        }
        next_animation_frame(window).await?;
    }

    let span_elapsed_ms =
        (process_elapsed_ms(&performance, opts.launch_offset_ms) as u64).max(span_ms);
    if settle.phase != FramePhase::Resting {
        return Err(JsValue::from_str(&format!(
            "web effect launch did not settle within {}s (presented={}, current_images={}): {:?}",
            opts.span_secs,
            tracker.total_frames,
            settle.current_images(),
            shell.renderer().last_frame_stats()
        )));
    }
    if opts.mode == LaunchMode::Timed && tracker.resting_checks() < opts.rest_count as u64 {
        return Err(JsValue::from_str(&format!(
            "web effect launch recorded only {} resting checks within {}s (need {})",
            tracker.resting_checks(),
            opts.span_secs,
            opts.rest_count
        )));
    }
    Ok(span_elapsed_ms)
}

fn parse_backend(backend_name: &str) -> Result<(&'static str, wgpu::Backends), JsValue> {
    match backend_name {
        "webgpu" => Ok(("web-webgpu", wgpu::Backends::BROWSER_WEBGPU)),
        "webgl" | "gl" => Ok(("web-webgl", wgpu::Backends::GL)),
        other => Err(JsValue::from_str(&format!(
            "unknown backend {other} (expected webgpu or webgl)"
        ))),
    }
}

// Renders the effect-layers layout with synchronous pipeline creation until
// settled so browser verification can compare launched frames against it.
#[wasm_bindgen]
pub async fn render_effect_reference(
    backend_name: String,
    layers: usize,
    shader_variants: usize,
) -> Result<String, JsValue> {
    console_error_panic_hook::set_once();
    let (_, backends) = parse_backend(&backend_name)?;
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("no browser window"))?;
    let phys_w = GPU_LOGICAL_WIDTH * DEFAULT_DENSITY_SCALE;
    let phys_h = GPU_LOGICAL_HEIGHT * DEFAULT_DENSITY_SCALE;
    let session = open_web_surface(&window, backends, phys_w, phys_h).await?;
    let mut shell = init_effect_shell(
        GpuTarget::on_adapter(
            &session.adapter,
            Arc::clone(&session.device),
            Arc::clone(&session.queue),
            session.format,
        ),
        EffectLayersSpec {
            layers,
            shader_variants,
        },
        (phys_w, phys_h),
        FirstFrameMode::Standard,
    );
    let performance = window
        .performance()
        .ok_or_else(|| JsValue::from_str("no window.performance"))?;
    let start_ms = performance.now();
    let mut frames = 0u32;
    while (performance.now() - start_ms) < 10_000.0 {
        let (present, stats) = present_web_frame(&session.surface, &session.queue, &mut shell, 0)?;
        if step_outcome(present, stats.as_ref()) == StepOutcome::Presented {
            frames += 1;
            if stats
                .as_ref()
                .is_some_and(cranpose_render_wgpu::RenderStatsSnapshot::pipelines_settled)
            {
                return Ok(format!(
                    "{{\"backend\":\"{:?}\",\"frames\":{frames}}}",
                    session.adapter_info.backend
                ));
            }
        }
        next_animation_frame(&window).await?;
    }
    Err(JsValue::from_str(
        "reference render did not settle within 10s",
    ))
}

async fn present_post_settled_reuse_frame(
    window: &web_sys::Window,
    session: &WebGpuSession,
    shell: &mut AppShell<WgpuRenderer>,
    tracker: &mut LaunchTracker,
    scrim: &Cell<bool>,
    launch_offset_ms: f64,
) -> Result<(), JsValue> {
    const MIN_POST_SETTLED_CACHED_FRAMES: u64 = 3;
    let performance = window
        .performance()
        .ok_or_else(|| JsValue::from_str("no window.performance"))?;
    let mut last_outcome = StepOutcome::Cancelled;
    let mut last_stats = None;
    let mut cached_presentations = 0_u64;
    // Toggle a full-window translucent scrim across four presented frames so
    // at least three post-settlement redraws reuse cached layers and the final
    // canvas shows the unscrimmed picture matching the synchronous reference.
    for visible in [true, false, true, false] {
        scrim.set(visible);
        shell.request_root_render();
        next_animation_frame(window).await?;
        let now_ms = process_elapsed_ms(&performance, launch_offset_ms);
        let (present, stats) = present_web_frame(
            &session.surface,
            &session.queue,
            shell,
            (now_ms * 1_000_000.0) as u64,
        )?;
        if !stats
            .as_ref()
            .is_some_and(cranpose_render_wgpu::RenderStatsSnapshot::pipelines_settled)
        {
            return Err(JsValue::from_str(&format!(
                "post-settlement reuse frame lost pipeline readiness: {stats:?}"
            )));
        }
        let elapsed_ms = process_elapsed_ms(&performance, launch_offset_ms) as u64;
        let gpu_bytes = stats.as_ref().map_or(0, |s| {
            s.retained_texture_bytes
                .saturating_add(s.transient_texture_bytes)
        });
        last_outcome = record_wgpu_step(
            tracker,
            present,
            stats.as_ref(),
            StepMemory {
                gpu_allocated_bytes: gpu_bytes,
                wasm_memory_bytes: wasm_linear_bytes(),
            },
            FramePhase::Resting,
            elapsed_ms,
        );
        if last_outcome == StepOutcome::Presented
            && stats.as_ref().is_some_and(|s| s.layer_cache_hits > 0)
        {
            cached_presentations += 1;
        }
        last_stats = stats;
    }
    if last_outcome == StepOutcome::Presented
        && cached_presentations >= MIN_POST_SETTLED_CACHED_FRAMES
        && tracker.post_settled_frames >= MIN_POST_SETTLED_CACHED_FRAMES
        && tracker.post_settled_cached_frames >= MIN_POST_SETTLED_CACHED_FRAMES
        && tracker.last_frame_layer_cache_hits > 0
    {
        return Ok(());
    }
    Err(JsValue::from_str(&format!(
        "post-settlement reuse required {MIN_POST_SETTLED_CACHED_FRAMES} cached presented frames \
         (outcome={last_outcome:?}, settled={:?}, total_frames={}, post_frames={}, \
         post_cached={}, loop_cached={cached_presentations}, last_hits={}, stats={last_stats:?})",
        tracker.settled_frame,
        tracker.total_frames,
        tracker.post_settled_frames,
        tracker.post_settled_cached_frames,
        tracker.last_frame_layer_cache_hits,
    )))
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum LaunchMode {
    Timed,
    PostSettledReuse,
}

struct LaunchRequest {
    backend_name: String,
    start: String,
    spec: EffectLayersSpec,
    rest_frames: usize,
    span_secs: u32,
    launch_offset_ms: f64,
    mode: LaunchMode,
}

#[wasm_bindgen]
pub async fn render_effect_delayed_reuse(
    backend_name: String,
    layers: usize,
    shader_variants: usize,
    rest_frames: usize,
    span_secs: u32,
) -> Result<String, JsValue> {
    run_effect_launch_request(LaunchRequest {
        backend_name,
        start: "first".to_owned(),
        spec: EffectLayersSpec {
            layers,
            shader_variants,
        },
        rest_frames,
        span_secs,
        launch_offset_ms: 0.0,
        mode: LaunchMode::PostSettledReuse,
    })
    .await
}

#[wasm_bindgen]
pub async fn run_effect_launch(
    backend_name: String,
    start: String,
    layers: usize,
    shader_variants: usize,
    rest_frames: usize,
    span_secs: u32,
    launch_offset_ms: f64,
) -> Result<String, JsValue> {
    run_effect_launch_request(LaunchRequest {
        backend_name,
        start,
        spec: EffectLayersSpec {
            layers,
            shader_variants,
        },
        rest_frames,
        span_secs,
        launch_offset_ms,
        mode: LaunchMode::Timed,
    })
    .await
}

fn init_scrimmed_effect_shell(
    target: GpuTarget,
    spec: EffectLayersSpec,
    phys_size: (u32, u32),
    first_frame: FirstFrameMode,
    scrim: Rc<Cell<bool>>,
) -> AppShell<WgpuRenderer> {
    let mut renderer = WgpuRenderer::new(&[]);
    renderer.init_gpu(target);
    if first_frame == FirstFrameMode::AsyncWeb {
        renderer.begin_first_frame();
    }
    AppShell::new_with_size_and_density(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let show_scrim = scrim.get();
            UiBox(
                Modifier::empty().fill_max_size(),
                BoxSpec::default(),
                move || {
                    EffectLayersScreen(spec);
                    if show_scrim {
                        UiBox(
                            Modifier::empty()
                                .fill_max_size()
                                .background(Color(0.0, 0.0, 0.0, 0.1)),
                            BoxSpec::default(),
                            || {},
                        );
                    }
                },
            );
        },
        phys_size,
        (GPU_LOGICAL_WIDTH as f32, GPU_LOGICAL_HEIGHT as f32),
        DEFAULT_DENSITY,
    )
}

async fn run_effect_launch_request(request: LaunchRequest) -> Result<String, JsValue> {
    console_error_panic_hook::set_once();
    if request.span_secs == 0 {
        return Err(JsValue::from_str("span_secs must be at least 1"));
    }

    let (platform, backends) = parse_backend(&request.backend_name)?;
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("no browser window"))?;
    let phys_w = GPU_LOGICAL_WIDTH * DEFAULT_DENSITY_SCALE;
    let phys_h = GPU_LOGICAL_HEIGHT * DEFAULT_DENSITY_SCALE;
    let session = open_web_surface(&window, backends, phys_w, phys_h).await?;

    let is_webgl = session.adapter_info.backend == wgpu::Backend::Gl;
    let async_pipelines = !is_webgl && session.device.compile_pipelines_in_background();
    let spec = request.spec;
    let first_frame = if async_pipelines {
        FirstFrameMode::AsyncWeb
    } else {
        FirstFrameMode::Standard
    };
    let target = GpuTarget::on_adapter(
        &session.adapter,
        Arc::clone(&session.device),
        Arc::clone(&session.queue),
        session.format,
    );
    let scrim = Rc::new(Cell::new(false));
    let mut shell = if request.mode == LaunchMode::PostSettledReuse {
        init_scrimmed_effect_shell(
            target,
            spec,
            (phys_w, phys_h),
            first_frame,
            Rc::clone(&scrim),
        )
    } else {
        init_effect_shell(target, spec, (phys_w, phys_h), first_frame)
    };

    let rest_count = request.rest_frames.max(3);
    let mut tracker = LaunchTracker::new(request.span_secs, rest_count);
    let offset = request.launch_offset_ms.max(0.0);
    let span_elapsed_ms = run_web_span(
        &window,
        &session,
        &mut shell,
        &mut tracker,
        WebRunOptions {
            async_pipelines,
            rest_count,
            span_secs: request.span_secs,
            launch_offset_ms: offset,
            mode: request.mode,
        },
    )
    .await?;
    if request.mode == LaunchMode::PostSettledReuse {
        present_post_settled_reuse_frame(
            &window,
            &session,
            &mut shell,
            &mut tracker,
            &scrim,
            offset,
        )
        .await?;
    }
    let start = request.start;
    let layers = spec.layers;
    let shader_variants = spec.shader_variants;
    let span_secs = request.span_secs;

    let resting_gpu = tracker.memory.resting_retained_texture_bytes;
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
            span_secs,
            pid: 0,
        },
        span_elapsed_ms,
        // Browser and GPU process memory cannot be read from inside wasm; the host
        // runner fills peak and resting RSS across Chrome's full process tree.
        &FootprintSnapshot {
            resting_bytes: None,
            kernel_peak_bytes: None,
            source: "external",
            gpu_resting_override: Some(resting_gpu),
        },
        None,
    );
    Ok(report.to_json_line())
}
