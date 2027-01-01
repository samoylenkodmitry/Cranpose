#![expect(dead_code, reason = "each test binary uses a part of the support")]

use std::sync::PoisonError;

use cranpose_ui_graphics::DrawPlacement;
#[path = "support/ablated.rs"]
pub(crate) mod ablated;
#[path = "support/device.rs"]
pub(crate) mod device;
#[path = "support/heavy_page.rs"]
pub(crate) mod heavy_page;
#[path = "support/page_pair.rs"]
pub(crate) mod page_pair;
#[path = "support/striped_glass.rs"]
pub(crate) mod striped_glass;

use std::{
    ops::{Deref, DerefMut},
    sync::{Mutex, MutexGuard, mpsc},
    time::Duration,
};

use cranpose_app_shell::AppShell;
use cranpose_core::NodeId;
use cranpose_liquid::{GlassDeformation, GlassDynamics, GlassMorph};
use cranpose_render_common::{
    Renderer,
    graph::{
        CachePolicy, DrawCommandId, DrawPrimitiveNode, DrawRunNode, LayerNode, PrimitiveEntry,
        PrimitiveNode, PrimitivePhase, ProjectiveTransform, RenderNode,
    },
    text_fonts::DEFAULT_FONT_BYTES,
};
use cranpose_render_wgpu::{
    CancelReason, CapturedFrame, PresentOutcome, RenderStatsSnapshot, WgpuRenderer,
    WgpuRendererError,
};
use cranpose_ui::{
    AppContext, Color, Modifier, Size, composable,
    widgets::{Box, BoxSpec},
};
use cranpose_ui_graphics::{
    Brush, CornerRadii, DrawPrimitive, DrawScope, DrawScopeDefault, LiquidGlassRect,
    LiquidGlassSpec, Point, RUNTIME_SHADER_PRELUDE_WGSL, Rect, RenderEffect, RuntimeShader,
    SubstrateSpec, liquid_glass_effect,
};

pub(crate) static TEST_FONT: &[u8] = DEFAULT_FONT_BYTES;

pub(crate) use crate::shared_test_support::{
    draw_text_layout, moved_to, prepared_text, with_layout,
};

pub(crate) fn layer_node(
    node_id: Option<NodeId>,
    width: f32,
    height: f32,
    children: Vec<RenderNode>,
) -> LayerNode {
    LayerNode {
        node_id,
        size: Size::new(width, height),
        children,
        ..Default::default()
    }
}

static GPU_TEST_LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn gpu_test_lock() -> MutexGuard<'static, ()> {
    lock_gpu_test()
}

struct StderrWarnings;

impl log::Log for StderrWarnings {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            eprintln!("[{}] {}", record.level(), record.args());
        }
    }

    fn flush(&self) {}
}

static STDERR_WARNINGS: StderrWarnings = StderrWarnings;

/// Takes the GPU for one test.
pub(crate) fn lock_gpu_test() -> MutexGuard<'static, ()> {
    if log::set_logger(&STDERR_WARNINGS).is_ok() {
        log::set_max_level(log::LevelFilter::Warn);
    }
    GPU_TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) struct LockedRenderer {
    renderer: WgpuRenderer,
    app_context: std::rc::Rc<AppContext>,
    _lock: Option<MutexGuard<'static, ()>>,
}

fn with_app_context(
    mut renderer: WgpuRenderer,
    lock: Option<MutexGuard<'static, ()>>,
) -> LockedRenderer {
    let app_context = AppContext::new();
    renderer.attach_app_context_services(&app_context);
    LockedRenderer {
        renderer,
        app_context,
        _lock: lock,
    }
}

impl Deref for LockedRenderer {
    type Target = WgpuRenderer;

    fn deref(&self) -> &Self::Target {
        &self.renderer
    }
}

impl DerefMut for LockedRenderer {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.renderer
    }
}

impl LockedRenderer {
    pub(crate) fn beside_locked() -> Result<Self, String> {
        Ok(with_app_context(headless_renderer_beside_locked()?, None))
    }

    pub(crate) fn beside_locked_compiling_in_background() -> Result<Self, String> {
        Ok(with_app_context(
            compiling_renderer(device::Pipelines::Background)?,
            None,
        ))
    }

