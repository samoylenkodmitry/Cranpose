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
    /// The backend's maximum viewport width and height when it can be smaller
    /// than `Limits::max_texture_dimension_2d` (GL's `MAX_VIEWPORT_DIMS` on GL;
    /// `None` on backends whose viewport limit is at least their texture limit).
    pub max_viewport_dims: Option<[u32; 2]>,
}

// What a `GpuRenderer` is built from. It crosses to the present thread
// whole, so it holds only owned, `Send` parts.
pub(crate) struct GpuRendererInit {
    pub(crate) target: GpuTarget,
    pub(crate) renderer_epoch: u64,
    pub(crate) pipeline_compilation: crate::pipeline_compiler::PipelineCompilation,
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
        let max_viewport_dims = device.max_viewport_dims();
        Self {
            device,
            queue,
            surface_format,
            adapter_backend: adapter.get_info().backend,
            adapter_downlevel: adapter.get_downlevel_capabilities().flags,
            max_viewport_dims,
        }
    }

    // What a renderer of `renderer_epoch` on this target is built from.
    pub(crate) fn renderer_init(
        self,
        renderer_epoch: u64,
        pipeline_compilation: crate::pipeline_compiler::PipelineCompilation,
        on_device_lost: Option<crate::DeviceLostHandler>,
    ) -> GpuRendererInit {
        let pipeline_compilation = if crate::host_gl::on_host_gl_context(&self.device) {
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
            renderer_epoch,
            pipeline_compilation,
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
