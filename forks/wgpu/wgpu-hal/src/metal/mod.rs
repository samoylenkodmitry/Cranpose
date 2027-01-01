/*!
# Metal API internals.

## Pipeline Layout

In Metal, immediates, vertex buffers, and resources in the bind groups
are all placed together in the native resource bindings, which work similarly to D3D11:
there are tables of textures, buffers, and samplers.

We put immediates first (if any) in the table, followed by bind group 0
resources, followed by other bind groups. The vertex buffers are bound at the very
end of the VS buffer table.

!*/

#[allow(
    deprecated,
    reason = "MTLFeatureSet` is superseded by `MTLGpuFamily`.
        However, `MTLGpuFamily` is only supported starting MacOS 10.15, whereas our minimum target is MacOS 10.13,
        See https://github.com/gpuweb/gpuweb/issues/1069 for minimum spec.
        TODO: Eventually all deprecated features should be abstracted and use new api when available."
)]
mod adapter;
mod command;
mod conv;
mod device;
mod icb;
mod icb_probe;
mod library_from_metallib;
mod surface;
mod time;

pub use device::{
    clear_prebuilt_binary_archives, device_gpu_architecture, has_active_prebuilt_binary_archive,
    prebuilt_binary_archive_stats, register_prebuilt_binary_archive_path,
};

/// Label marker on a Metal passthrough `ShaderModule` indicating that its
/// pipelines were offline-compiled into a registered prebuilt
/// `MTLBinaryArchive` (`metal-tt`). Only modules carrying this label consult
/// prebuilt archives and update prebuilt hit/miss invalidation state, so
/// non-archived AIR `.metallib` shaders never poison prebuilt archives.
pub const PREBUILT_ARCHIVE_SHADER_LABEL: &str = "RuntimeShader Precompiled MetalLib (Archive)";

use alloc::{
    string::{String, ToString as _},
    sync::Arc,
    vec::Vec,
};
use core::{fmt, iter, ops, ptr::NonNull};

use bitflags::bitflags;
use hashbrown::HashMap;
use naga::FastHashMap;
use objc2::{
    available,
    rc::{autoreleasepool, Retained},
    runtime::ProtocolObject,
};
use objc2_foundation::{ns_string, NSString};
use objc2_metal::{
    MTLAccelerationStructure, MTLAccelerationStructureCommandEncoder, MTLArgumentBuffersTier,
    MTLBinaryArchive, MTLBlitCommandEncoder, MTLBuffer, MTLCommandBuffer, MTLCommandEncoder,
    MTLCommandQueue, MTLComputeCommandEncoder, MTLComputePipelineState, MTLCounterSampleBuffer,
    MTLCullMode, MTLDepthClipMode, MTLDepthStencilState, MTLDevice, MTLDrawable, MTLIndexType,
    MTLLanguageVersion, MTLLibrary, MTLOrigin, MTLPrimitiveType, MTLReadWriteTextureTier,
    MTLRenderCommandEncoder, MTLRenderPipelineState, MTLRenderStages, MTLResidencySet, MTLResource,
    MTLResourceUsage, MTLSamplerState, MTLSharedEvent, MTLSize, MTLTexture, MTLTextureType,
    MTLTriangleFillMode, MTLWinding,
};
use objc2_quartz_core::CAMetalLayer;
use wgpu_sync::{atomic, Condvar, Mutex, OnceCell, RwLock};

#[derive(Clone, Debug)]
pub struct Api;

type ResourceIndex = u32;

impl crate::Api for Api {
    const VARIANT: wgt::Backend = wgt::Backend::Metal;

    type Instance = Instance;
    type Surface = Surface;
    type Adapter = Adapter;
    type Device = Device;

    type Queue = Queue;
    type CommandEncoder = CommandEncoder;
    type CommandBuffer = CommandBuffer;

    type Buffer = Buffer;
    type Texture = Texture;
    type SurfaceTexture = SurfaceTexture;
    type TextureView = TextureView;
    type Sampler = Sampler;
    type QuerySet = QuerySet;
    type Fence = Fence;

    type BindGroupLayout = BindGroupLayout;
    type BindGroup = BindGroup;
    type PipelineLayout = PipelineLayout;
    type ShaderModule = ShaderModule;
    type RenderPipeline = RenderPipeline;
    type RayTracingPipeline = RayTracingPipeline;
    type ComputePipeline = ComputePipeline;
    type PipelineCache = PipelineCache;

    type AccelerationStructure = AccelerationStructure;
}

crate::impl_dyn_resource!(
    Adapter,
    AccelerationStructure,
    BindGroup,
    BindGroupLayout,
    Buffer,
    CommandBuffer,
    CommandEncoder,
    ComputePipeline,
    Device,
    Fence,
    Instance,
    PipelineCache,
    PipelineLayout,
    QuerySet,
    Queue,
    RenderPipeline,
    RayTracingPipeline,
    Sampler,
    ShaderModule,
    Surface,
    SurfaceTexture,
    Texture,
    TextureView
);

/// Provides availability information about Mac APIs.
///
/// This may include Metal features that depend only on software support.
/// Features with varying hardware support are in [`CapabilitiesQuery`]
///
/// When feature detection is only needed once, it may also be done inline.
struct OsFeatures;

impl OsFeatures {
    fn display_sync() -> bool {
        // https://developer.apple.com/documentation/quartzcore/cametallayer/displaysyncenabled
        available!(macos = 10.13) || cfg!(target_abi = "macabi")
    }
}

#[derive(Debug)]
pub struct Instance {
    flags: wgt::InstanceFlags,
}

impl Instance {
    pub fn create_surface_from_layer(&self, layer: &CAMetalLayer) -> Surface {
        Surface::from_layer(layer)
    }
}

impl crate::Instance for Instance {
    type A = Api;

    unsafe fn init(desc: &crate::InstanceDescriptor<'_>) -> Result<Self, crate::InstanceError> {
        profiling::scope!("Init Metal Backend");
        // We do not enable metal validation based on the validation flags as it affects the entire
        // process. Instead, we enable the validation inside the test harness itself in tests/src/native.rs.
        Ok(Instance { flags: desc.flags })
    }

    unsafe fn create_surface(
        &self,
        display_handle: raw_window_handle::RawDisplayHandle,
        window_handle: raw_window_handle::RawWindowHandle,
    ) -> Result<Surface, crate::InstanceError> {
        let layer = match (display_handle, window_handle) {
            (
                raw_window_handle::RawDisplayHandle::AppKit(_),
                raw_window_handle::RawWindowHandle::AppKit(handle),
            ) => unsafe { raw_window_metal::Layer::from_ns_view(handle.ns_view) },
            (
                raw_window_handle::RawDisplayHandle::UiKit(_),
                raw_window_handle::RawWindowHandle::UiKit(handle),
            ) => unsafe { raw_window_metal::Layer::from_ui_view(handle.ui_view) },
            _ => {
                return Err(crate::InstanceError::new(format!(
                    "window handle {window_handle:?} is not a Metal-compatible handle"
                )))
            }
        };

        // SAFETY: The layer is an initialized instance of `CAMetalLayer`, and
        // we transfer the retain count to `Retained` using `into_raw`.
        let layer = unsafe {
            Retained::from_raw(layer.into_raw().cast::<CAMetalLayer>().as_ptr()).unwrap()
        };

        Ok(Surface::new(layer))
    }

    unsafe fn enumerate_adapters(
        &self,
        _surface_hint: Option<&Surface>,
    ) -> Vec<crate::ExposedAdapter<Api>> {
        let devices = objc2_metal::MTLCopyAllDevices();
        let instance_flags = self.flags;
        let mut adapters: Vec<crate::ExposedAdapter<Api>> = devices
            .into_iter()
            .map(|d| AdapterShared::expose(d, instance_flags))
            .collect();
        adapters.sort_by_key(|ad| {
            (
                ad.adapter.shared.private_caps.low_power,
                ad.adapter.shared.private_caps.headless,
            )
        });
        adapters
    }
}

