use std::sync::{Arc, Mutex, PoisonError};

use cranpose_render_wgpu::WgpuRenderer;

/// The test process's one wgpu instance for `backends`.
///
/// Test threads that create and drop Vulkan instances at once race inside
/// the loader, which loads and unloads driver libraries per instance: with a
/// driver that fails to load, a parallel run jumped to a null function
/// pointer in `vkEnumerateInstanceExtensionProperties` (#859). One instance
/// per backend set, kept for the life of the process, scans the drivers once.
fn shared_instance(backends: wgpu::Backends) -> wgpu::Instance {
    static INSTANCES: Mutex<Vec<(wgpu::Backends, wgpu::Instance)>> = Mutex::new(Vec::new());
    let mut instances = INSTANCES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, instance)) = instances.iter().find(|(held, _)| *held == backends) {
        return instance.clone();
    }
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = backends;
    if backends.contains(wgpu::Backends::NOOP) {
        descriptor.backend_options.noop = wgpu::NoopBackendOptions::enabled();
    }
    let instance = wgpu::Instance::new(descriptor);
    instances.push((backends, instance.clone()));
    instance
}

pub(crate) fn headless_adapter(backends: wgpu::Backends) -> Result<wgpu::Adapter, String> {
    let instance = shared_instance(backends);
    pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        ..wgpu::RequestAdapterOptions::default()
    }))
    .map_err(|err| format!("adapter request failed: {err:?}"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pipelines {
    /// On the background compiler, as an app does.
    Background,
    /// Where each is first needed.
    Inline,
}

pub(crate) struct HeadlessDevice {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    backend: wgpu::Backend,
    downlevel: wgpu::DownlevelFlags,
}

impl HeadlessDevice {
    pub(crate) fn request(
        backends: wgpu::Backends,
        limits: wgpu::Limits,
        label: &str,
    ) -> Result<Self, String> {
        Self::request_without_features(backends, limits, label, wgpu::Features::empty())
    }

    pub(crate) fn request_without_features(
        backends: wgpu::Backends,
        limits: wgpu::Limits,
        label: &str,
        features: wgpu::Features,
    ) -> Result<Self, String> {
        let adapter = headless_adapter(backends)?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some(label),
            required_features: cranpose_render_wgpu::optional_device_features(&adapter) - features,
            required_limits: limits,
            default_queue: wgpu::QueueDescriptor::default(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::Off,
        }))
        .map_err(|err| format!("device request failed: {err:?}"))?;
        Ok(Self {
            device: Arc::new(device),
            queue: Arc::new(queue),
            backend: adapter.get_info().backend,
            downlevel: adapter.get_downlevel_capabilities().flags,
        })
    }

    // The device as a browser's WebGPU reports itself, whose draws take the
    // universal shape pipeline until their own compiled.
    pub(crate) fn into_browser(mut self) -> Self {
        self.backend = wgpu::Backend::BrowserWebGpu;
        self
    }

    pub(crate) fn without(mut self, flags: wgpu::DownlevelFlags) -> Self {
        self.downlevel.remove(flags);
        self
    }

    pub(crate) fn device(&self) -> &Arc<wgpu::Device> {
        &self.device
    }

    pub(crate) fn attach(
        &self,
        renderer: &mut WgpuRenderer,
        format: wgpu::TextureFormat,
        pipelines: Pipelines,
    ) {
        let target = cranpose_render_wgpu::GpuTarget {
            device: Arc::clone(&self.device),
            queue: Arc::clone(&self.queue),
            surface_format: format,
            adapter_backend: self.backend,
            adapter_downlevel: self.downlevel,
        };
        match pipelines {
            Pipelines::Background => {
                assert_cold_driver();
                renderer.init_gpu(target);
            }
            Pipelines::Inline => renderer.init_gpu_compiling_inline_for_tests(target),
        }
    }
}

// The driver keeps what it compiled where MESA_SHADER_CACHE_DIR points, from run
// to run. A compile that starts in the background would then end at once, and
// the test would not see the frames that wait for it.
fn assert_cold_driver() {
    let set = |name| std::env::var_os(name).is_some();
    assert!(
        !set("MESA_SHADER_CACHE_DIR") || set("MESA_SHADER_CACHE_DISABLE"),
        "this test compiles in the background: name it in the filter of `cold-driver` in \
         .config/nextest.toml"
    );
}

pub(crate) fn fullscreen_rgba8_pipeline(
    device: &wgpu::Device,
    label: &str,
    layout: Option<&wgpu::PipelineLayout>,
    shader_source: &str,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(shader_source.into()),
    });
    let targets = [Some(wgpu::TextureFormat::Rgba8Unorm.into())];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &targets,
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

pub(crate) fn clear_attachment(
    view: &wgpu::TextureView,
    color: wgpu::Color,
) -> wgpu::RenderPassColorAttachment<'_> {
    wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: wgpu::Operations {
            load: wgpu::LoadOp::Clear(color),
            store: wgpu::StoreOp::Store,
        },
    }
}
