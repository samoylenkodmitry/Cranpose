use std::sync::Arc;

/// The device a renderer draws with, the surface format it presents and what
/// the adapter behind the device supports.
#[derive(Clone)]
pub struct GpuTarget {
    /// The device every GPU resource is created on.
    pub device: Arc<wgpu::Device>,
    /// The queue frames are submitted to.
    pub queue: Arc<wgpu::Queue>,
    /// The format of the surface frames are presented to.
    pub surface_format: wgpu::TextureFormat,
    /// The graphics API the adapter runs on.
    pub adapter_backend: wgpu::Backend,
    /// What the adapter supports below the full WebGPU feature set.
    pub adapter_downlevel: wgpu::DownlevelFlags,
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    pub(crate) anv_fast_clear_bug: bool,
}

/// Whether a layer-surface atlas render pass may set a viewport larger than its
/// attachment.
///
/// Native backends, WebGL2, and Chrome 135+ WebGPU accept viewports up to the
/// device's texture and viewport limits even on smaller attachments, letting
/// every atlas share one fixed power-of-two clip viewport so subpixel rounding
/// stays identical across atlas resizes. WebKit's WebGPU (Safari on macOS and
/// every browser on iOS) rejects any viewport extending past the attachment and
/// drops the frame's command buffer, so callers on those devices select
/// [`Self::WithinTarget`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AtlasViewportBounds {
    /// Use the device's fixed power-of-two atlas limit as the pass viewport
    /// even when the atlas texture is smaller.
    #[default]
    FixedLimit,
    /// Keep the pass viewport within the atlas attachment's own dimensions.
    WithinTarget,
}

// Viewport limits configured on `WgpuRenderer` before `init_gpu`.
#[derive(Clone, Copy, Default)]
pub(crate) struct AtlasViewportConfig {
    pub(crate) max_viewport_dims: Option<[u32; 2]>,
    pub(crate) bounds: Option<AtlasViewportBounds>,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StartupWorkers {
    StartNow,
    AfterPlaceholder,
    Defer,
}

// What a `GpuRenderer` is built from. It crosses to the present thread
// whole, so it holds only owned, `Send` parts.
pub(crate) struct GpuRendererInit {
    pub(crate) target: GpuTarget,
    pub(crate) atlas_viewport: AtlasViewportConfig,
    pub(crate) font_hinting: cranpose_text::FontHinting,
    pub(crate) renderer_epoch: u64,
    pub(crate) pipeline_compilation: crate::pipeline_compiler::PipelineCompilation,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) startup_workers: StartupWorkers,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) shared_images: Option<crate::render::SharedImageTextures>,
    pub(crate) device_errors: Arc<crate::device_error_sentry::DeviceErrorSentry>,
}

impl GpuTarget {
    /// A target on a device of `adapter`, presenting to a surface of
    /// `surface_format`.
    pub fn on_adapter(
        adapter: &wgpu::Adapter,
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        let info = adapter.get_info();
        Self {
            device,
            queue,
            surface_format,
            adapter_backend: info.backend,
            adapter_downlevel: adapter.get_downlevel_capabilities().flags,
            #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
            anv_fast_clear_bug: crate::anv_fast_clear::adapter_has_anv_fast_clear_bug(&info),
        }
    }

    // What a renderer of `renderer_epoch` on this target is built from.
    pub(crate) fn renderer_init(
        self,
        renderer_epoch: u64,
        pipeline_compilation: crate::pipeline_compiler::PipelineCompilation,
        on_device_lost: Option<crate::DeviceLostHandler>,
        atlas_viewport: AtlasViewportConfig,
    ) -> GpuRendererInit {
        let inline_only = crate::host_gl::on_host_gl_context(&self.device)
            || cfg!(cranos_target)
            || self.adapter_backend == wgpu::Backend::Noop;
        let pipeline_compilation = if inline_only {
            crate::pipeline_compiler::PipelineCompilation::Inline
        } else {
            pipeline_compilation
        };
        GpuRendererInit {
            device_errors: crate::device_error_sentry::DeviceErrorSentry::watching(
                &self.device,
                on_device_lost,
            ),
            target: self,
            atlas_viewport,
            font_hinting: cranpose_text::FontHinting::None,
            renderer_epoch,
            pipeline_compilation,
            #[cfg(not(target_arch = "wasm32"))]
            startup_workers: if inline_only {
                StartupWorkers::Defer
            } else {
                StartupWorkers::StartNow
            },
            #[cfg(not(target_arch = "wasm32"))]
            shared_images: None,
        }
    }
}

/// The optional device features the renderer exploits when the adapter
/// offers them: pipeline caching (see `pipeline_disk_cache`), the
/// timestamp queries behind `CRANPOSE_GPU_PASS_TIMING`, and, on a GPU
/// that shares the host's memory, vertex and uniform buffers the CPU
/// writes directly, so a frame's uploads need no copy. Every platform's
/// `request_device` passes this so a profiling toggle never needs a rebuilt
/// binary; intersecting with the adapter's own features keeps the request
/// valid on adapters without them.
pub fn optional_device_features(adapter: &wgpu::Adapter) -> wgpu::Features {
    let mut wanted = wgpu::Features::PIPELINE_CACHE
        | wgpu::Features::PASSTHROUGH_SHADERS
        | wgpu::Features::TIMESTAMP_QUERY
        | wgpu::Features::TEXTURE_FORMAT_16BIT_NORM
        | wgpu::Features::TEXTURE_FORMAT_NV12
        | wgpu::Features::TEXTURE_FORMAT_P010
        | wgpu::Features::UNRESTRICTED_BYTES_PER_ROW;
    if matches!(
        adapter.get_info().device_type,
        wgpu::DeviceType::IntegratedGpu | wgpu::DeviceType::Cpu
    ) {
        wanted |= wgpu::Features::MAPPABLE_PRIMARY_BUFFERS;
    }
    adapter.features() & wanted
}