bitflags!(
    /// Similar to `MTLCounterSamplingPoint`, but a bit higher abstracted for our purposes.
    #[derive(Debug, Copy, Clone)]
    pub struct TimestampQuerySupport: u32 {
        /// On creating Metal encoders.
        const STAGE_BOUNDARIES = 1 << 1;
        /// Within existing draw encoders.
        const ON_RENDER_ENCODER = Self::STAGE_BOUNDARIES.bits() | (1 << 2);
        /// Within existing dispatch encoders.
        const ON_COMPUTE_ENCODER = Self::STAGE_BOUNDARIES.bits() | (1 << 3);
        /// Within existing blit encoders.
        const ON_BLIT_ENCODER = Self::STAGE_BOUNDARIES.bits() | (1 << 4);

        /// Within any wgpu render/compute pass.
        const INSIDE_WGPU_PASSES = Self::ON_RENDER_ENCODER.bits() | Self::ON_COMPUTE_ENCODER.bits();
    }
);

#[allow(dead_code)]
struct CapabilitiesQuery {
    msl_version: MTLLanguageVersion,
    fragment_rw_storage: bool,
    read_write_texture_tier: MTLReadWriteTextureTier,
    msaa_desktop: bool,
    msaa_apple3: bool,
    msaa_apple7: bool,
    resource_heaps: bool,
    argument_buffers: Option<MTLArgumentBuffersTier>,
    mutable_comparison_samplers: bool,
    sampler_clamp_to_border: bool,
    indirect_draw_dispatch: bool,
    base_vertex_first_instance_drawing: bool,
    dual_source_blending: bool,
    low_power: bool,
    headless: bool,
    layered_rendering: bool,
    function_specialization: bool,
    depth_clip_mode: bool,
    texture_cube_array: bool,
    supports_float_filtering: bool,
    format_depth24_stencil8: bool,
    format_depth32_stencil8_filter: bool,
    format_depth32_stencil8_none: bool,
    format_min_srgb_channels: u8,
    format_b5: bool,
    format_bc: bool,
    format_eac_etc: bool,
    format_astc: bool,
    format_astc_hdr: bool,
    format_astc_3d: bool,
    format_any8_unorm_srgb_all: bool,
    format_any8_unorm_srgb_no_write: bool,
    format_any8_snorm_all: bool,
    format_r16_norm_all: bool,
    format_r32_all: bool,
    format_r32_no_write: bool,
    format_r32float_no_write_no_filter: bool,
    format_r32float_no_filter: bool,
    format_r32float_all: bool,
    format_rgba8_srgb_all: bool,
    format_rgba8_srgb_no_write: bool,
    format_rgb10a2_unorm_all: bool,
    format_rgb10a2_unorm_no_write: bool,
    format_rgb10a2_uint_write: bool,
    format_rg11b10_all: bool,
    format_rg11b10_no_write: bool,
    format_rgb9e5_all: bool,
    format_rgb9e5_no_write: bool,
    format_rgb9e5_filter_only: bool,
    format_rg32_color: bool,
    format_rg32_color_write: bool,
    format_rg32float_all: bool,
    format_rg32float_color_blend: bool,
    format_rg32float_no_filter: bool,
    format_rgba32int_color: bool,
    format_rgba32int_color_write: bool,
    format_rgba32float_color: bool,
    format_rgba32float_color_write: bool,
    format_rgba32float_all: bool,
    format_depth16unorm: bool,
    format_depth16unorm_filter: bool,
    format_depth32float_filter: bool,
    format_depth32float_none: bool,
    format_bgr10a2_all: bool,
    format_bgr10a2_no_write: bool,
    max_textures_per_stage: (ResourceIndex, ResourceIndex),
    max_binding_array_elements: ResourceIndex,
    max_sampler_binding_array_elements: ResourceIndex,
    buffer_alignment: u64,
    constant_buffer_offset_alignment: u32,
    max_buffer_size: u64,
    max_texture_size: u64,
    max_texture_3d_size: u64,
    max_texture_layers: u64,
    max_fragment_input_components: u64,
    max_color_render_targets: u8,
    max_color_attachment_bytes_per_sample: u8,
    max_inter_stage_shader_variables: u32,
    max_threads_per_group: u32,
    max_total_threadgroup_memory: u32,
    sample_count_mask: crate::TextureFormatCapabilities,
    supports_debug_markers: bool,
    supports_binary_archives: bool,
    supports_arrays_of_textures: bool,
    supports_arrays_of_textures_write: bool,
    supports_depth_clip_control: bool,
    supports_shader_primitive_index: bool,
    has_unified_memory: Option<bool>,
    timestamp_query_support: TimestampQuerySupport,
    supports_simd_scoped_operations: bool,
    supports_cooperative_matrix: bool,
    int64: bool,
    int64_atomics_min_max: bool,
    float_atomics: bool,
    mesh_shaders: bool,
    max_task_workgroup_count: u32,
    max_mesh_workgroup_count: u32,
    max_task_payload_size: u32,
    supported_vertex_amplification_factor: u32,
    shader_barycentrics: bool,
    supports_memoryless_storage: bool,
    supports_raytracing: bool,
    shader_per_vertex: bool,
    supports_multisample_array: bool,
    /// Static preconditions for lowering multi-draws to render ICBs; see
    /// `PrivateCapabilities::indirect_command_buffers_rendering`.
    indirect_command_buffers_rendering: bool,
    indirect_command_buffers_mesh: bool,
    /// Whether `optimizeIndirectCommandBuffer` is worth a blit pass on this GPU.
    indirect_command_buffers_optimize: bool,
    supports_debug_printf: bool,
    texture_component_swizzle: bool,
    gpu_architecture: GpuArchitecture,
}

#[derive(Debug)]
struct PrivateCapabilities {
    msl_version: MTLLanguageVersion,
    low_power: bool,
    headless: bool,
    has_unified_memory: Option<bool>,
    timestamp_query_support: TimestampQuerySupport,
    supports_memoryless_storage: bool,
    mesh_shaders: bool,
    /// Whether multi-draws may lower to render ICBs. False under
    /// `InstanceFlags::STRICT_WEBGPU_COMPLIANCE`.
    indirect_command_buffers_rendering: bool,
    indirect_command_buffers_mesh: bool,
    /// Whether `optimizeIndirectCommandBuffer` is worth a blit pass on this GPU.
    indirect_command_buffers_optimize: bool,
    supports_debug_printf: bool,
    texture_component_swizzle: bool,
    gpu_architecture: GpuArchitecture,
}

#[derive(Debug)]
enum GpuArchitecture {
    // The OS or the device's class has no `architecture` property.
    Unqueried,
    // The device names no GPU: the iOS simulator's `MTLSimDevice` answers nil
    // or an empty name, and the paravirtual GPU of a macOS virtual machine
    // answers an AIR target such as `air64_v27`.
    Virtual,
    Named(String),
}

impl GpuArchitecture {
    fn name(&self) -> Option<&str> {
        match self {
            Self::Named(name) => Some(name),
            Self::Unqueried | Self::Virtual => None,
        }
    }

    // On the simulator Metal fails an assertion in `MTLLoader` when it
    // serializes a binary archive. On the paravirtual GPU it traps in
    // `VariantEntry::insertVariant` when it adds a pipeline to an archive
    // loaded from disk.
    fn supports_binary_archives(&self) -> bool {
        !matches!(self, Self::Virtual)
    }
}

#[derive(Debug)]
struct PrivateTextureFormatCapabilities {
    read_write_texture_tier: MTLReadWriteTextureTier,
    sample_count_mask: crate::TextureFormatCapabilities,
    int64_atomics_min_max: bool,
    msaa_desktop: bool,
    msaa_apple3: bool,
    msaa_apple7: bool,
    format_r32float_all: bool,
    format_rgba8_srgb_all: bool,
    format_rgb10a2_uint_write: bool,
    format_rgb10a2_unorm_all: bool,
    format_rg11b10_all: bool,
    format_rg32float_all: bool,
    format_rgba32float_all: bool,
    format_depth16unorm: bool,
    format_depth16unorm_filter: bool,
    format_depth32float_filter: bool,
    format_depth24_stencil8: bool,
    format_bc: bool,
    format_eac_etc: bool,
    format_astc: bool,
    format_astc_hdr: bool,
}