    // A renderer on a device of `adapter`, compiling as an app's renderer does.
    #[cfg_attr(
        not(all(target_os = "linux", feature = "backend-gles")),
        expect(
            dead_code,
            reason = "only the host GL context test builds on an adapter"
        )
    )]
    pub(crate) fn on_adapter(adapter: &wgpu::Adapter) -> Result<Self, String> {
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .map_err(|error| format!("device: {error}"))?;
        let mut renderer = WgpuRenderer::new(&[TEST_FONT]);
        renderer.init_gpu(cranpose_render_wgpu::GpuTarget::on_adapter(
            adapter,
            std::sync::Arc::new(device),
            std::sync::Arc::new(queue),
            wgpu::TextureFormat::Bgra8UnormSrgb,
        ));
        Ok(with_app_context(renderer, None))
    }

    // A renderer on `device` beside the others on it, as each window of a
    // desktop app draws on the app's one device.
    pub(crate) fn on_device(device: &device::HeadlessDevice) -> Self {
        let mut renderer = WgpuRenderer::new(&[TEST_FONT]);
        device.attach(
            &mut renderer,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            device::Pipelines::Inline,
        );
        with_app_context(renderer, None)
    }

    pub(crate) fn on_device_compiling_in_background(device: &device::HeadlessDevice) -> Self {
        let mut renderer = WgpuRenderer::new(&[TEST_FONT]);
        device.attach(
            &mut renderer,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            device::Pipelines::Background,
        );
        with_app_context(renderer, None)
    }

    pub(crate) fn compiling_in_background_beside_locked() -> Result<Self, String> {
        Ok(with_app_context(
            compiling_renderer(device::Pipelines::Background)?,
            None,
        ))
    }

    pub(crate) fn render_current_scene_to_texture(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<RenderStatsSnapshot, String> {
        self.app_context.enter(|| {
            let device = self
                .renderer
                .try_device()
                .ok_or_else(|| "renderer GPU device was not initialized".to_string())?;
            let (texture, view) = render_target(
                device,
                width,
                height,
                wgpu::TextureFormat::Bgra8UnormSrgb,
                wgpu::TextureUsages::RENDER_ATTACHMENT,
            );
            render_drawn(&mut self.renderer, &texture, &view)?;
            self.renderer
                .last_frame_stats()
                .ok_or_else(|| "renderer did not publish frame stats".to_string())
        })
    }

    // Draws the scene into `texture`, as a caller that hands in a texture of
    // its own does, and waits for nothing.
    pub(crate) fn render_into(
        &mut self,
        texture: &wgpu::Texture,
        view: &wgpu::TextureView,
    ) -> Result<PresentOutcome, String> {
        self.app_context.enter(|| {
            self.renderer
                .render(texture, view, texture.width(), texture.height())
                .map_err(|err| format!("{err:?}"))
        })
    }

    // Draws the scene whole into `texture`, as into a swapchain image handed
    // out cleared, and waits for nothing.
    pub(crate) fn draw_unpaced(
        &mut self,
        texture: &wgpu::Texture,
        view: &wgpu::TextureView,
    ) -> Result<(PresentOutcome, RenderStatsSnapshot), String> {
        self.draw_image(texture, view, (0, 1, false))
    }

    // Draws the scene into `texture`, the swapchain image `index` of
    // `images`, which holds the frame drawn into it last when `kept`, and
    // waits for nothing.
    pub(crate) fn draw_image(
        &mut self,
        texture: &wgpu::Texture,
        view: &wgpu::TextureView,
        (index, images, kept): (u32, u32, bool),
    ) -> Result<(PresentOutcome, RenderStatsSnapshot), String> {
        self.app_context.enter(|| {
            let outcome = self
                .renderer
                .render_swapchain_image_for_tests(texture, view, index, images, kept)
                .map_err(|err| format!("{err:?}"))?;
            let stats = self
                .renderer
                .last_frame_stats()
                .ok_or_else(|| "renderer did not publish frame stats".to_string())?;
            Ok((outcome, stats))
        })
    }

    pub(crate) fn display_into(
        &mut self,
        texture: &wgpu::Texture,
        view: &wgpu::TextureView,
    ) -> Result<(RenderStatsSnapshot, Vec<u8>), String> {
        self.app_context.enter(|| {
            render_drawn(&mut self.renderer, texture, view)?;
            let stats = self
                .renderer
                .last_frame_stats()
                .ok_or_else(|| "renderer did not publish frame stats".to_string())?;
            let device = self.renderer.try_device().ok_or("no device")?;
            let queue = self.renderer.try_queue_for_tests().ok_or("no queue")?;
            Ok((stats, read_texture(device, queue, texture)))
        })
    }

    pub(crate) fn capture_frame(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<CapturedFrame, String> {
        self.app_context.enter(|| {
            self.renderer
                .capture_frame(width, height)
                .map_err(|err| format!("{err:?}"))
        })
    }

    pub(crate) fn capture_frame_with_scale(
        &mut self,
        width: u32,
        height: u32,
        root_scale: f32,
    ) -> Result<CapturedFrame, String> {
        self.app_context.enter(|| {
            self.renderer
                .capture_frame_with_scale(width, height, root_scale)
                .map_err(|err| format!("{err:?}"))
        })
    }

    pub(crate) fn last_frame_stats(&self) -> Option<RenderStatsSnapshot> {
        self.app_context.enter(|| self.renderer.last_frame_stats())
    }
}

pub(crate) fn headless_renderer() -> Result<LockedRenderer, String> {
    headless_renderer_with_limits(wgpu::Limits::default())
}

pub(crate) fn headless_renderer_compiling_in_background() -> Result<LockedRenderer, String> {
    let lock = lock_gpu_test();
    Ok(with_app_context(
        compiling_renderer(device::Pipelines::Background)?,
        Some(lock),
    ))
}

pub(crate) fn headless_renderer_parts_compiling_in_background()
-> Result<(MutexGuard<'static, ()>, WgpuRenderer), String> {
    let lock = lock_gpu_test();
    Ok((lock, compiling_renderer(device::Pipelines::Background)?))
}

// A renderer whose pipelines compile in the background, as an app's do,
// displaying frames of `format`.
pub(crate) fn headless_renderer_compiling_in_background_for_beside_locked(
    format: wgpu::TextureFormat,
) -> Result<WgpuRenderer, String> {
    create_headless_renderer_configured(
        format,
        wgpu::Limits::default(),
        wgpu::Backends::all(),
        device::Pipelines::Background,
    )
}

pub(crate) fn headless_renderer_parts_compiling_in_background_for(
    format: wgpu::TextureFormat,
) -> Result<(MutexGuard<'static, ()>, WgpuRenderer), String> {
    let lock = lock_gpu_test();
    let renderer = headless_renderer_compiling_in_background_for_beside_locked(format)?;
    Ok((lock, renderer))
}

// A renderer drawing to `format` as a browser's WebGPU page does before its
// browser compiles in the background: shape draws take the universal
// pipeline, and every other pipeline builds where it is first needed.
pub(crate) fn browser_renderer_compiling_in_background() -> Result<LockedRenderer, String> {
    let lock = lock_gpu_test();
    let device = device::HeadlessDevice::request(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        "Browser Async Render Contract Test Device",
    )?;
    let mut renderer = WgpuRenderer::new(&[TEST_FONT]);
    device.into_browser().attach(
        &mut renderer,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        device::Pipelines::Background,
    );
    Ok(with_app_context(renderer, Some(lock)))
}

pub(crate) fn browser_renderer() -> Result<LockedRenderer, String> {
    let (lock, renderer) = browser_renderer_parts_for(wgpu::TextureFormat::Bgra8UnormSrgb)?;
    Ok(with_app_context(renderer, Some(lock)))
}

pub(crate) fn browser_renderer_parts_for(
    format: wgpu::TextureFormat,
) -> Result<(MutexGuard<'static, ()>, WgpuRenderer), String> {
    let lock = lock_gpu_test();
    let device = device::HeadlessDevice::request(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        "Browser Render Contract Test Device",
    )?;
    let mut renderer = WgpuRenderer::new(&[TEST_FONT]);
    device
        .into_browser()
        .attach(&mut renderer, format, device::Pipelines::Inline);
    Ok((lock, renderer))
}

pub(crate) fn headless_renderer_with_display_format(
    format: wgpu::TextureFormat,
) -> Result<LockedRenderer, String> {
    let (lock, renderer) = headless_renderer_parts_with_display_format(format)?;
    Ok(with_app_context(renderer, Some(lock)))
}

pub(crate) fn headless_renderer_with_limits(
    limits: wgpu::Limits,
) -> Result<LockedRenderer, String> {
    headless_renderer_configured(limits, wgpu::Backends::all(), device::Pipelines::Inline)
}

pub(crate) fn headless_renderer_configured(
    limits: wgpu::Limits,
    backends: wgpu::Backends,
    pipelines: device::Pipelines,
) -> Result<LockedRenderer, String> {
    let lock = lock_gpu_test();
    let renderer = create_headless_renderer_configured(
        wgpu::TextureFormat::Bgra8UnormSrgb,
        limits,
        backends,
        pipelines,
    )?;
    Ok(with_app_context(renderer, Some(lock)))
}

pub(crate) fn renders_copy_free() -> bool {
    device::headless_adapter(wgpu::Backends::all()).is_ok_and(|adapter| {
        adapter.get_info().backend == wgpu::Backend::Metal
            && cranpose_render_wgpu::optional_device_features(&adapter)
                .contains(wgpu::Features::MAPPABLE_PRIMARY_BUFFERS)
    })
}

pub(crate) fn is_vulkan() -> bool {
    device::headless_adapter(wgpu::Backends::all())
        .is_ok_and(|adapter| adapter.get_info().backend == wgpu::Backend::Vulkan)
}

pub(crate) fn headless_renderer_copying_uploads() -> Result<LockedRenderer, String> {
    let lock = lock_gpu_test();
    Ok(with_app_context(
        inline_renderer(&copying_upload_device()?),
        Some(lock),
    ))
}

pub(crate) fn headless_renderer_parts_copying_uploads()
-> Result<(MutexGuard<'static, ()>, WgpuRenderer), String> {
    let lock = lock_gpu_test();
    Ok((lock, inline_renderer(&copying_upload_device()?)))
}

fn copying_upload_device() -> Result<device::HeadlessDevice, String> {
    device::HeadlessDevice::request_without_features(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        "Copied Upload Test Device",
        wgpu::Features::MAPPABLE_PRIMARY_BUFFERS,
    )
}

pub(crate) fn headless_renderer_without(
    flags: wgpu::DownlevelFlags,
) -> Result<LockedRenderer, String> {
    let lock = lock_gpu_test();
    let device = device::HeadlessDevice::request(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        "Downlevel Path Test Device",
    )?
    .without(flags);
    Ok(with_app_context(inline_renderer(&device), Some(lock)))
}

/// A renderer on `device` compiling every pipeline where first needed.
fn inline_renderer(device: &device::HeadlessDevice) -> WgpuRenderer {
    let mut renderer = WgpuRenderer::new(&[TEST_FONT]);
    device.attach(
        &mut renderer,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        device::Pipelines::Inline,
    );
    renderer
}

pub(crate) fn headless_renderer_unencoded() -> Result<LockedRenderer, String> {
    let lock = lock_gpu_test();
    let renderer = create_headless_renderer_with_format(wgpu::TextureFormat::Bgra8Unorm)?;
    Ok(with_app_context(renderer, Some(lock)))
}

pub(crate) fn headless_renderer_parts() -> Result<(MutexGuard<'static, ()>, WgpuRenderer), String> {
    let lock = lock_gpu_test();
    let renderer = create_headless_renderer()?;
    Ok((lock, renderer))
}

pub(crate) fn headless_renderer_parts_without_storage()
-> Result<(MutexGuard<'static, ()>, WgpuRenderer), String> {
    let lock = lock_gpu_test();
    let renderer = create_headless_renderer_configured(
        wgpu::TextureFormat::Bgra8UnormSrgb,
        wgpu::Limits {
            max_storage_buffers_per_shader_stage: 0,
            ..wgpu::Limits::default()
        },
        wgpu::Backends::all(),
        device::Pipelines::Inline,
    )?;
    Ok((lock, renderer))
}

pub(crate) fn headless_renderer_parts_with_display_format(
    format: wgpu::TextureFormat,
) -> Result<(MutexGuard<'static, ()>, WgpuRenderer), String> {
    let lock = lock_gpu_test();
    let renderer = create_headless_renderer_with_format(format)?;
    Ok((lock, renderer))
}

pub(crate) fn headless_renderer_pair_on_shared_device(
    format: wgpu::TextureFormat,
) -> Result<(MutexGuard<'static, ()>, WgpuRenderer, WgpuRenderer), String> {
    let lock = lock_gpu_test();
    let device = device::HeadlessDevice::request(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        "Shared Device Dual-Renderer Test",
    )?;
    let mut first = WgpuRenderer::new(&[TEST_FONT]);
    let mut second = WgpuRenderer::new(&[TEST_FONT]);
    device.attach(&mut first, format, device::Pipelines::Inline);
    device.attach(&mut second, format, device::Pipelines::Inline);
    Ok((lock, first, second))
}

pub(crate) struct GpuPassTimingGuard;

impl GpuPassTimingGuard {
    pub(crate) fn set() -> Self {
        cranpose_core::debug_toggles::set_debug_toggle("CRANPOSE_GPU_PASS_TIMING", Some("1"));
        Self
    }
}

impl Drop for GpuPassTimingGuard {
    fn drop(&mut self) {
        cranpose_core::debug_toggles::set_debug_toggle("CRANPOSE_GPU_PASS_TIMING", None);
    }
}

pub(crate) fn reinit_gpu(renderer: &mut LockedRenderer) -> Result<(), String> {
    device::HeadlessDevice::request(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        "Replacement Contract Test Device",
    )?
    .attach(
        renderer,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        device::Pipelines::Background,
    );
    Ok(())
}

pub(crate) fn headless_renderer_parts_unencoded()
-> Result<(MutexGuard<'static, ()>, WgpuRenderer), String> {
    let lock = lock_gpu_test();
    let renderer = create_headless_renderer_with_format(wgpu::TextureFormat::Bgra8Unorm)?;
    Ok((lock, renderer))
}

pub(crate) fn headless_renderer_beside_locked() -> Result<WgpuRenderer, String> {
    let device = device::HeadlessDevice::request(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        "Reference Render Contract Test Device",
    )?;
    let mut renderer = WgpuRenderer::new(&[TEST_FONT]);
    device.attach(
        &mut renderer,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        device::Pipelines::Inline,
    );
    Ok(renderer)
}

pub(crate) fn compiling_renderer(pipelines: device::Pipelines) -> Result<WgpuRenderer, String> {
    create_headless_renderer_configured(
        wgpu::TextureFormat::Bgra8UnormSrgb,
        wgpu::Limits::default(),
        wgpu::Backends::all(),
        pipelines,
    )
}

fn create_headless_renderer() -> Result<WgpuRenderer, String> {
    create_headless_renderer_with_format(wgpu::TextureFormat::Bgra8UnormSrgb)
}

fn create_headless_renderer_with_format(
    surface_format: wgpu::TextureFormat,
) -> Result<WgpuRenderer, String> {
    create_headless_renderer_with_format_and_limits(surface_format, wgpu::Limits::default())
}

fn create_headless_renderer_with_format_and_limits(
    surface_format: wgpu::TextureFormat,
    limits: wgpu::Limits,
) -> Result<WgpuRenderer, String> {
    create_headless_renderer_configured(
        surface_format,
        limits,
        wgpu::Backends::all(),
        device::Pipelines::Inline,
    )
}

fn create_headless_renderer_configured(
    surface_format: wgpu::TextureFormat,
    limits: wgpu::Limits,
    backends: wgpu::Backends,
    pipelines: device::Pipelines,
) -> Result<WgpuRenderer, String> {
    let device =
        device::HeadlessDevice::request(backends, limits, "Shared Render Contract Test Device")?;
    let mut renderer = WgpuRenderer::new(&[TEST_FONT]);
    device.attach(&mut renderer, surface_format, pipelines);
    Ok(renderer)
}

pub(crate) mod page {
    pub(crate) use cranpose_ui::{
        Color, Modifier, RenderEffect, TextStyle, composable,
        widgets::{Box, BoxSpec, Text},
    };

    pub(crate) use super::{FramePage, rect_modifier};
}

#[expect(unused_imports, reason = "each test binary uses a part of the support")]
pub(crate) mod graph {
    pub(crate) use cranpose_render_common::{
        Renderer,
        graph::{LayerNode, RenderNode},
    };
    pub(crate) use cranpose_ui_graphics::{
        Brush, Color, CornerRadii, DrawScope, DrawScopeDefault, Point, Rect, Stroke, TileMode,
    };

    pub(crate) use super::draw_run_graph;
}

pub(crate) fn draw_run_graph(size: u32, scope: DrawScopeDefault<'_>) -> LayerNode {
    use cranpose_render_common::graph::{DrawRunNode, PrimitivePhase};
    use cranpose_ui_graphics::DrawScope;
    layer_node(
        None,
        size as f32,
        size as f32,
        vec![RenderNode::DrawRun(DrawRunNode::new(
            PrimitivePhase::BeforeChildren,
            scope.into_primitives(),
        ))],
    )
}

// Draws a frame with `draw` as a surface's loop does: while the renderer
// defers it for the GPU running behind, waits for the GPU and draws it again.
// A frame that ends neither presented nor unchanged is an error.
pub(crate) fn draw_settled(
    renderer: &mut WgpuRenderer,
    mut draw: impl FnMut(&mut WgpuRenderer) -> Result<PresentOutcome, WgpuRendererError>,
) -> Result<(), String> {
    loop {
        match draw(renderer).map_err(|err| format!("{err:?}"))? {
            PresentOutcome::Presented | PresentOutcome::Unchanged => return Ok(()),
            PresentOutcome::Cancelled(CancelReason::UploadsBehind) => {
                let device = renderer.try_device().ok_or("no device")?;
                drop(device.poll(wgpu::PollType::wait_indefinitely()));
            }
            other => return Err(format!("the frame ended {other:?}")),
        }
    }
}

// Draws the scene into `texture` as a caller of `WgpuRenderer::render` does.
pub(crate) fn swapchain_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    render_target(
        device,
        width,
        height,
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::TEXTURE_BINDING,
    )
}

