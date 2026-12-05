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

// Surface and atlas configuration set on `WgpuRenderer` before `init_gpu`.
#[derive(Clone, Copy, Default)]
pub(crate) struct AtlasViewportConfig {
    pub(crate) max_viewport_dims: Option<[u32; 2]>,
    pub(crate) bounds: Option<AtlasViewportBounds>,
    pub(crate) surface_samples: Option<u32>,
}

// What a `GpuRenderer` is built from. It crosses to the present thread
// whole, so it holds only owned, `Send` parts.
pub(crate) struct GpuRendererInit {
    pub(crate) target: GpuTarget,
    pub(crate) atlas_viewport: AtlasViewportConfig,
    pub(crate) renderer_epoch: u64,
    pub(crate) pipeline_compilation: crate::pipeline_compiler::PipelineCompilation,
    pub(crate) device_errors: Arc<crate::device_error_sentry::DeviceErrorSentry>,
    pub(crate) surface_samples: u32,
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
        Self {
            device,
            queue,
            surface_format,
            adapter_backend: adapter.get_info().backend,
            adapter_downlevel: adapter.get_downlevel_capabilities().flags,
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
        let pipeline_compilation = if crate::host_gl::on_host_gl_context(&self.device) {
            crate::pipeline_compiler::PipelineCompilation::Inline
        } else {
            pipeline_compilation
        };
        let surface_samples = atlas_viewport
            .surface_samples
            .unwrap_or_else(|| crate::host_gl::default_framebuffer_samples(&self.device))
            .max(1);
        GpuRendererInit {
            device_errors: crate::device_error_sentry::DeviceErrorSentry::watching(
                &self.device,
                on_device_lost,
            ),
            target: self,
            atlas_viewport,
            renderer_epoch,
            pipeline_compilation,
            surface_samples,
        }
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "pre-init target configuration belongs alongside GpuTarget"
)]
impl crate::WgpuRenderer {
    /// Bounds layer-surface atlas viewports on later `init_gpu` calls to at
    /// most `max_viewport_dims`, intersected with the device's own limits.
    pub fn set_max_viewport_dims(&mut self, max_viewport_dims: Option<[u32; 2]>) {
        self.atlas_viewport.max_viewport_dims = max_viewport_dims;
    }

    /// Chooses whether layer-surface atlas passes on later `init_gpu` calls
    /// may set a viewport larger than the atlas attachment.
    pub fn set_atlas_viewport_bounds(&mut self, bounds: Option<AtlasViewportBounds>) {
        self.atlas_viewport.bounds = bounds;
    }

    /// Sets the sample count of the presentable surface for later `init_gpu`
    /// calls; `None` queries the backend's default framebuffer (`1` outside
    /// WebGL2).
    pub fn set_surface_samples(&mut self, samples: Option<u32>) {
        self.atlas_viewport.surface_samples = samples;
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
        | wgpu::Features::TIMESTAMP_QUERY
        | wgpu::Features::TEXTURE_FORMAT_16BIT_NORM
        | wgpu::Features::TEXTURE_FORMAT_NV12
        | wgpu::Features::TEXTURE_FORMAT_P010;
    #[cfg(target_os = "linux")]
    {
        wanted |= wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF;
    }
    if matches!(
        adapter.get_info().device_type,
        wgpu::DeviceType::IntegratedGpu | wgpu::DeviceType::Cpu
    ) {
        wanted |= wgpu::Features::MAPPABLE_PRIMARY_BUFFERS;
    }
    adapter.features() & wanted
}