#[derive(Clone, Debug)]
struct PrivateDisabilities {
    /// Near depth is not respected properly on some Intel GPUs.
    broken_viewport_near_depth: bool,
    /// Multi-target clears don't appear to work properly on Intel GPUs.
    #[allow(dead_code)]
    broken_layered_clear_image: bool,
}

#[derive(Debug)]
struct Settings {
    retain_command_buffer_references: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            // `wgpu-core` keeps submitted resources alive until the signal
            // fence completes. `CommandBuffer` holds HAL-created objects
            // (`_icb_resources` plus `_retained_textures` and
            // `retained_residency_sets`). Skipping Metal's retain list cuts
            // per-device `MTLResourceListPool` growth.
            retain_command_buffer_references: false,
        }
    }
}

#[derive(Debug)]
struct AdapterShared {
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    disabilities: PrivateDisabilities,
    private_caps: PrivateCapabilities,
    private_texture_format_caps: PrivateTextureFormatCapabilities,
    settings: Settings,
    presentation_timer: time::PresentationTimer,
    instance_flags: wgt::InstanceFlags,
    use_debug_printf: atomic::AtomicBool,
}

#[cfg(send_sync)]
static_assertions::assert_impl_all!(AdapterShared: Send, Sync);

impl AdapterShared {
    fn new(
        device: Retained<ProtocolObject<dyn MTLDevice>>,
        capabilities_query: CapabilitiesQuery,
        instance_flags: wgt::InstanceFlags,
    ) -> Self {
        let private_texture_format_caps = capabilities_query.private_texture_format_capabilities();
        let mut private_caps = capabilities_query.into_private_capabilities();
        // Cranpose: no device lowers multi-draws to ICBs. The lowering runs a
        // GPU probe when a device opens and compiles a second state for every
        // render pipeline, which misses the prebuilt binary archives, and
        // Cranpose issues no multi-draws. Multi-draws take the per-draw loop,
        // as before wgpu 31.
        private_caps.indirect_command_buffers_rendering = false;
        private_caps.indirect_command_buffers_mesh = false;
        log::debug!("{private_caps:#?}");
        log::debug!("{private_texture_format_caps:#?}");

        Self {
            disabilities: PrivateDisabilities::new(&device),
            private_caps,
            private_texture_format_caps,
            device,
            settings: Settings::default(),
            presentation_timer: time::PresentationTimer::new(),
            instance_flags,
            use_debug_printf: atomic::AtomicBool::new(false),
        }
    }

    /// Label for a Metal object this backend creates on its own behalf.
    /// wgpu-core already drops the labels it hands down under
    /// [`wgt::InstanceFlags::DISCARD_HAL_LABELS`]; this applies the same flag
    /// to the backend's own.
    fn hal_label(&self, label: &str) -> Option<Retained<NSString>> {
        (!self
            .instance_flags
            .contains(wgt::InstanceFlags::DISCARD_HAL_LABELS))
        .then(|| NSString::from_str(label))
    }

    fn expose(
        device: Retained<ProtocolObject<dyn MTLDevice>>,
        instance_flags: wgt::InstanceFlags,
    ) -> crate::ExposedAdapter<Api> {
        autoreleasepool(|_| {
            let name = device.name().to_string();
            let capabilities_query = CapabilitiesQuery::new(&device);
            let capabilities = capabilities_query.capabilities(instance_flags);
            let features = capabilities_query.features(&capabilities);
            let shared = AdapterShared::new(device, capabilities_query, instance_flags);
            crate::ExposedAdapter {
                info: wgt::AdapterInfo {
                    name,
                    // These are hardcoded based on typical values for Metal devices
                    //
                    // See <https://github.com/gpuweb/gpuweb/blob/main/proposals/subgroups.md#adapter-info>
                    // for more information.
                    subgroup_min_size: 4,
                    subgroup_max_size: 64,
                    transient_saves_memory: Some(shared.private_caps.supports_memoryless_storage),
                    ..wgt::AdapterInfo::new(shared.private_caps.device_type(), wgt::Backend::Metal)
                },
                features,
                capabilities,
                adapter: Adapter::new(Arc::new(shared)),
            }
        })
    }
}

#[derive(Debug)]
pub struct Adapter {
    shared: Arc<AdapterShared>,
}

#[cfg(send_sync)]
static_assertions::assert_impl_all!(Adapter: Send, Sync);

#[derive(Debug)]
pub struct Queue {
    shared: Arc<QueueShared>,
    timestamp_period: f32,
    /// The device's ICB lowering state, whose pool every submission trims;
    /// see [`icb::IcbContext::release_idle`]. `None` for a queue wrapped from
    /// a raw handle, whose device then only trims when an ICB comes back.
    icb: Option<Arc<icb::IcbContext>>,
}

#[cfg(send_sync)]
static_assertions::assert_impl_all!(Queue: Send, Sync);

impl Queue {
    pub unsafe fn queue_from_raw(
        raw: Retained<ProtocolObject<dyn MTLCommandQueue>>,
        timestamp_period: f32,
    ) -> Self {
        Self {
            shared: Arc::new(QueueShared {
                raw,
                command_buffer_created_not_submitted: atomic::AtomicUsize::new(0),
                pending_waits: Mutex::new(Vec::new()),
                pending_signals: Mutex::new(Vec::new()),
                relay: OnceCell::new(),
            }),
            timestamp_period,
            icb: None,
        }
    }

    pub fn as_raw(&self) -> &ProtocolObject<dyn MTLCommandQueue> {
        &self.shared.raw
    }

    /// Enable strict GPU-side ordering for [`Self::add_wait_event`].
    ///
    /// By default, `add_wait_event` encodes the wait on a separate
    /// internal command buffer. Metal allows independent command
    /// buffers in a queue to overlap on the GPU, so a wait CB does
    /// not strictly gate subsequent user command buffers when those
    /// CBs share no Metal-tracked resources with it. Single-stream
    /// pipelines often serialize anyway because the GPU has no other
    /// concurrent work to fill the slot, but mixed workloads (decode
    /// + compute + render) can race.
    ///
    /// When enabled, every [`crate::CommandEncoder::begin_encoding`]
    /// pre-encodes a wait on an internal `MTLSharedEvent` at the start
    /// of the new command buffer; every [`crate::Queue::submit`] then
    /// signals that event after draining the staged external waits.
    /// All command buffers since the previous submit are released in
    /// lockstep once the foreign signals arrive, regardless of GPU
    /// concurrency.
    ///
    /// Costs one extra `encodeWaitForEvent` per command buffer plus
    /// one extra internal command buffer per submit on this queue.
    /// Other queues are unaffected.
    ///
    /// Idempotent. Cannot be disabled - once enabled, the queue stays
    /// in strict mode for its lifetime, since command buffers already
    /// encoded would be stranded if the relay stopped firing.
    pub fn enable_strict_event_sync(&self) -> Result<(), crate::DeviceError> {
        if self.shared.relay.get().is_some() {
            return Ok(());
        }
        let event = self
            .shared
            .raw
            .device()
            .newSharedEvent()
            .ok_or(crate::DeviceError::OutOfMemory)?;
        let _ = self.shared.relay.set(Relay {
            event,
            next_release_value: atomic::AtomicU64::new(1),
            commit_lock: Mutex::new(()),
        });
        Ok(())
    }

    /// Stage an `MTLCommandBuffer::encodeWaitForEvent(event, value)` for
    /// the next [`crate::Queue::submit`]. Lets external producers be waited
    /// on without a CPU block.
    ///
    /// By default the wait is encoded onto a dedicated internal command
    /// buffer committed before the submit's user CBs - best-effort under
    /// cross-CB GPU concurrency, see [`Self::enable_strict_event_sync`]
    /// for strict gating. With strict mode enabled, the wait is chained
    /// through an internal relay event that gates every user command
    /// buffer encoded since the previous submit.
    ///
    /// Staging is queue-wide, not per-thread or per-submit: any
    /// `add_wait_event` call is consumed by whichever
    /// [`crate::Queue::submit`] runs next on this queue. If you stage
    /// events from multiple threads, coordinate the staging and the
    /// submit yourself, or another thread's submit may drain your
    /// pending waits.
    pub fn add_wait_event(&self, event: Retained<ProtocolObject<dyn MTLSharedEvent>>, value: u64) {
        self.shared.pending_waits.lock().push((event, value));
    }