pub(crate) fn render_drawn(
    renderer: &mut WgpuRenderer,
    texture: &wgpu::Texture,
    view: &wgpu::TextureView,
) -> Result<(), String> {
    draw_settled(renderer, |renderer| {
        renderer.render(texture, view, texture.width(), texture.height())
    })
}

pub(crate) fn read_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
) -> Vec<u8> {
    let width = texture.width();
    let height = texture.height();
    let bytes_per_texel = texture
        .format()
        .block_copy_size(None)
        .expect("an uncompressed colour format");
    let unpadded = width * bytes_per_texel;
    let padded = unpadded.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test readback"),
        size: u64::from(padded) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    let submission = queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    let (tx, rx) = mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = tx.send(result);
    });
    let _ = device.poll(wgpu::PollType::Wait {
        submission_index: submission,
        timeout: None,
    });
    rx.recv_timeout(Duration::from_secs(3))
        .expect("readback timed out")
        .expect("readback map failed");
    let mapped = slice.get_mapped_range().expect("mapped readback");
    let mut pixels = Vec::with_capacity((unpadded * height) as usize);
    for row in 0..height as usize {
        let start = row * padded as usize;
        pixels.extend_from_slice(&mapped[start..start + unpadded as usize]);
    }
    pixels
}

pub(crate) fn render_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&cranpose_render_wgpu::texture_2d_descriptor(
        Some("Test Render Target"),
        (width, height),
        format,
        usage,
    ));
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

pub(crate) fn app_shell_for(
    page: fn(),
    width: u32,
    height: u32,
    display_format: wgpu::TextureFormat,
    configure: impl FnOnce(&mut WgpuRenderer),
) -> Option<(MutexGuard<'static, ()>, AppShell<WgpuRenderer>)> {
    let parts = headless_renderer_parts_with_display_format(display_format);
    app_shell_on(parts, (page, width, height), configure)
}

// The shell of `page` on a device with no more than `limits`.
pub(crate) fn app_shell_with_limits(
    page: fn(),
    width: u32,
    height: u32,
    limits: wgpu::Limits,
) -> Option<(MutexGuard<'static, ()>, AppShell<WgpuRenderer>)> {
    let lock = lock_gpu_test();
    let renderer = create_headless_renderer_configured(
        wgpu::TextureFormat::Bgra8UnormSrgb,
        limits,
        wgpu::Backends::all(),
        device::Pipelines::Inline,
    );
    app_shell_on(
        renderer.map(|renderer| (lock, renderer)),
        (page, width, height),
        |_| {},
    )
}

fn app_shell_on(
    parts: Result<(MutexGuard<'static, ()>, WgpuRenderer), String>,
    (page, width, height): (fn(), u32, u32),
    configure: impl FnOnce(&mut WgpuRenderer),
) -> Option<(MutexGuard<'static, ()>, AppShell<WgpuRenderer>)> {
    let (lock, mut renderer) = match parts {
        Ok(parts) => parts,
        Err(err) => {
            eprintln!("skipping (headless WGPU init failed): {err}");
            return None;
        }
    };
    configure(&mut renderer);
    let root_key = cranpose_core::location_key(file!(), line!(), column!());
    let mut shell = AppShell::new(renderer, root_key, page);
    shell.set_viewport(width as f32, height as f32);
    shell.set_buffer_size(width, height);
    shell.update();
    shell.update();
    Some((lock, shell))
}

pub(crate) fn update_and_capture(
    shell: &mut AppShell<WgpuRenderer>,
    width: u32,
    height: u32,
) -> (RenderStatsSnapshot, CapturedFrame) {
    shell.update();
    let frame = shell
        .renderer()
        .capture_frame(width, height)
        .expect("frame capture should succeed");
    let stats = shell.renderer().last_frame_stats().expect("frame stats");
    (stats, frame)
}

pub(crate) fn morphing_lens_dynamics(
    node: Rect,
    primary: (f32, f32, f32, f32, f32),
) -> GlassDynamics {
    GlassDynamics {
        activity: Some(1.0),
        morph: Some(GlassMorph {
            node_size: (node.width, node.height),
            primary,
            shapes: Vec::new(),
            glue: 0.0,
            wobble_amplitude: 1.0,
            wobble_phase: 0.4,
            bulge_amplitude: 2.0,
            bulge_direction: 0.7,
            ellipse_blend: 0.5,
            capsule_smoothing_dp: 0.0,
            deformation: Some(GlassDeformation::incompressible((1.0, 0.0), 1.05)),
            zoom_anchor: (0.0, 0.0),
            tail: None,
        }),
        ..Default::default()
    }
}

pub(crate) fn warm_app_frame(
    page: fn(),
    width: u32,
    height: u32,
) -> Option<(CapturedFrame, RenderStatsSnapshot)> {
    warm_app_frame_toggled(page, width, height, None)
}

// The debug toggle `toggle` names is on only while the GPU lock is held:
// toggles are process-wide, and another test drawing meanwhile would read it.
pub(crate) fn warm_app_frame_toggled(
    page: fn(),
    width: u32,
    height: u32,
    toggle: Option<&'static str>,
) -> Option<(CapturedFrame, RenderStatsSnapshot)> {
    let (_lock, mut shell) = app_shell_for(
        page,
        width,
        height,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        |_| {
            if let Some(toggle) = toggle {
                cranpose_core::debug_toggles::set_debug_toggle(toggle, Some("1"));
            }
        },
    )?;
    let frame = warm_shell_frame(&mut shell, width, height);
    if let Some(toggle) = toggle {
        cranpose_core::debug_toggles::set_debug_toggle(toggle, None);
    }
    Some(frame)
}

pub(crate) fn warm_shell_frame(
    shell: &mut AppShell<WgpuRenderer>,
    width: u32,
    height: u32,
) -> (CapturedFrame, RenderStatsSnapshot) {
    shell
        .renderer()
        .capture_frame(width, height)
        .expect("warm-up capture should succeed");
    let frame = shell
        .renderer()
        .capture_frame(width, height)
        .expect("frame capture should succeed");
    assert_eq!(shell.renderer().device_error_count_for_tests(), 0);
    let stats = shell
        .renderer()
        .last_frame_stats()
        .expect("the capture recorded frame stats");
    (frame, stats)
}

pub(crate) const WRITE_GOLDENS_ENV: &str = "CRANPOSE_WRITE_GOLDENS";
/// Goldens are compared under the strict 1% small-diff bound across every
/// backend; backends whose 8-bit ROP rounding differs across larger areas carry
/// their own golden fixture rather than loosening this bound.
const GOLDEN_MAX_SMALL_DIFF_FRACTION: f64 = 0.01;
const GOLDEN_SMALL_DIFF: u8 = 2;

pub(crate) fn write_png(path: &std::path::Path, width: u32, height: u32, pixels: &[u8]) {
    let file = std::fs::File::create(path).expect("fixture file");
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("png header");
    writer.write_image_data(pixels).expect("png data");
}

pub(crate) fn read_png(path: &std::path::Path) -> (u32, u32, Vec<u8>) {
    let file = std::fs::File::open(path)
        .unwrap_or_else(|err| panic!("missing golden {}: {err}", path.display()));
    let decoder = png::Decoder::new(std::io::BufReader::new(file));
    let mut reader = decoder.read_info().expect("png info");
    let mut buffer = vec![0; reader.output_buffer_size().expect("png size")];
    let info = reader.next_frame(&mut buffer).expect("png frame");
    buffer.truncate(info.buffer_size());
    (info.width, info.height, buffer)
}

pub(crate) fn check_golden(
    name: &str,
    path: &std::path::Path,
    (width, height): (u32, u32),
    pixels: &[u8],
    what: &str,
) {
    if std::env::var_os(WRITE_GOLDENS_ENV).is_some() {
        write_png(path, width, height, pixels);
        eprintln!("{name}: wrote {}", path.display());
        return;
    }
    let (golden_width, golden_height, golden) = read_png(path);
    assert_eq!(
        (golden_width, golden_height),
        (width, height),
        "{name}: golden size"
    );
    let mut small = 0usize;
    let mut large = 0usize;
    let mut worst = 0u8;
    for (a, b) in pixels.iter().zip(&golden) {
        let diff = a.abs_diff(*b);
        worst = worst.max(diff);
        if diff > GOLDEN_SMALL_DIFF {
            large += 1;
        } else if diff > 0 {
            small += 1;
        }
    }
    let small_fraction = small as f64 / pixels.len() as f64;
    eprintln!("{name}: small {small} ({small_fraction:.4}) large {large} worst {worst}");
    assert!(
        large == 0 && small_fraction <= GOLDEN_MAX_SMALL_DIFF_FRACTION,
        "{name}: {large} bytes differ by more than {GOLDEN_SMALL_DIFF} (worst {worst}) and {small} \
         by less ({small_fraction:.4} of the image, bound {GOLDEN_MAX_SMALL_DIFF_FRACTION}); {what}"
    );
}

pub(crate) fn differing_pixels(
    width: u32,
    a: &[u8],
    b: &[u8],
) -> Vec<(usize, usize, [u8; 4], [u8; 4])> {
    pixels_differing_beyond(width, a, b, 0)
}

pub(crate) fn pixels_differing_beyond(
    width: u32,
    a: &[u8],
    b: &[u8],
    tolerance: u8,
) -> Vec<(usize, usize, [u8; 4], [u8; 4])> {
    assert_eq!(a.len(), b.len(), "frames of different sizes");
    a.as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .enumerate()
        .filter(|(_, (a, b))| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > tolerance))
        .map(|(index, (a, b))| (index % width as usize, index / width as usize, *a, *b))
        .collect()
}

pub(crate) fn describe_differing(differing: &[(usize, usize, [u8; 4], [u8; 4])]) -> String {
    let bbox = differing
        .iter()
        .fold((usize::MAX, usize::MAX, 0, 0), |b, (x, y, _, _)| {
            (b.0.min(*x), b.1.min(*y), b.2.max(*x), b.3.max(*y))
        });
    format!(
        "{} pixels; bbox x {}..={} y {}..={}; first {:?}",
        differing.len(),
        bbox.0,
        bbox.2,
        bbox.1,
        bbox.3,
        &differing[..differing.len().min(6)]
    )
}

pub(crate) fn stable_capture(
    renderer: &mut LockedRenderer,
    graph: &LayerNode,
    size: u32,
) -> Vec<u8> {
    let mut passes = Vec::new();
    for _ in 0..3 {
        renderer.scene_mut().describe(graph);
        let captured = renderer
            .capture_frame(size, size)
            .unwrap_or_else(|err| panic!("capture failed: {err:?}"));
        assert_eq!((captured.width, captured.height), (size, size));
        passes.push(captured.pixels);
    }
    assert_eq!(
        passes[1], passes[2],
        "same-graph control passes must be byte-stable before the cross-arm compare"
    );
    passes.pop().expect("three captures")
}
pub(crate) fn striped_page(width: u32, height: u32) -> Vec<RenderNode> {
    let mut nodes = vec![solid_rect(
        Rect {
            x: 0.0,
            y: 0.0,
            width: width as f32,
            height: height as f32,
        },
        Color::from_rgb_u8(24, 28, 40),
    )];
    for index in 0..width.div_ceil(8) {
        let color = match index % 3 {
            0 => Color::from_rgb_u8(230, 90, 60),
            1 => Color::from_rgb_u8(70, 200, 120),
            _ => Color::from_rgb_u8(80, 110, 240),
        };
        nodes.push(solid_rect(
            Rect {
                x: index as f32 * 8.0,
                y: 0.0,
                width: 4.0,
                height: height as f32,
            },
            color,
        ));
    }
    for index in 0..height.div_ceil(10) {
        nodes.push(solid_rect(
            Rect {
                x: 0.0,
                y: index as f32 * 10.0 + 3.0,
                width: width as f32,
                height: 3.0,
            },
            Color::from_rgb_u8(245, 225, 90),
        ));
    }
    nodes
}
#[derive(Clone, Copy)]
pub(crate) enum SubstrateProbeRead {
    BlockTexel,
    Held,
}

pub(crate) fn substrate_probe(spec: SubstrateSpec, read: SubstrateProbeRead) -> RenderEffect {
    let uv = match read {
        SubstrateProbeRead::BlockTexel => {
            "(substrate.xy + floor(input.uv * substrate.zw) + vec2<f32>(0.5)) / dims"
        }
        SubstrateProbeRead::Held => {
            "(substrate.xy + clamp(input.uv, 0.5 / substrate.zw, vec2<f32>(1.0) - 0.5 / substrate.zw) * substrate.zw) / dims"
        }
    };
    let mut shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}\n@fragment\nfn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{\n    let substrate = u[58u];\n    if (substrate.z < 0.5) {{\n        return vec4<f32>(1.0, 0.0, 1.0, 1.0);\n    }}\n    let dims = vec2<f32>(textureDimensions(input_texture));\n    let uv = {uv};\n    return vec4<f32>(textureSampleLevel(input_texture, input_sampler, uv, 0.0).rgb, 1.0);\n}}\n",
    ));
    shader.set_batched_source(true);
    shader.set_substrates(&[spec]);
    RenderEffect::runtime_shader(shader)
}

pub(crate) fn page_graph(width: u32, height: u32, children: Vec<RenderNode>) -> LayerNode {
    layer_node(None, width as f32, height as f32, children)
}

pub(crate) fn shader_probe_graph(bounds: Rect, shader: RuntimeShader) -> LayerNode {
    moved_to(
        Point::new(bounds.x, bounds.y),
        LayerNode {
            size: bounds.size(),
            graphics_layer: cranpose_ui_graphics::GraphicsLayer {
                render_effect: Some(RenderEffect::runtime_shader(shader)),
                ..Default::default()
            }
            .into(),
            children: vec![solid_rect(bounds, Color::WHITE)],
            ..Default::default()
        },
    )
}

pub(crate) mod clip_band {
    use cranpose_render_common::layer_transform::layer_transform_to_parent;
    use cranpose_ui_graphics::GraphicsLayer;

    use super::{LayerNode, Point, ProjectiveTransform, Rect, RenderNode, Size, page_graph};

    pub(crate) const FRAME: u32 = 200;
    pub(crate) const CLIP_TOP: usize = 80;
    pub(crate) const CHILD: Rect = Rect {
        x: 0.0,
        y: 0.0,
        width: 120.0,
        height: 120.0,
    };