    /// Remove `event` from the pending wait list if it is still present.
    /// Returns `true` if it was found and removed.
    pub fn remove_wait_event(&self, event: &ProtocolObject<dyn MTLSharedEvent>) -> bool {
        let target: *const ProtocolObject<dyn MTLSharedEvent> = event;
        let mut waits = self.shared.pending_waits.lock();
        let before = waits.len();
        waits.retain(|(e, _)| Retained::as_ptr(e) != target);
        waits.len() != before
    }

    /// Stage an `MTLCommandBuffer::encodeSignalEvent(event, value)` for
    /// the next [`crate::Queue::submit`]. The signal is encoded after
    /// the submit's own completion signal, so a foreign API waiting on
    /// `(event, value)` observes the wgpu work as done.
    ///
    /// Staging is queue-wide, not per-thread or per-submit: see
    /// [`Self::add_wait_event`] for the threading caveat.
    pub fn add_signal_event(
        &self,
        event: Retained<ProtocolObject<dyn MTLSharedEvent>>,
        value: u64,
    ) {
        self.shared.pending_signals.lock().push((event, value));
    }

    /// Remove `event` from the pending signal list if it is still present.
    /// Returns `true` if it was found and removed.
    pub fn remove_signal_event(&self, event: &ProtocolObject<dyn MTLSharedEvent>) -> bool {
        let target: *const ProtocolObject<dyn MTLSharedEvent> = event;
        let mut signals = self.shared.pending_signals.lock();
        let before = signals.len();
        signals.retain(|(e, _)| Retained::as_ptr(e) != target);
        signals.len() != before
    }
}

type PendingEvents = Mutex<Vec<(Retained<ProtocolObject<dyn MTLSharedEvent>>, u64)>>;

/// Internal relay used by [`Queue::enable_strict_event_sync`] to chain
/// staged waits across all CBs in a submit.
///
/// `begin_encoding` reads `next_release_value` and pre-encodes
/// `encodeWaitForEvent(event, expected)` at the start of each CB.
/// `submit` claims the value via `fetch_add`, encodes the foreign
/// waits + `encodeSignalEvent(event, claimed)` on a wait CB, and
/// commits it. `commit_lock` serializes the claim+commit pair so
/// concurrent submits land their signals in monotonic *commit* order
/// on the CPU. GPU-side execution of the resulting wait CBs may still
/// reorder under concurrency; see the comment in `submit` for why
/// that's harmless.
#[derive(Debug)]
struct Relay {
    event: Retained<ProtocolObject<dyn MTLSharedEvent>>,
    next_release_value: atomic::AtomicU64,
    commit_lock: Mutex<()>,
}

#[derive(Debug)]
pub struct QueueShared {
    raw: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    // Tracks command buffers created via `CommandEncoder::begin_encoding` that
    // have not yet been submitted or discarded. Used to proactively fail
    // before hitting Metal's `maxCommandBufferCount`.
    //
    // (In a few places we call `.commandBuffer{,WithUnretainedReferences}` directly
    // to create command buffers for internal purposes. In those cases we always
    // commit the buffer immediately, so we don't adjust the counter for them.)
    command_buffer_created_not_submitted: atomic::AtomicUsize,
    pending_waits: PendingEvents,
    pending_signals: PendingEvents,
    relay: OnceCell<Relay>,
}

#[derive(Debug)]
pub struct Device {
    shared: Arc<AdapterShared>,
    features: wgt::Features,
    counters: Arc<wgt::HalCounters>,
    limits: wgt::Limits,
    /// Set up when the device is opened; `None` when multi-draws keep the
    /// per-draw loop. See [`icb::IcbContext::new`].
    icb: Option<Arc<icb::IcbContext>>,
}

#[derive(Debug)]
pub struct Surface {
    render_layer: Mutex<Retained<CAMetalLayer>>,
    swapchain_format: RwLock<Option<wgt::TextureFormat>>,
    extent: RwLock<wgt::Extent3d>,
    /// Whether the hosting window has been visible at some point, see `acquire_texture`.
    #[cfg(target_os = "macos")]
    has_been_visible: atomic::AtomicBool,
    drawable_ids: Mutex<surface::DrawableIds>,
}

unsafe impl Send for Surface {}
unsafe impl Sync for Surface {}

#[derive(Debug)]
pub struct SurfaceTexture {
    texture: Texture,
    // Useful for UI-intensive applications that are sensitive to
    // window resizing.
    drawable: Retained<ProtocolObject<dyn MTLDrawable>>,
    present_with_transaction: bool,
    /// Per-instance monotonic ID of a live, non-volatile drawable texture.
    /// `IOSurfaceGetID` is reused by macOS/iOS when CoreAnimation drops and
    /// recreates back-buffers (`removeBackBuffers`), so object lifetime and
    /// purgeable state are checked instead.
    image_id: Option<u64>,
}

impl crate::DynSurfaceTexture for SurfaceTexture {
    fn image_id(&self) -> Option<u64> {
        self.image_id
    }
}

impl core::borrow::Borrow<Texture> for SurfaceTexture {
    fn borrow(&self) -> &Texture {
        &self.texture
    }
}

impl core::borrow::Borrow<dyn crate::DynTexture> for SurfaceTexture {
    fn borrow(&self) -> &dyn crate::DynTexture {
        &self.texture
    }
}

unsafe impl Send for SurfaceTexture {}
unsafe impl Sync for SurfaceTexture {}

impl crate::Queue for Queue {
    type A = Api;

    unsafe fn submit(
        &self,
        command_buffers: &[&CommandBuffer],
        _surface_textures: &[&SurfaceTexture],
        (signal_fence, signal_value): (&Fence, crate::FenceValue),
    ) -> Result<(), crate::DeviceError> {
        if let Some(ref icb) = self.icb {
            icb.release_idle();
        }
        autoreleasepool(|_| {
            // Drain caller-staged waits onto a dedicated command buffer
            // committed before the user CBs.
            //
            // When strict event sync is enabled, this CB also signals
            // the relay event to release every user CB encoded since
            // the previous submit (see `Queue::enable_strict_event_sync`).
            // The `commit_lock` is held across `fetch_add` + `commit` so
            // concurrent submits land their relay signals in monotonic
            // *commit* order on the CPU side; otherwise a later-claimed
            // signal could commit first and the subsequent backward
            // signal would temporarily regress the relay's signaledValue.
            //
            // GPU-side ordering across independent wait CBs remains
            // best-effort: Metal may run them in parallel, so a wait CB
            // with foreign waits can fire its signal after a later
            // submit's wait-free signal. CBs already released stay
            // released (`MTLSharedEvent` waits are `>=`), and future
            // submits' signals catch the value back up, so the regression
            // is harmless - but users wanting strict GPU-side ordering
            // across concurrent submits must serialize submits themselves.
            //
            // Without strict mode, we only emit a wait CB when there are
            // pending waits - keeps the common-case submit overhead-free.
            {
                let relay = self.shared.relay.get();
                let mut waits = self.shared.pending_waits.lock();
                if relay.is_some() || !waits.is_empty() {
                    let _commit_guard = relay.map(|r| r.commit_lock.lock());
                    // We do not bother adjusting `command_buffer_created_not_submitted`
                    // because we immediately commit this buffer.
                    let wait_cb = self
                        .shared
                        .raw
                        .commandBufferWithUnretainedReferences()
                        .ok_or(crate::DeviceError::Lost)?;
                    wait_cb.setLabel(Some(ns_string!("(wgpu internal) Wait")));
                    for (event, value) in waits.drain(..) {
                        wait_cb.encodeWaitForEvent_value(event.as_ref(), value);
                    }
                    if let Some(relay) = relay {
                        let release = relay
                            .next_release_value
                            .fetch_add(1, atomic::Ordering::AcqRel);
                        wait_cb.encodeSignalEvent_value(relay.event.as_ref(), release);
                    }
                    wait_cb.commit();
                }
            }

            let extra_command_buffer = {
                let fence_sync = Arc::clone(&signal_fence.sync);
                let block = block2::RcBlock::new(move |_cmd_buf| {
                    let mut value = fence_sync.0.lock();
                    *value = (*value).max(signal_value);
                    drop(value);
                    fence_sync.1.notify_all();
                });

                let raw = match command_buffers.last() {
                    Some(&cmd_buf) => cmd_buf.raw.clone(),
                    None => {
                        // We do not bother adjusting `command_buffer_created_not_submitted`
                        // because we immediately commit this buffer.
                        self.shared
                            .raw
                            .commandBufferWithUnretainedReferences()
                            .ok_or(crate::DeviceError::Lost)?
                    }
                };
                raw.setLabel(Some(ns_string!("(wgpu internal) Signal")));
                unsafe { raw.addCompletedHandler(block2::RcBlock::as_ptr(&block)) };

                if let Some(shared_event) = &signal_fence.shared_event {
                    raw.encodeSignalEvent_value(shared_event.as_ref(), signal_value);
                }

                // Drain caller-staged signals after our own signal so each
                // additional event value publishes once the submit completes.
                {
                    let mut signals = self.shared.pending_signals.lock();
                    for (event, value) in signals.drain(..) {
                        raw.encodeSignalEvent_value(event.as_ref(), value);
                    }
                }

                // only return an extra one if it's extra
                match command_buffers.last() {
                    Some(_) => None,
                    None => Some(raw),
                }
            };

            for cmd_buffer in command_buffers {
                cmd_buffer.raw.commit();
                // One command buffer per `end_encoding` call moves from the
                // "created but not yet submitted" bucket into the submitted
                // set, so update the counter.
                let previous = self
                    .shared
                    .command_buffer_created_not_submitted
                    .fetch_sub(1, atomic::Ordering::AcqRel);
                debug_assert!(previous > 0);
            }

            if let Some(raw) = extra_command_buffer {
                raw.commit();
            }
            Ok(())
        })
    }
    unsafe fn present(
        &self,
        _surface: &Surface,
        texture: SurfaceTexture,
        _damage_rects: &[wgt::Rect<u32>],
    ) -> Result<(), crate::SurfaceError> {
        autoreleasepool(|_| {
            // We do not bother adjusting `command_buffer_created_not_submitted`
            // because we immediately commit this buffer.
            let command_buffer = self.shared.raw.commandBuffer().unwrap();
            command_buffer.setLabel(Some(ns_string!("(wgpu internal) Present")));

            // https://developer.apple.com/documentation/quartzcore/cametallayer/1478157-presentswithtransaction?language=objc
            if !texture.present_with_transaction {
                command_buffer.presentDrawable(&texture.drawable);
            }

            command_buffer.commit();

            if texture.present_with_transaction {
                command_buffer.waitUntilScheduled();
                texture.drawable.present();
            }
        });
        Ok(())
    }

    unsafe fn copy_presented(&self, surface: &Surface, from: u64, to: &SurfaceTexture) -> bool {
        let Some(from) = surface.presented_texture(from) else {
            return false;
        };
        let to = &to.texture.raw;
        let size = |texture: &ProtocolObject<dyn MTLTexture>| MTLSize {
            width: texture.width(),
            height: texture.height(),
            depth: 1,
        };
        if size(&from) != size(to) || from.pixelFormat() != to.pixelFormat() {
            return false;
        }
        autoreleasepool(|_| {
            // Committed at once, as in `present`.
            let command_buffer = self.shared.raw.commandBuffer().unwrap();
            command_buffer.setLabel(Some(ns_string!("(wgpu internal) Copy Presented Image")));
            let encoder = command_buffer.blitCommandEncoder().unwrap();
            let origin = MTLOrigin { x: 0, y: 0, z: 0 };
            unsafe {
                encoder.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
                    &from, 0, 0, origin, size(&from), to, 0, 0, origin,
                );
            }
            encoder.endEncoding();
            command_buffer.commit();
        });
        true
    }

    unsafe fn get_timestamp_period(&self) -> f32 {
        self.timestamp_period
    }

    unsafe fn wait_for_idle(&self) -> Result<(), crate::DeviceError> {
        autoreleasepool(|_| {
            let command_buffer = self
                .shared
                .raw
                .commandBufferWithUnretainedReferences()
                .unwrap();
            command_buffer.setLabel(Some(ns_string!("(wgpu internal) wait_for_idle")));
            command_buffer.commit();
            command_buffer.waitUntilCompleted();
        });
        Ok(())
    }
}

#[derive(Debug)]
pub struct Buffer {
    raw: Retained<ProtocolObject<dyn MTLBuffer>>,
}

unsafe impl Send for Buffer {}
unsafe impl Sync for Buffer {}

impl crate::DynBuffer for Buffer {}

impl Buffer {
    fn as_raw(&self) -> NonNull<ProtocolObject<dyn MTLBuffer>> {
        unsafe { NonNull::new_unchecked(Retained::as_ptr(&self.raw) as *mut _) }
    }

    pub fn raw_handle(&self) -> &ProtocolObject<dyn MTLBuffer> {
        &self.raw
    }
}

#[derive(Debug)]
pub struct Texture {
    /// Should be accessed using [`Texture::raw_plane`]
    raw: Retained<ProtocolObject<dyn MTLTexture>>,
    plane1: Option<Retained<ProtocolObject<dyn MTLTexture>>>,
    format: wgt::TextureFormat,
    raw_type: MTLTextureType,
    array_layers: u32,
    mip_levels: u32,
    copy_size: crate::CopyExtent,

    // The `drop_guard` field must be the last field of this struct so it is dropped last.
    // Do not add new fields after it.
    _drop_guard: Option<crate::DropGuard>,
}

impl Texture {
    /// Panics if called on a multi-plane texture
    pub fn raw_handle(&self) -> &ProtocolObject<dyn MTLTexture> {
        if self.plane1.is_some() {
            panic!("raw_handle called on a multi-plane texture");
        }

        &self.raw
    }

    /// Panics if called on a single-plane texture and `aspect` is [`crate::FormatAspects::PLANE_1`].
    pub fn raw_plane(
        &self,
        aspect: crate::FormatAspects,
    ) -> &Retained<ProtocolObject<dyn MTLTexture>> {
        match aspect {
            crate::FormatAspects::PLANE_1 => self
                .plane1
                .as_ref()
                .expect("plane_texture(PLANE_1) called on a single-plane texture"),
            crate::FormatAspects::PLANE_2 => {
                panic!("plane_texture(PLANE_2) called and 3-plane textures are unsupported")
            }
            _ => &self.raw,
        }
    }
}

impl crate::DynTexture for Texture {}

unsafe impl Send for Texture {}
unsafe impl Sync for Texture {}

#[derive(Debug)]
struct AttachmentInfo {
    texture: Retained<ProtocolObject<dyn MTLTexture>>,
    base_mip_level: u32,
    base_array_layer: u32,
}

#[derive(Debug)]
pub struct TextureView {
    attachment: AttachmentInfo,
    raw: Retained<ProtocolObject<dyn MTLTexture>>,
    aspects: crate::FormatAspects,
}

impl crate::DynTextureView for TextureView {}

unsafe impl Send for TextureView {}
unsafe impl Sync for TextureView {}

impl TextureView {
    fn as_raw(&self) -> NonNull<ProtocolObject<dyn MTLTexture>> {
        unsafe { NonNull::new_unchecked(Retained::as_ptr(&self.raw) as *mut _) }
    }
}

#[derive(Debug)]
pub struct Sampler {
    raw: Retained<ProtocolObject<dyn MTLSamplerState>>,
}