    pub(crate) fn page(
        layer: GraphicsLayer,
        placement: Point,
        children: Vec<RenderNode>,
    ) -> LayerNode {
        let child = LayerNode {
            size: CHILD.size(),
            layer_bounds: Some(CHILD),
            transform_to_parent: layer_transform_to_parent(CHILD, placement, &layer),
            graphics_layer: layer.into(),
            children,
            ..Default::default()
        };
        let band = LayerNode {
            size: Size::new(FRAME as f32, FRAME as f32 - CLIP_TOP as f32),
            transform_to_parent: ProjectiveTransform::translation(0.0, CLIP_TOP as f32),
            graphics_layer: GraphicsLayer {
                clip: true,
                ..GraphicsLayer::default()
            }
            .into(),
            children: vec![RenderNode::Layer(Box::new(child))],
            ..Default::default()
        };
        page_graph(FRAME, FRAME, vec![RenderNode::Layer(Box::new(band))])
    }

    pub(crate) fn red_pixels(pixels: &[u8]) -> (usize, usize) {
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(_, px)| px[0] > 160 && px[1] < 90 && px[2] < 90)
            .fold((0, 0), |(above, inside), (index, _)| {
                if (index / FRAME as usize) < CLIP_TOP {
                    (above + 1, inside)
                } else {
                    (above, inside + 1)
                }
            })
    }
}

pub(crate) fn capture_graph(
    renderer: &mut LockedRenderer,
    graph: &LayerNode,
    width: u32,
    height: u32,
) -> CapturedFrame {
    capture_graph_with_scale(renderer, graph, width, height, 1.0)
}

pub(crate) fn capture_waits(
    renderer: &mut LockedRenderer,
    graph: &LayerNode,
    width: u32,
    height: u32,
) -> (RenderStatsSnapshot, u64) {
    let (_, stats, waits) = capture_with_waits(renderer, graph, width, height);
    (stats, waits)
}

pub(crate) fn capture_with_waits(
    renderer: &mut LockedRenderer,
    graph: &LayerNode,
    width: u32,
    height: u32,
) -> (CapturedFrame, RenderStatsSnapshot, u64) {
    let before = cranpose_render_wgpu::pipelines_created();
    let frame = capture_graph(renderer, graph, width, height);
    let stats = renderer.last_frame_stats().expect("frame statistics");
    let built = cranpose_render_wgpu::pipelines_created() - before;
    let waits = built
        + u64::from(stats.placeholder_draws)
        + u64::from(stats.shape_pipeline_fallback_draws)
        + u64::from(stats.instant_draws);
    (frame, stats, waits)
}

pub(crate) fn capture_drawn(
    renderer: &mut LockedRenderer,
    graph: &LayerNode,
    width: u32,
    height: u32,
) -> (CapturedFrame, RenderStatsSnapshot) {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let frame = capture_graph(renderer, graph, width, height);
        let stats = renderer.last_frame_stats().expect("frame statistics");
        if stats.placeholder_draws == 0 && stats.instant_draws == 0 {
            return (frame, stats);
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the effects' pipelines never landed"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(crate) fn capture_graph_with_scale(
    renderer: &mut LockedRenderer,
    graph: &LayerNode,
    width: u32,
    height: u32,
    root_scale: f32,
) -> CapturedFrame {
    renderer.scene_mut().describe(graph);
    renderer
        .capture_frame_with_scale(width, height, root_scale)
        .expect("capture should succeed")
}

pub(crate) fn region_pixels(frame: &CapturedFrame, region: Rect) -> Vec<u8> {
    let left = region.x as u32;
    let top = region.y as u32;
    let width = region.width as u32;
    let height = region.height as u32;
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    for y in top..top + height {
        let start = ((y * frame.width + left) * 4) as usize;
        out.extend_from_slice(&frame.pixels[start..start + (width * 4) as usize]);
    }
    out
}

// Waits `wait` without drawing, as an app's loop waits for the time its
// renderer names.
#[expect(
    clippy::disallowed_methods,
    reason = "test helper that waits for the renderer's own frame pacing interval"
)]
pub(crate) fn pause(wait: Duration) {
    std::thread::sleep(wait);
}

// Whether the picture is not final yet. A pipeline that a thread builds may land
// at any time: it ends the wait and asks for a frame. So the wait is read first.
pub(crate) fn unfinished(renderer: &WgpuRenderer) -> bool {
    renderer.awaits_pipelines() || renderer.needs_frame_warmup()
}

// Shows the drawn scene again until the renderer asks for no more frames, as
// an idle window does while the GPU answers its kept-pixel read-backs. The
// answer takes as long as the machine is busy, so only the deadline bounds it.
pub(crate) fn rest_shown(renderer: &mut LockedRenderer, width: u32, height: u32) {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while renderer.needs_frame_warmup() {
        assert!(
            renderer.shows_scene(width, height),
            "an unchanged scene stays shown while its kept-pixel read-backs advance"
        );
        assert!(
            std::time::Instant::now() < deadline,
            "kept-pixel read-backs settle across unchanged frames"
        );
        pause(Duration::from_millis(5));
    }
}

// A launch with no record builds its stand-ins, its text pipeline and its
// solid rect pipeline as it starts. Once they land and the renderer rests,
// its startup workers exit, and its compiler holds no live worker and no job.
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
pub(crate) fn settle_startup_warm_ups(renderer: &mut WgpuRenderer) {
    wait_for_background_compiler_idle();
    renderer.trim();
    assert!(
        compiler_lets_go_within(Duration::from_secs(5), |threads| threads == 0),
        "a resting renderer's startup workers exit"
    );
}