impl crate::DynSampler for Sampler {}

#[cfg(send_sync)]
static_assertions::assert_impl_all!(Sampler: Send, Sync);

impl Sampler {
    fn as_raw(&self) -> NonNull<ProtocolObject<dyn MTLSamplerState>> {
        unsafe { NonNull::new_unchecked(Retained::as_ptr(&self.raw) as *mut _) }
    }
}

#[derive(Debug)]
pub struct BindGroupLayout {
    /// Sorted list of BGL entries.
    entries: Arc<[wgt::BindGroupLayoutEntry]>,
}

impl crate::DynBindGroupLayout for BindGroupLayout {}

#[derive(Clone, Debug, Default)]
struct ResourceData<T> {
    buffers: T,
    textures: T,
    samplers: T,
}

#[derive(Clone, Debug, Default)]
struct MultiStageData<T> {
    vs: T,
    ts: T,
    ms: T,
    fs: T,
    cs: T,
}

const NAGA_STAGES: MultiStageData<naga::ShaderStage> = MultiStageData {
    vs: naga::ShaderStage::Vertex,
    ts: naga::ShaderStage::Task,
    ms: naga::ShaderStage::Mesh,
    fs: naga::ShaderStage::Fragment,
    cs: naga::ShaderStage::Compute,
};

impl<T> ops::Index<naga::ShaderStage> for MultiStageData<T> {
    type Output = T;
    fn index(&self, stage: naga::ShaderStage) -> &T {
        match stage {
            naga::ShaderStage::Vertex => &self.vs,
            naga::ShaderStage::Fragment => &self.fs,
            naga::ShaderStage::Compute => &self.cs,
            naga::ShaderStage::Task => &self.ts,
            naga::ShaderStage::Mesh => &self.ms,
            naga::ShaderStage::RayGeneration
            | naga::ShaderStage::AnyHit
            | naga::ShaderStage::ClosestHit
            | naga::ShaderStage::Miss => unimplemented!(),
        }
    }
}

impl<T> MultiStageData<T> {
    fn map_ref<Y>(&self, fun: impl Fn(&T) -> Y) -> MultiStageData<Y> {
        MultiStageData {
            vs: fun(&self.vs),
            ts: fun(&self.ts),
            ms: fun(&self.ms),
            fs: fun(&self.fs),
            cs: fun(&self.cs),
        }
    }

    fn map<Y>(self, fun: impl Fn(T) -> Y) -> MultiStageData<Y> {
        MultiStageData {
            vs: fun(self.vs),
            ts: fun(self.ts),
            ms: fun(self.ms),
            fs: fun(self.fs),
            cs: fun(self.cs),
        }
    }

    /// The iteration order here is load-bearing: `Device::create_bind_group`
    /// uses it to lay out each bind group's flat per-kind resource arrays,
    /// and `CommandEncoder::set_bind_group` uses the same order to compute
    /// each stage's base offset into those arrays.
    fn iter<'a>(&'a self) -> impl Iterator<Item = &'a T> {
        iter::once(&self.vs)
            .chain(iter::once(&self.ts))
            .chain(iter::once(&self.ms))
            .chain(iter::once(&self.fs))
            .chain(iter::once(&self.cs))
    }

    /// See [`Self::iter`].
    fn iter_mut<'a>(&'a mut self) -> impl Iterator<Item = &'a mut T> {
        iter::once(&mut self.vs)
            .chain(iter::once(&mut self.ts))
            .chain(iter::once(&mut self.ms))
            .chain(iter::once(&mut self.fs))
            .chain(iter::once(&mut self.cs))
    }
}

type MultiStageResourceCounters = MultiStageData<ResourceData<ResourceIndex>>;
type MultiStageResources = MultiStageData<naga::back::msl::EntryPointResources>;

#[derive(Debug)]
struct BindGroupLayoutInfo {
    base_resource_indices: MultiStageResourceCounters,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
struct ImmediateDataInfo {
    count: u32,
    buffer_index: ResourceIndex,
}

#[derive(Debug)]
pub struct PipelineLayout {
    bind_group_infos: [Option<BindGroupLayoutInfo>; crate::MAX_BIND_GROUPS],
    immediates_infos: MultiStageData<Option<ImmediateDataInfo>>,
    total_immediates: u32,
    per_stage_map: MultiStageResources,
    binding_array_length_map: FastHashMap<naga::ResourceBinding, u32>,
}

impl crate::DynPipelineLayout for PipelineLayout {}

#[derive(Debug)]
enum BufferLikeResource {
    Buffer {
        ptr: NonNull<ProtocolObject<dyn MTLBuffer>>,
        offset: wgt::BufferAddress,
        dynamic_index: Option<u32>,

        /// The buffer's size, if it is a [`Storage`] binding. Otherwise `None`.
        ///
        /// Buffers with the [`wgt::BufferBindingType::Storage`] binding type can
        /// hold WGSL runtime-sized arrays. When one does, we must pass its size to
        /// shader entry points to implement bounds checks and WGSL's `arrayLength`
        /// function. See `device::CompiledShader::sized_bindings` for details.
        ///
        /// [`Storage`]: wgt::BufferBindingType::Storage
        binding_size: Option<wgt::BufferSize>,

        binding_location: u32,
    },

    /// Bindless storage `binding_array`: one argument [`MTLBuffer`] (pointer table) plus element
    /// byte sizes `(array index, size)` for `_buffer_sizes` / runtime-sized arrays.
    ///
    /// [`MTLBuffer`]: objc2_metal::MTLBuffer
    StorageBindingArray {
        ptr: NonNull<ProtocolObject<dyn MTLBuffer>>,
        array_element_sizes: Vec<(u32, wgt::BufferSize)>,
        binding_location: u32,
    },
    AccelerationStructure(NonNull<ProtocolObject<dyn MTLAccelerationStructure>>),
}

#[derive(Debug)]
struct UseResourceInfo {
    uses: MTLResourceUsage,
    stages: MTLRenderStages,
    visible_in_compute: bool,
}

impl Default for UseResourceInfo {
    fn default() -> Self {
        Self {
            uses: MTLResourceUsage::empty(),
            stages: MTLRenderStages::empty(),
            visible_in_compute: false,
        }
    }
}

#[derive(Debug, Default)]
pub struct BindGroup {
    counters: MultiStageResourceCounters,
    buffers: Vec<BufferLikeResource>,
    samplers: Vec<NonNull<ProtocolObject<dyn MTLSamplerState>>>,
    textures: Vec<NonNull<ProtocolObject<dyn MTLTexture>>>,

    argument_buffers: Vec<Retained<ProtocolObject<dyn MTLBuffer>>>,
    resources_to_use: HashMap<NonNull<ProtocolObject<dyn MTLResource>>, UseResourceInfo>,
}

impl crate::DynBindGroup for BindGroup {}

unsafe impl Send for BindGroup {}
unsafe impl Sync for BindGroup {}

#[derive(Debug)]
pub enum ShaderModuleSource {
    Naga(crate::NagaShader),
    Passthrough(PassthroughShader),
}

#[derive(Debug)]
pub struct PassthroughShader {
    pub library: Retained<ProtocolObject<dyn MTLLibrary>>,
    pub num_workgroups: HashMap<String, (u32, u32, u32)>,
    pub expects_prebuilt_archive: bool,
}

#[cfg(send_sync)]
static_assertions::assert_impl_all!(PassthroughShader: Send, Sync);

#[derive(Debug)]
pub struct ShaderModule {
    source: ShaderModuleSource,
    runtime_checks: wgt::ShaderRuntimeChecks,
}

impl crate::DynShaderModule for ShaderModule {}

#[derive(Debug)]
struct PipelineStageInfo {
    #[allow(dead_code)]
    library: Option<Retained<ProtocolObject<dyn MTLLibrary>>>,
    immediates: Option<ImmediateDataInfo>,

    /// The buffer argument table index at which we pass runtime-sized arrays' buffer sizes.
    ///
    /// See `device::CompiledShader::sized_bindings` for more details.
    sizes_slot: Option<naga::back::msl::Slot>,