// Whether the background compiler lets go within `wait`: no parsed shader
// module is left, and the compiler threads left alive pass `threads_left`.
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
pub(crate) fn compiler_lets_go_within(
    wait: Duration,
    threads_left: impl Fn(usize) -> bool,
) -> bool {
    let deadline = std::time::Instant::now() + wait;
    loop {
        if !cranpose_render_wgpu::parsed_shaders_held()
            && threads_left(cranpose_render_wgpu::background_compile_threads())
        {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        pause(Duration::from_millis(5));
    }
}

pub(crate) fn wait_for_background_compiler_idle() {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let mut seen = cranpose_render_wgpu::pipelines_created_off_frame();
    let mut quiet_since = std::time::Instant::now();
    loop {
        let pending = cranpose_render_wgpu::background_compiles_in_flight();
        let now = cranpose_render_wgpu::pipelines_created_off_frame();
        if pending > 0 || now != seen {
            seen = now;
            quiet_since = std::time::Instant::now();
        } else if quiet_since.elapsed() >= Duration::from_millis(100) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the background compiler never went idle"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub(crate) fn capture_settled(
    renderer: &mut LockedRenderer,
    mut capture: impl FnMut(&mut LockedRenderer) -> CapturedFrame,
) -> CapturedFrame {
    settle(|| {
        let captured = capture(renderer);
        let stats = renderer.last_frame_stats().expect("frame statistics");
        (stats, captured)
    })
}

pub(crate) fn settle<T>(mut frame: impl FnMut() -> (RenderStatsSnapshot, T)) -> T {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let (stats, captured) = frame();
        if stats.pipelines_settled() {
            return captured;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "specialization did not finish: {stats:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(crate) fn prime_mesh_fallback(renderer: &mut LockedRenderer, size: u32) {
    let primer = page_graph(
        size,
        size,
        vec![solid_rect(
            Rect {
                x: 0.0,
                y: 0.0,
                width: 4.0,
                height: 4.0,
            },
            Color::BLACK,
        )],
    );
    capture_graph_settled(renderer, &primer, size, size);
    wait_for_background_compiler_idle();
}

pub(crate) fn capture_graph_settled(
    renderer: &mut LockedRenderer,
    graph: &LayerNode,
    width: u32,
    height: u32,
) -> CapturedFrame {
    capture_settled(renderer, |renderer| {
        capture_graph(renderer, graph, width, height)
    })
}

pub(crate) fn settled_capture(renderer: &mut LockedRenderer, graph: &LayerNode) -> Vec<u8> {
    stable_settled_capture(renderer, |renderer| {
        renderer.scene_mut().describe(graph);
        let captured = renderer
            .capture_frame(SIZE, SIZE)
            .unwrap_or_else(|err| panic!("capture failed: {err:?}"));
        assert_eq!((captured.width, captured.height), (SIZE, SIZE));
        captured
    })
}

pub(crate) fn stable_settled_capture(
    renderer: &mut LockedRenderer,
    mut capture: impl FnMut(&mut LockedRenderer) -> CapturedFrame,
) -> Vec<u8> {
    capture_settled(renderer, &mut capture);
    let previous = capture_settled(renderer, &mut capture).pixels;
    let current = capture_settled(renderer, &mut capture).pixels;
    assert_eq!(
        previous, current,
        "same-graph control passes must be byte-stable before the cross-arm compare"
    );
    current
}

pub(crate) fn distinct_colors(pixels: &[u8]) -> usize {
    let mut colors: Vec<[u8; 4]> = pixels.as_chunks::<4>().0.to_vec();
    colors.sort_unstable();
    colors.dedup();
    colors.len()
}

pub(crate) fn assert_same_bytes(label: &str, width: u32, a: &[u8], b: &[u8]) {
    assert_bytes_within(label, width, a, b, 0);
}

pub(crate) fn assert_bytes_within(label: &str, width: u32, a: &[u8], b: &[u8], tolerance: u8) {
    assert_eq!(a.len(), b.len(), "{label}: capture sizes differ");
    let mut differing = 0usize;
    let mut worst = 0u8;
    let mut first = None;
    for (index, (x, y)) in a.iter().zip(b).enumerate() {
        let diff = x.abs_diff(*y);
        if diff > tolerance {
            differing += 1;
            worst = worst.max(diff);
            first.get_or_insert((index / 4 % width as usize, index / 4 / width as usize));
        }
    }
    assert_eq!(
        differing, 0,
        "{label}: {differing} bytes diverged (worst {worst}, first at {first:?})"
    );
}

pub(crate) fn difference_outside(width: u32, a: &[u8], b: &[u8], rect: [f32; 4]) -> (usize, u8) {
    let inside = |x: f32, y: f32| {
        (rect[0]..rect[0] + rect[2]).contains(&x) && (rect[1]..rect[1] + rect[3]).contains(&y)
    };
    let mut differing = 0usize;
    let mut max_delta = 0u8;
    for (index, (a, b)) in a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .enumerate()
    {
        let (x, y) = (index % width as usize, index / width as usize);
        if inside(x as f32, y as f32) {
            continue;
        }
        let delta = a
            .iter()
            .zip(b)
            .map(|(p, q)| p.abs_diff(*q))
            .max()
            .unwrap_or(0);
        max_delta = max_delta.max(delta);
        differing += usize::from(delta > 0);
    }
    (differing, max_delta)
}

pub(crate) fn rect_modifier(rect: [f32; 4]) -> Modifier {
    Modifier::empty().offset(rect[0], rect[1]).size(Size {
        width: rect[2],
        height: rect[3],
    })
}

/// A page filling the whole frame with one background color, the root every
/// parity scene composes its content into.
#[composable]
pub fn FramePage(width: u32, height: u32, background: Color, content: impl Fn() + 'static) {
    Box(
        Modifier::empty()
            .size(Size {
                width: width as f32,
                height: height as f32,
            })
            .background(background),
        BoxSpec::new(),
        content,
    );
}

pub(crate) fn text_node(node_id: usize, text: &str, rect: Rect, font_size: f32) -> RenderNode {
    text_node_in(Color::WHITE, node_id, text, rect, font_size)
}

pub(crate) fn text_node_in(
    color: Color,
    node_id: usize,
    text: &str,
    rect: Rect,
    font_size: f32,
) -> RenderNode {
    let style = cranpose_ui::text::TextStyle::from_span_style(cranpose_ui::text::SpanStyle {
        color: Some(color),
        font_size: cranpose_ui::text::TextUnit::Sp(font_size),
        ..Default::default()
    });
    RenderNode::Primitive(PrimitiveEntry {
        phase: PrimitivePhase::BeforeChildren,
        node: PrimitiveNode::Text(Box::new(with_layout(
            cranpose_render_common::graph::TextPrimitiveNode::new(
                cranpose_render_common::graph::TextPrimitiveSpec {
                    node_id: NodeId(node_id),
                    rect,
                    render_text: cranpose_ui::text::shared_plain_render_string(text),
                    text_style: cranpose_ui::text::SharedTextStyle::new(style),
                    font_size,
                    overflow: cranpose_ui::TextLayoutOptions::default().overflow,
                    clip: None,
                    paint: Default::default(),
                    layout: Default::default(),
                },
            ),
        ))),
    })
}

// `text` drawn over a white page `width` by `height` logical pixels,
// captured into `device` pixels at `root_scale` device pixels a logical
// pixel once it settles.
pub(crate) fn capture_text_on_white(
    renderer: &mut LockedRenderer,
    text: &cranpose_render_common::graph::TextPrimitiveNode,
    ((width, height), device): ((u32, u32), (u32, u32)),
    root_scale: f32,
) -> CapturedFrame {
    let page = Rect {
        x: 0.0,
        y: 0.0,
        width: width as f32,
        height: height as f32,
    };
    let graph = page_graph(
        width,
        height,
        vec![
            solid_rect(page, Color::WHITE),
            RenderNode::Primitive(PrimitiveEntry {
                phase: PrimitivePhase::BeforeChildren,
                node: PrimitiveNode::Text(Box::new(text.clone())),
            }),
        ],
    );
    capture_settled(renderer, |renderer| {
        capture_graph_with_scale(renderer, &graph, device.0, device.1, root_scale)
    })
}

pub(crate) fn solid_rect(rect: Rect, color: Color) -> RenderNode {
    brush_rect(rect, Brush::solid(color))
}

// A solid round rect over `area` with corners of `radius`, under `clip`.
pub(crate) fn round_rect_fill(
    area: Rect,
    color: Color,
    radius: f32,
    clip: Option<Rect>,
) -> RenderNode {
    draw_node(
        DrawPrimitive::RoundRect {
            rect: area,
            brush: Brush::solid(color),
            radii: CornerRadii::uniform(radius),
            stroke: None,
        },
        clip,
    )
}

// A transform turning `area` by `degrees` about its centre.
pub(crate) fn turned_about_centre(area: Rect, degrees: f32) -> ProjectiveTransform {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (cx, cy) = (area.x + area.width / 2.0, area.y + area.height / 2.0);
    let turn = |x: f32, y: f32| {
        let (dx, dy) = (x - cx, y - cy);
        [cx + dx * cos - dy * sin, cy + dx * sin + dy * cos]
    };
    ProjectiveTransform::from_rect_to_quad(
        area,
        [
            turn(area.x, area.y),
            turn(area.x + area.width, area.y),
            turn(area.x, area.y + area.height),
            turn(area.x + area.width, area.y + area.height),
        ],
    )
}

pub(crate) fn drop_shadow(rect: Rect, color: Color, blur_radius: f32) -> RenderNode {
    draw_node(
        DrawPrimitive::Shadow(cranpose_ui_graphics::ShadowPrimitive::Drop {
            shape: Box::new(DrawPrimitive::Rect {
                rect,
                brush: Brush::solid(color),
                stroke: None,
            }),
            cutout: None,
            blur_radius,
            blend_mode: cranpose_ui_graphics::BlendMode::SrcOver,
        }),
        None,
    )
}

// `rect` under a brush whose points count from its corner.
pub(crate) fn brush_rect(rect: Rect, brush: Brush) -> RenderNode {
    draw_node(
        DrawPrimitive::Rect {
            rect,
            brush: brush.over(rect),
            stroke: None,
        },
        None,
    )
}

pub(crate) fn draw_node(primitive: DrawPrimitive, clip: Option<Rect>) -> RenderNode {
    RenderNode::Primitive(PrimitiveEntry {
        phase: PrimitivePhase::BeforeChildren,
        node: PrimitiveNode::Draw(Box::new(DrawPrimitiveNode { primitive, clip })),
    })
}

pub(crate) const SIZE: u32 = 256;
pub(crate) const CENTER: f32 = 128.0;

/// The dark background every parity scene draws first.
pub(crate) fn draw_scene_background(scope: &mut DrawScopeDefault) {
    scope.draw_rect_at(
        Rect {
            x: 0.0,
            y: 0.0,
            width: SIZE as f32,
            height: SIZE as f32,
        },
        Brush::solid(Color(0.02, 0.02, 0.05, 1.0)),
    );
}

pub(crate) fn record_solid_fill_scene(scope: &mut DrawScopeDefault) {
    draw_scene_background(scope);
    for index in 0..48u32 {
        let x = (index % 8) as f32 * 31.3 + 3.37;
        let y = (index / 8) as f32 * 41.7 + 2.61;
        let size = 6.0 + (index * 7 % 29) as f32;
        let alpha = if index % 3 == 0 { 1.0 } else { 0.85 };
        let brush = Brush::solid(Color(0.3 + (index % 4) as f32 * 0.15, 0.8, 0.5, alpha));
        if index % 2 == 0 {
            scope.draw_circle(
                brush,
                Point::new(x + size / 2.0, y + size / 2.0),
                size / 2.0,
            );
        } else {
            scope.draw_round_rect_at(
                Rect {
                    x,
                    y,
                    width: size,
                    height: size * 1.3,
                },
                brush,
                CornerRadii::uniform(3.0 + (index % 5) as f32),
            );
        }
    }
}

pub(crate) fn record_solid_scene(scope: &mut DrawScopeDefault) {
    draw_scene_background(scope);
    for ring in 0..3u32 {
        let radius = 40.0 + ring as f32 * 28.0;
        let count = 48;
        for i in 0..count {
            let start = i as f32 * (std::f32::consts::TAU / count as f32) + ring as f32 * 0.11;
            scope.draw_annular_sector(
                Brush::solid(Color(0.3, 0.5 + (i % 5) as f32 * 0.08, 0.8, 1.0)),
                Point::new(CENTER, CENTER),
                radius - 6.0,
                radius,
                start,
                0.09,
            );
        }
    }
    for m in 0..7u32 {
        scope.draw_circle(
            Brush::solid(Color(1.0, 0.85, 0.4, 0.9)),
            Point::new(24.0 + m as f32 * 32.0, 20.0),
            5.5,
        );
    }
    scope.draw_round_rect_at(
        Rect {
            x: 30.0,
            y: 220.0,
            width: 80.0,
            height: 24.0,
        },
        Brush::solid(Color(0.8, 0.3, 0.4, 1.0)),
        CornerRadii::uniform(8.0),
    );
    scope.draw_rect_at_stroked(
        Rect {
            x: 140.0,
            y: 218.0,
            width: 84.0,
            height: 28.0,
        },
        Brush::solid(Color(0.4, 0.9, 0.6, 1.0)),
        cranpose_ui_graphics::Stroke {
            width: 3.0,
            ..Default::default()
        },
    );
}

pub(crate) fn record_mixed_scene(scope: &mut DrawScopeDefault) {
    record_solid_scene(scope);
    let clear = Rect {
        x: 4.0,
        y: 120.0,
        width: 8.0,
        height: 8.0,
    };
    let fading = Brush::linear_gradient(vec![Color(1.0, 0.0, 0.0, 0.0), Color(0.0, 1.0, 0.0, 0.0)]);
    scope.draw_rect_at(clear, fading.over(clear));
    let lit = Rect {
        x: 150.0,
        y: 40.0,
        width: 90.0,
        height: 60.0,
    };
    let light = Brush::radial_gradient(
        vec![Color(0.9, 0.2, 0.2, 1.0), Color(0.1, 0.1, 0.6, 0.2)],
        Point::new(195.0, 70.0),
        50.0,
    );
    scope.draw_rect_at(lit, light.over(lit));
    let framed = Rect {
        x: 60.0,
        y: 150.0,
        width: 120.0,
        height: 50.0,
    };
    let ramp = Brush::linear_gradient(vec![Color(0.2, 0.9, 0.3, 1.0), Color(0.9, 0.9, 0.1, 1.0)]);
    scope.draw_rect_at_stroked(
        framed,
        ramp.over(cranpose_ui_graphics::inflate_rect(framed, 2.0)),
        cranpose_ui_graphics::Stroke {
            width: 4.0,
            ..Default::default()
        },
    );
}

pub(crate) fn record_gradient_fill_scene(scope: &mut DrawScopeDefault) {
    use cranpose_ui_graphics::{CornerRadii, TileMode};
    let tile_modes = [
        TileMode::Clamp,
        TileMode::Repeated,
        TileMode::Mirror,
        TileMode::Decal,
    ];
    let separator = |scope: &mut DrawScopeDefault, y: f32| {
        scope.draw_rect_at(
            Rect {
                x: 118.0,
                y,
                width: 8.0,
                height: 4.0,
            },
            Brush::solid(Color(0.5, 0.5, 0.5, 1.0)),
        );
    };
    scope.draw_rect_at(
        Rect {
            x: 0.0,
            y: 0.0,
            width: SIZE as f32,
            height: SIZE as f32,
        },
        Brush::linear_gradient_with_tile_mode(
            vec![
                Color(0.05, 0.05, 0.2, 1.0),
                Color(0.2, 0.05, 0.1, 1.0),
                Color(0.02, 0.15, 0.1, 1.0),
            ],
            Point::new(0.0, 0.0),
            Point::new(SIZE as f32, SIZE as f32 * 0.5),
            TileMode::Clamp,
        ),
    );
    for (row, tile_mode) in tile_modes.into_iter().enumerate() {
        let y = 8.0 + row as f32 * 58.0;
        scope.draw_round_rect_at(
            Rect {
                x: 8.0,
                y,
                width: 110.0,
                height: 50.0,
            },
            Brush::linear_gradient_with_tile_mode(
                vec![
                    Color(1.0, 0.2, 0.1, 1.0),
                    Color(0.1, 0.9, 0.3, 0.9),
                    Color(0.2, 0.3, 1.0, 1.0),
                    Color(0.9, 0.9, 0.1, 0.6),
                ],
                Point::new(20.0, y),
                Point::new(60.0, y + 30.0),
                tile_mode,
            ),
            CornerRadii::uniform(6.0 + row as f32 * 4.0),
        );
    }
    scope.draw_round_rect_at(
        Rect {
            x: 8.0,
            y: 240.0,
            width: 110.0,
            height: 12.0,
        },
        Brush::linear_gradient_stops(
            vec![
                (0.0, Color(0.1, 0.1, 0.1, 1.0)),
                (0.15, Color(0.9, 0.2, 0.2, 1.0)),
                (0.3, Color(0.2, 0.9, 0.2, 1.0)),
                (0.55, Color(0.2, 0.2, 0.9, 1.0)),
                (0.8, Color(0.9, 0.9, 0.2, 1.0)),
                (1.0, Color(0.9, 0.9, 0.9, 1.0)),
            ],
            Point::new(8.0, 240.0),
            Point::new(118.0, 252.0),
            TileMode::Clamp,
        ),
        CornerRadii::uniform(4.0),
    );
    separator(scope, 0.0);
    for (row, tile_mode) in tile_modes.into_iter().enumerate() {
        let y = 8.0 + row as f32 * 58.0;
        scope.draw_round_rect_at(
            Rect {
                x: 126.0,
                y,
                width: 110.0,
                height: 50.0,
            },
            Brush::radial_gradient_tiled(
                vec![
                    Color(0.9, 0.5, 0.1, 1.0),
                    Color(0.1, 0.2, 0.7, 0.8),
                    Color(0.6, 0.1, 0.5, 1.0),
                ],
                Point::new(181.0, y + 25.0),
                22.0,
                tile_mode,
            ),
            CornerRadii::uniform(3.0 + row as f32 * 5.0),
        );
    }
    separator(scope, 236.0);
    scope.draw_rect_at(
        Rect {
            x: 126.0,
            y: 240.0,
            width: 110.0,
            height: 12.0,
        },
        Brush::sweep_gradient(
            vec![
                Color(0.9, 0.1, 0.1, 1.0),
                Color(0.1, 0.9, 0.1, 1.0),
                Color(0.1, 0.1, 0.9, 1.0),
            ],
            Point::new(181.0, 246.0),
        ),
    );
}

pub(crate) fn contract_layer(
    node_id: Option<NodeId>,
    cache_policy: CachePolicy,
    rect: Rect,
    transform_to_parent: ProjectiveTransform,
    children: Vec<RenderNode>,
) -> LayerNode {
    moved_to(
        Point::new(rect.x, rect.y),
        LayerNode {
            node_id,
            size: rect.size(),
            transform_to_parent,
            cache_policy,
            children,
            ..Default::default()
        },
    )
}

pub(crate) const STORED_RUN_NODE: NodeId = NodeId(7_200);

pub(crate) fn stored_run_rect(index: usize) -> Rect {
    Rect {
        x: (index % 8) as f32 * 14.0 + 4.0,
        y: (index / 8) as f32 * 9.0 + 4.0,
        width: 10.0,
        height: 6.0,
    }
}

pub(crate) fn stored_run_graph(width: u32, height: u32, colors: &[Color]) -> LayerNode {
    stored_run_graph_of(width, height, colors.iter().copied().map(Brush::solid))
}

pub(crate) fn stored_run_graph_of(
    width: u32,
    height: u32,
    brushes: impl IntoIterator<Item = Brush>,
) -> LayerNode {
    stored_runs_graph_of(width, height, [brushes.into_iter().collect()])
}

pub(crate) fn stored_runs_graph_of<const RUNS: usize>(
    width: u32,
    height: u32,
    runs: [Vec<Brush>; RUNS],
) -> LayerNode {
    let mut first_record = 0;
    let commands = runs
        .into_iter()
        .enumerate()
        .map(|(command_index, brushes)| {
            let start = first_record;
            first_record += brushes.len();
            let primitives = brushes
                .into_iter()
                .enumerate()
                .map(|(index, brush)| DrawPrimitive::Rect {
                    rect: stored_run_rect(start + index),
                    brush,
                    stroke: None,
                })
                .collect();
            RenderNode::DrawRun(DrawRunNode::for_command(
                PrimitivePhase::BeforeChildren,
                Some(DrawCommandId {
                    node_id: STORED_RUN_NODE,
                    command_index: command_index as u32,
                    placement: DrawPlacement::Behind,
                }),
                primitives,
            ))
        })
        .collect();
    contract_layer(
        Some(STORED_RUN_NODE),
        CachePolicy::None,
        Rect {
            x: 0.0,
            y: 0.0,
            width: width as f32,
            height: height as f32,
        },
        ProjectiveTransform::identity(),
        commands,
    )
}

pub(crate) fn present_and_read(
    renderer: &mut LockedRenderer,
    width: u32,
    height: u32,
    graph: &LayerNode,
) -> Vec<u8> {
    let texture = present(renderer, width, height, graph);
    read_presented(renderer, &texture)
}

pub(crate) fn present(
    renderer: &mut LockedRenderer,
    width: u32,
    height: u32,
    graph: &LayerNode,
) -> wgpu::Texture {
    renderer.scene_mut().describe(graph);
    let packet = renderer
        .build_frame_packet_for_tests(width, height)
        .expect("the graph must lower into a packet");
    let (texture, view) = render_target(
        renderer.try_device().expect("device"),
        width,
        height,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let outcome = renderer
        .render_held_packet_for_tests(&texture, &view, width, height, packet)
        .expect("the packet must draw");
    assert_eq!(outcome, PresentOutcome::Presented);
    texture
}

pub(crate) fn read_presented(renderer: &LockedRenderer, texture: &wgpu::Texture) -> Vec<u8> {
    let device = renderer.try_device().expect("device");
    let queue = renderer.try_queue_for_tests().expect("queue");
    read_texture(device, queue, texture)
}

#[derive(Clone, Copy)]
pub(crate) enum ReferenceEdge {
    Clamp,
    Transparent,
}

pub(crate) fn reference_kernel(radius: f32) -> Vec<f32> {
    let taps = radius.ceil() as i32;
    let sigma = radius * 0.5;
    let weights: Vec<f32> = (-taps..=taps)
        .map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp())
        .collect();
    let total: f32 = weights.iter().sum();
    weights.into_iter().map(|w| w / total).collect()
}

pub(crate) fn reference_blur(
    image: &[f32],
    width: usize,
    height: usize,
    channels: usize,
    radius: f32,
    edge: ReferenceEdge,
) -> Vec<f32> {
    let kernel = reference_kernel(radius);
    let taps = kernel.len() as i32 / 2;
    let sample = |image: &[f32], x: i32, y: i32, c: usize| {
        let (x, y) = match edge {
            ReferenceEdge::Clamp => (x.clamp(0, width as i32 - 1), y.clamp(0, height as i32 - 1)),
            ReferenceEdge::Transparent => {
                if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
                    return 0.0;
                }
                (x, y)
            }
        };
        image[(y as usize * width + x as usize) * channels + c]
    };
    let pass = |image: &[f32], (dx, dy): (i32, i32)| {
        let mut out = vec![0.0f32; image.len()];
        for y in 0..height as i32 {
            for x in 0..width as i32 {
                for c in 0..channels {
                    out[(y as usize * width + x as usize) * channels + c] = kernel
                        .iter()
                        .enumerate()
                        .map(|(k, weight)| {
                            let offset = k as i32 - taps;
                            weight * sample(image, x + dx * offset, y + dy * offset, c)
                        })
                        .sum();
                }
            }
        }
        out
    };
    pass(&pass(image, (1, 0)), (0, 1))
}

pub(crate) fn max_channel_delta(a: &[u8], b: &[u8]) -> u8 {
    assert_eq!(a.len(), b.len(), "pixel buffer lengths");
    a.iter()
        .zip(b)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0)
}

pub(crate) mod glass_page {
    use super::{
        Color, LayerNode, LiquidGlassRect, LiquidGlassSpec, ProjectiveTransform, Rect,
        RenderEffect, RenderNode, liquid_glass_effect, page_graph, striped_page,
    };

    pub(crate) const FRAME_WIDTH: u32 = 240;
    pub(crate) const FRAME_HEIGHT: u32 = 120;
    pub(crate) const GLASS_WIDTH: f32 = 56.0;
    pub(crate) const GLASS_HEIGHT: f32 = 40.0;
    pub(crate) const GLASS_TOP: f32 = 30.0;
    pub(crate) const GLASS_PITCH: f32 = 72.0;
    pub(crate) const GLASS_LEFT: f32 = 12.0;
    pub(crate) const GLASS_RADIUS: f32 = 12.0;
    pub(crate) const BLUR_RADIUS: f32 = 6.0;

    pub(crate) fn panes_page(effects: impl IntoIterator<Item = RenderEffect>) -> LayerNode {
        let mut children = striped_page(FRAME_WIDTH, FRAME_HEIGHT);
        for (index, effect) in effects.into_iter().enumerate() {
            children.push(RenderNode::Layer(Box::new(
                crate::shared_test_support::layer_node(
                    Rect {
                        x: 0.0,
                        y: 0.0,
                        width: GLASS_WIDTH,
                        height: GLASS_HEIGHT,
                    },
                    ProjectiveTransform::translation(
                        GLASS_LEFT + GLASS_PITCH * index as f32,
                        GLASS_TOP,
                    ),
                    cranpose_ui_graphics::GraphicsLayer {
                        backdrop_effect: Some(effect),
                        clip: true,
                        shape: cranpose_ui_graphics::LayerShape::Rounded(
                            cranpose_ui_graphics::RoundedCornerShape::uniform(GLASS_RADIUS),
                        ),
                        ..cranpose_ui_graphics::GraphicsLayer::default()
                    },
                    Vec::new(),
                ),
            )));
        }
        page_graph(FRAME_WIDTH, FRAME_HEIGHT, children)
    }

    pub(crate) fn glass_shader() -> RenderEffect {
        liquid_glass_effect(
            &LiquidGlassRect {
                left: 0.0,
                top: 0.0,
                width: GLASS_WIDTH,
                height: GLASS_HEIGHT,
                tint_color: Color(1.0, 1.0, 1.0, 0.12),
            },
            &LiquidGlassSpec::default(),
            GLASS_WIDTH,
            GLASS_HEIGHT,
        )
    }
}

pub(crate) mod glass_scene {
    use cranpose_ui_graphics::Rect;

    pub(crate) const FRAME_WIDTH: u32 = 240;
    pub(crate) const FRAME_HEIGHT: u32 = 120;
    pub(crate) const GLASS: Rect = Rect {
        x: 80.0,
        y: 30.0,
        width: 96.0,
        height: 60.0,
    };
}

pub(crate) mod bar_scene {
    use cranpose_ui_graphics::Rect;

    pub(crate) const WIDTH: u32 = 160;
    pub(crate) const HEIGHT: u32 = 96;
    pub(crate) const BAR: Rect = Rect {
        x: 20.0,
        y: 24.0,
        width: 120.0,
        height: 48.0,
    };
}

// Re-runs `test_name` in a fresh child process unless already isolated.
#[cfg(not(target_arch = "wasm32"))]
#[allow(
    dead_code,
    reason = "used by empty-launch and warm-up tests in the shared integration binary"
)]
#[expect(
    clippy::disallowed_methods,
    reason = "subprocess isolation reads an internal sentinel env var"
)]
pub(crate) fn run_isolated_test(test_name: &str) -> bool {
    const SENTINEL: &str = "CRANPOSE_ISOLATED_EMPTY_LAUNCH";
    if std::env::var_os(SENTINEL).is_some() {
        return false;
    }
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", test_name, "--nocapture"])
        .env(SENTINEL, "1")
        .output()
        .expect("spawn isolated test");
    assert!(
        output.status.success(),
        "{test_name} failed in isolated process:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    true
}

// Re-runs `test_name` in a fresh child process when an earlier test in this
// binary registered process-global `request_shader_warm_ups` entries.
#[cfg(not(target_arch = "wasm32"))]
#[allow(
    dead_code,
    reason = "used by empty-launch tests in the shared integration binary"
)]
pub(crate) fn run_without_requested_warm_ups(test_name: &str) -> bool {
    if cranpose_ui_graphics::shader_warm_ups_after(0).is_empty() {
        return false;
    }
    run_isolated_test(test_name)
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
// A pipeline cache file of the test's own, in a folder removed on drop, which
// the renderers created while it lives read and write.
pub(crate) struct TempCacheToggle {
    dir: std::path::PathBuf,
    pub(crate) path: std::path::PathBuf,
    prev_file: Option<std::ffi::OsString>,
    prev_enabled: Option<std::ffi::OsString>,
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
impl TempCacheToggle {
    pub(crate) fn new(name: &str) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};

        use cranpose_core::debug_toggles::{debug_toggle_os, set_debug_toggle_os};

        static SEQ: AtomicU64 = AtomicU64::new(1);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../target/test-output")
            .join(format!(
                "cranpose-lifecycle-state-{}-{}-{stamp}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed),
            ));
        std::fs::create_dir_all(&dir).expect("create temp cache dir");
        let path = dir.join(name);
        let prev_file = debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE");
        let prev_enabled = debug_toggle_os("CRANPOSE_PIPELINE_DISK_CACHE");
        set_debug_toggle_os(
            "CRANPOSE_PIPELINE_DISK_CACHE",
            Some(std::ffi::OsStr::new("1")),
        );
        set_debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE", Some(path.as_os_str()));
        Self {
            dir,
            path,
            prev_file,
            prev_enabled,
        }
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
impl Drop for TempCacheToggle {
    fn drop(&mut self) {
        use cranpose_core::debug_toggles::set_debug_toggle_os;

        set_debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE", self.prev_file.as_deref());
        set_debug_toggle_os("CRANPOSE_PIPELINE_DISK_CACHE", self.prev_enabled.as_deref());
        let _: Option<()> = std::fs::remove_dir_all(&self.dir).ok();
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
pub(crate) fn settle_swapchain_images(
    renderer: &mut LockedRenderer,
    images: &[(wgpu::Texture, wgpu::TextureView)],
    mut image_drawn: [bool; 3],
    mut slot: usize,
    mut on_presented: impl FnMut(&RenderStatsSnapshot),
) {
    let mut settled_mask = 0u8;
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while settled_mask != 0b111 {
        assert!(
            std::time::Instant::now() < deadline,
            "swapchain scene did not settle within 30s"
        );
        let idx = slot % 3;
        let idx_u32 = u32::try_from(idx).expect("swapchain index fits in u32");
        let kept = image_drawn[idx];
        let outcome = renderer
            .render_swapchain_image_for_tests(&images[idx].0, &images[idx].1, idx_u32, 3, kept)
            .expect("swapchain render");
        slot += 1;
        let stats = renderer.last_frame_stats();
        let presented = outcome == PresentOutcome::Presented
            && stats
                .as_ref()
                .is_some_and(|st| st.submits > 0 || st.pass_count > 0 || st.copy_count > 0);
        if presented {
            image_drawn[idx] = true;
            let st = stats.as_ref().expect("presented stats");
            on_presented(st);
            if st.pipelines_settled() {
                settled_mask |= 1 << idx;
            } else {
                settled_mask = 0;
            }
        } else if stats
            .as_ref()
            .is_some_and(RenderStatsSnapshot::pipelines_settled)
        {
            settled_mask |= 1 << idx;
        } else {
            std::thread::yield_now();
        }
    }
}