    /// Bindings of all WGSL `storage` globals that contain runtime-sized arrays.
    ///
    /// See `device::CompiledShader::sized_bindings` for more details.
    sized_bindings: Vec<(naga::ResourceBinding, u32)>,

    /// Info on all bound vertex buffers, shared with the pipeline.
    vertex_buffer_mappings: Arc<[naga::back::msl::VertexBufferMapping]>,

    /// The workgroup size for compute, task or mesh stages
    raw_wg_size: MTLSize,

    /// The workgroup memory sizes for compute task or mesh stages
    work_group_memory_sizes: Vec<u32>,
}

// TODO(madsmtm): Derive this when a release with
// https://github.com/madsmtm/objc2/issues/804 is available (likely 0.4).
impl Default for PipelineStageInfo {
    fn default() -> Self {
        Self {
            library: Default::default(),
            immediates: Default::default(),
            sizes_slot: Default::default(),
            sized_bindings: Default::default(),
            vertex_buffer_mappings: Default::default(),
            raw_wg_size: MTLSize {
                width: 0,
                height: 0,
                depth: 0,
            },
            work_group_memory_sizes: Default::default(),
        }
    }
}

impl PipelineStageInfo {
    fn clear(&mut self) {
        self.immediates = None;
        self.sizes_slot = None;
        self.sized_bindings.clear();
        self.vertex_buffer_mappings = Default::default();
        self.library = None;
        self.work_group_memory_sizes.clear();
        self.raw_wg_size = MTLSize {
            width: 0,
            height: 0,
            depth: 0,
        };
    }

    fn assign_from(&mut self, other: &Self) {
        self.immediates = other.immediates;
        self.sizes_slot = other.sizes_slot;
        self.sized_bindings.clear();
        self.sized_bindings.extend_from_slice(&other.sized_bindings);
        self.vertex_buffer_mappings = Arc::clone(&other.vertex_buffer_mappings);
        self.library = Some(other.library.as_ref().unwrap().clone());
        self.raw_wg_size = other.raw_wg_size;
        self.work_group_memory_sizes.clear();
        self.work_group_memory_sizes
            .extend_from_slice(&other.work_group_memory_sizes);
    }
}

#[derive(Debug)]
pub struct RenderPipeline {
    raw: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    /// ICB-capable variant of `raw`, used only to execute multi-draws lowered
    /// to ICBs; `None` when the device doesn't lower multi-draws or Metal
    /// rejects the variant.
    icb_raw: Option<Retained<ProtocolObject<dyn MTLRenderPipelineState>>>,
    vs_info: Option<PipelineStageInfo>,
    fs_info: Option<PipelineStageInfo>,
    ts_info: Option<PipelineStageInfo>,
    ms_info: Option<PipelineStageInfo>,
    raw_primitive_type: MTLPrimitiveType,
    raw_triangle_fill_mode: MTLTriangleFillMode,
    raw_front_winding: MTLWinding,
    raw_cull_mode: MTLCullMode,
    raw_depth_clip_mode: Option<MTLDepthClipMode>,
    depth_stencil: Option<(
        Retained<ProtocolObject<dyn MTLDepthStencilState>>,
        wgt::DepthBiasState,
    )>,
}

#[cfg(send_sync)]
static_assertions::assert_impl_all!(RenderPipeline: Send, Sync);

impl crate::DynRenderPipeline for RenderPipeline {}

#[derive(Debug)]
pub struct ComputePipeline {
    raw: Retained<ProtocolObject<dyn MTLComputePipelineState>>,
    cs_info: PipelineStageInfo,
}

#[cfg(send_sync)]
static_assertions::assert_impl_all!(ComputePipeline: Send, Sync);

impl crate::ComputePipeline for ComputePipeline {
    fn get_subgroup_size(&self) -> Option<u32> {
        self.raw.threadExecutionWidth().try_into().ok()
    }
}

#[derive(Debug)]
pub struct RayTracingPipeline {}

impl crate::DynRayTracingPipeline for RayTracingPipeline {}

#[derive(Debug, Clone)]
pub struct QuerySet {
    raw_buffer: Retained<ProtocolObject<dyn MTLBuffer>>,
    //Metal has a custom buffer for counters.
    counter_sample_buffer: Option<Retained<ProtocolObject<dyn MTLCounterSampleBuffer>>>,
    ty: wgt::QueryType,
}

impl crate::DynQuerySet for QuerySet {}

unsafe impl Send for QuerySet {}
unsafe impl Sync for QuerySet {}

#[derive(Debug)]
pub struct Fence {
    sync: Arc<(wgpu_sync::CondvarMutex<crate::FenceValue>, Condvar)>,
    shared_event: Option<Retained<ProtocolObject<dyn MTLSharedEvent>>>,
}

impl crate::DynFence for Fence {}

unsafe impl Send for Fence {}
unsafe impl Sync for Fence {}

impl Fence {
    fn get_latest(&self) -> crate::FenceValue {
        *self.sync.0.lock()
    }

    pub fn raw_shared_event(&self) -> Option<&ProtocolObject<dyn MTLSharedEvent>> {
        self.shared_event.as_deref()
    }
}

struct IndexState {
    buffer_ptr: NonNull<ProtocolObject<dyn MTLBuffer>>,
    offset: wgt::BufferAddress,
    stride: wgt::BufferAddress,
    raw_type: MTLIndexType,
}

#[derive(Default)]
struct Temp {
    binding_sizes: Vec<u32>,
    icb_argument_encoders: icb::IcbArgumentEncoderCache,
}

// Any state in this struct that may be dirty after an abandoned encoding must
// be reset in `discard_encoding` for possible encoder reuse.
struct CommandState {
    blit: Option<Retained<ProtocolObject<dyn MTLBlitCommandEncoder>>>,
    acceleration_structure_builder:
        Option<Retained<ProtocolObject<dyn MTLAccelerationStructureCommandEncoder>>>,
    render: Option<Retained<ProtocolObject<dyn MTLRenderCommandEncoder>>>,
    compute: Option<Retained<ProtocolObject<dyn MTLComputeCommandEncoder>>>,
    render_pipeline: Option<Retained<ProtocolObject<dyn MTLRenderPipelineState>>>,
    render_pipeline_icb: Option<Retained<ProtocolObject<dyn MTLRenderPipelineState>>>,
    raw_primitive_type: MTLPrimitiveType,
    index: Option<IndexState>,
    stage_infos: MultiStageData<PipelineStageInfo>,

    /// Sizes of currently bound [`wgt::BufferBindingType::Storage`] buffers.
    ///
    /// Specifically:
    ///
    /// - The keys are [`ResourceBinding`] values (that is, the WGSL `@group`
    ///   and `@binding` attributes) for `var<storage>` global variables in the
    ///   current module that contain runtime-sized arrays.
    ///
    /// - The values are the actual sizes of the buffers currently bound to
    ///   provide those globals' contents, which are needed to implement bounds
    ///   checks and the WGSL `arrayLength` function.
    ///
    /// For each stage `S` in `stage_infos`, we consult this to find the sizes
    /// of the buffers listed in `stage_infos.S.sized_bindings`, which we must
    /// pass to the entry point.
    ///
    /// See `device::CompiledShader::sized_bindings` for more details.
    ///
    /// [`ResourceBinding`]: naga::ResourceBinding
    storage_buffer_length_map: FastHashMap<(naga::ResourceBinding, u32), wgt::BufferSize>,

    /// Sizes of currently bound vertex buffers.
    ///
    /// Unlike storage buffer bindings, these may have size zero.
    vertex_buffer_size_map: FastHashMap<u32, wgt::BufferAddress>,

    immediates: Vec<u32>,

    /// Timer query that should be executed when the next pass starts.
    pending_timer_queries: Vec<(QuerySet, u32)>,
}

// Any state in this struct that may be dirty after an abandoned encoding must
// be reset in `discard_encoding` for possible encoder reuse.
pub struct CommandEncoder {
    shared: Arc<AdapterShared>,
    queue_shared: Arc<QueueShared>,
    raw_cmd_buf: Option<Retained<ProtocolObject<dyn MTLCommandBuffer>>>,
    state: CommandState,
    temp: Temp,
    counters: Arc<wgt::HalCounters>,
    /// Indirect-command-buffer generation work queued by multi-draw calls
    /// during render-pass recording, encoded (into the command buffer wgpu-core
    /// schedules before the pass) by
    /// [`encode_deferred_multi_draws`](crate::CommandEncoder::encode_deferred_multi_draws).
    deferred_multi_draws: Vec<icb::IcbGenerationRequest>,
    /// Objects that must stay alive until the command buffers recorded by this
    /// encoder finish executing; drained into the next finished
    /// [`CommandBuffer`] so submission keep-alive doesn't depend on
    /// [`Settings::retain_command_buffer_references`].
    deferred_multi_draw_resources: Vec<icb::IcbExecutionResources>,
    // Format-reinterpreted texture views created during blit copies; moved
    // onto the finished `CommandBuffer` so unretained submission stays valid.
    retained_textures: Vec<Retained<ProtocolObject<dyn MTLTexture>>>,
    /// The device's ICB lowering state; see [`Device::icb`].
    icb: Option<Arc<icb::IcbContext>>,
}

impl fmt::Debug for CommandEncoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandEncoder")
            .field("raw_cmd_buf", &self.raw_cmd_buf)
            .finish()
    }
}

unsafe impl Send for CommandEncoder {}
unsafe impl Sync for CommandEncoder {}

#[derive(Debug)]
pub struct CommandBuffer {
    raw: Retained<ProtocolObject<dyn MTLCommandBuffer>>,
    queue_shared: Arc<QueueShared>,
    /// Keeps ICBs and their argument buffers alive for the lifetime of this
    /// command buffer even when Metal is not retaining encoded references.
    _icb_resources: Vec<icb::IcbExecutionResources>,
    _retained_textures: Vec<Retained<ProtocolObject<dyn MTLTexture>>>,
    retained_residency_sets: Mutex<Vec<Retained<ProtocolObject<dyn MTLResidencySet>>>>,
}

impl crate::DynCommandBuffer for CommandBuffer {}

unsafe impl Send for CommandBuffer {}
unsafe impl Sync for CommandBuffer {}

struct BackingArchive {
    path: std::path::PathBuf,
    // Keeps the inode open across OS temp-dir eviction for clean reads and
    // dirty `serializeToURL:error:` calls, without holding archive bytes in RAM.
    file: std::fs::File,
}

impl BackingArchive {
    fn open(path: std::path::PathBuf) -> Option<Self> {
        let file = std::fs::File::open(&path).ok()?;
        Some(Self { path, file })
    }

    fn read_bytes(&mut self) -> Option<Vec<u8>> {
        use std::io::{Read as _, Seek as _, SeekFrom};
        self.file.seek(SeekFrom::Start(0)).ok()?;
        let mut bytes = Vec::new();
        self.file.read_to_end(&mut bytes).ok()?;
        (!bytes.is_empty()).then_some(bytes)
    }

    fn restore_path_if_missing(&mut self) {
        use std::io::{Seek as _, SeekFrom};
        if self.path.exists() || self.file.seek(SeekFrom::Start(0)).is_err() {
            return;
        }
        if let Ok(mut out) = std::fs::File::create(&self.path) {
            if std::io::copy(&mut self.file, &mut out).is_err() {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }

    fn remove(self) {
        drop(self.file);
        let _ = std::fs::remove_file(self.path);
    }
}

struct BackingArchives {
    // Original temp file passed to `MTLBinaryArchiveDescriptor::setUrl`. Kept
    // open and untouched for the archive's lifetime so repeated dirty
    // `serializeToURL:error:` calls can restore the exact URL Metal loaded.
    source: Option<BackingArchive>,
    // Latest temp file written by `serializeToURL:error:` for clean reads.
    saved: Option<BackingArchive>,
}

impl BackingArchives {
    fn new(source: Option<BackingArchive>) -> Self {
        Self {
            source,
            saved: None,
        }
    }

    fn read_bytes(&mut self) -> Option<Vec<u8>> {
        if let Some(saved) = self.saved.as_mut() {
            return saved.read_bytes();
        }
        self.source.as_mut()?.read_bytes()
    }

    fn restore_source_if_missing(&mut self) {
        if let Some(source) = self.source.as_mut() {
            source.restore_path_if_missing();
        }
    }

    fn set_saved(&mut self, saved: BackingArchive) {
        if let Some(old) = self.saved.replace(saved) {
            old.remove();
        }
    }

    fn remove_all(&mut self) {
        if let Some(saved) = self.saved.take() {
            saved.remove();
        }
        if let Some(source) = self.source.take() {
            source.remove();
        }
    }
}

pub struct PipelineCache {
    enabled: bool,
    raw: OnceCell<Option<Retained<ProtocolObject<dyn MTLBinaryArchive>>>>,
    prebuilt: Vec<Retained<ProtocolObject<dyn MTLBinaryArchive>>>,
    lock: RwLock<()>,
    // Metal on macOS 27.2 corrupts an archive that two threads add to at
    // once: its next `serializeToURL:error:` retains a null dispatch object
    // in `materializeAirNTFromOnlineForSlice:entryList:` and crashes.
    add_turn: Mutex<()>,
    dirty: atomic::AtomicBool,
    backing_files: Mutex<BackingArchives>,
}

impl PipelineCache {
    fn loaded_raw(&self) -> Option<&ProtocolObject<dyn MTLBinaryArchive>> {
        self.raw.get().and_then(|opt| opt.as_deref())
    }

    // Records a pipeline its caller compiled just before, in the writable
    // archive. The add finds that compile in Metal's compiler cache, so
    // compiler threads compile side by side and wait only for these short
    // adds, which take turns.
    fn record(
        &self,
        device: &ProtocolObject<dyn MTLDevice>,
        add: impl FnOnce(&ProtocolObject<dyn MTLBinaryArchive>) -> bool,
    ) {
        let Some(archive) = self.writable_raw(device) else {
            return;
        };
        let _serialize = self.lock.read();
        let _turn = self.add_turn.lock();
        if add(archive) {
            self.dirty.store(true, atomic::Ordering::Release);
        }
    }

    fn writable_raw(
        &self,
        device: &ProtocolObject<dyn MTLDevice>,
    ) -> Option<&ProtocolObject<dyn MTLBinaryArchive>> {
        if !self.enabled {
            return None;
        }
        self.raw
            .get_or_init(|| {
                let archive_desc = objc2_metal::MTLBinaryArchiveDescriptor::new();
                device
                    .newBinaryArchiveWithDescriptor_error(&archive_desc)
                    .ok()
            })
            .as_deref()
    }
}

impl Drop for PipelineCache {
    fn drop(&mut self) {
        self.prebuilt.clear();
        let _ = self.raw.take();
        self.backing_files.get_mut().remove_all();
    }
}

impl fmt::Debug for PipelineCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PipelineCache")
            .field("active", &self.loaded_raw().is_some())
            .field("prebuilt_count", &self.prebuilt.len())
            .finish()
    }
}

impl crate::DynPipelineCache for PipelineCache {}
unsafe impl Send for PipelineCache {}
unsafe impl Sync for PipelineCache {}

#[derive(Debug)]
pub struct AccelerationStructure {
    raw: Retained<ProtocolObject<dyn MTLAccelerationStructure>>,
}

impl AccelerationStructure {
    fn as_raw(&self) -> NonNull<ProtocolObject<dyn MTLAccelerationStructure>> {
        unsafe { NonNull::new_unchecked(Retained::as_ptr(&self.raw) as *mut _) }
    }
}

impl crate::DynAccelerationStructure for AccelerationStructure {}
unsafe impl Send for AccelerationStructure {}
unsafe impl Sync for AccelerationStructure {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsType {
    Macos,
    Ios,
    Tvos,
    VisionOs,
}

#[cfg(test)]
#[path = "tests/pipeline_cache_tests.rs"]
mod pipeline_cache_tests;
