//! Public regressions verifying that `Device::create_buffer_from_hal` and
//! `Device::create_buffer` register and destroy HAL buffers (and any internal
//! bind groups created for them) when fallible buffer setup fails, including
//! lazy indirect-call validation initialization.

use std::any::Any;
use std::cell::UnsafeCell;
use std::collections::BTreeSet;
use std::future::Future;
use std::ops::Range;
use std::pin::pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use wgpu::hal;
use wgpu::rwh;
use wgpu::wgt;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Event {
    CreateBuffer(u64),
    AddRawBuffer(u64),
    DestroyBuffer(u64),
    CreateBindGroup { id: u64, label: String },
    DestroyBindGroup(u64),
}

#[derive(Debug, Default)]
struct HookState {
    next_id: u64,
    fail_compute_pipeline: bool,
    fail_bind_group_containing: Option<&'static str>,
    events: Vec<Event>,
    live_buffers: BTreeSet<u64>,
    live_bind_groups: BTreeSet<u64>,
    live_bgls: usize,
    live_pipeline_layouts: usize,
    live_shader_modules: usize,
    live_compute_pipelines: usize,
}

impl HookState {
    fn alloc_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn resource_counts(&self) -> (usize, usize, usize, usize, usize, usize) {
        (
            self.live_buffers.len(),
            self.live_bind_groups.len(),
            self.live_bgls,
            self.live_pipeline_layouts,
            self.live_shader_modules,
            self.live_compute_pipelines,
        )
    }
}

#[derive(Clone, Debug)]
struct TestApi;

#[derive(Debug)]
struct TestInstance;

#[derive(Debug)]
struct TestSurface;

#[derive(Debug)]
struct TestAdapter {
    state: Arc<Mutex<HookState>>,
    timestamp_period: f32,
}

#[derive(Debug)]
struct TestDevice {
    state: Arc<Mutex<HookState>>,
}

impl TestDevice {
    fn lock_state(&self) -> std::sync::MutexGuard<'_, HookState> {
        self.state.lock().unwrap_or_else(|err| err.into_inner())
    }
}

#[derive(Debug)]
struct TestQueue {
    timestamp_period: f32,
}

#[derive(Debug)]
struct TestEncoder;

#[derive(Debug)]
struct TestCommandBuffer;

#[derive(Debug)]
struct TestBuffer {
    id: u64,
    storage: Box<[UnsafeCell<u8>]>,
}

// SAFETY: `wgpu-core` synchronizes buffer mapping access to `storage`.
unsafe impl Send for TestBuffer {}
unsafe impl Sync for TestBuffer {}

impl TestBuffer {
    fn imported(id: u64) -> Self {
        Self {
            id,
            storage: Box::new([]),
        }
    }

    fn allocated(id: u64, size: usize) -> Self {
        let storage = (0..size).map(|_| UnsafeCell::new(0)).collect();
        Self { id, storage }
    }
}

#[derive(Debug)]
struct TestBindGroup {
    id: u64,
}

#[derive(Debug)]
struct TestResource;

#[derive(Debug)]
struct TestFence(AtomicU64);

macro_rules! impl_dyn_resource {
    ($($ty:ty),* $(,)?) => {
        $(
            impl hal::DynResource for $ty {
                fn as_any(&self) -> &dyn Any {
                    self
                }
                fn as_any_mut(&mut self) -> &mut dyn Any {
                    self
                }
            }
        )*
    };
}

impl_dyn_resource!(
    TestInstance,
    TestSurface,
    TestAdapter,
    TestDevice,
    TestQueue,
    TestEncoder,
    TestCommandBuffer,
    TestBuffer,
    TestBindGroup,
    TestResource,
    TestFence,
);

impl hal::DynAccelerationStructure for TestResource {}
impl hal::DynBindGroup for TestBindGroup {}
impl hal::DynBindGroupLayout for TestResource {}
impl hal::DynBuffer for TestBuffer {}
impl hal::DynCommandBuffer for TestCommandBuffer {}
impl hal::ComputePipeline for TestResource {
    fn get_subgroup_size(&self) -> Option<u32> {
        None
    }
}
impl hal::DynFence for TestFence {}
impl hal::DynPipelineCache for TestResource {}
impl hal::DynPipelineLayout for TestResource {}
impl hal::DynQuerySet for TestResource {}
impl hal::DynRenderPipeline for TestResource {}
impl hal::DynRayTracingPipeline for TestResource {}
impl hal::DynSampler for TestResource {}
impl hal::DynShaderModule for TestResource {}
impl hal::DynSurfaceTexture for TestResource {}
impl hal::DynTexture for TestResource {}
impl hal::DynTextureView for TestResource {}

impl std::borrow::Borrow<dyn hal::DynTexture> for TestResource {
    fn borrow(&self) -> &dyn hal::DynTexture {
        self
    }
}

impl hal::Api for TestApi {
    const VARIANT: wgt::Backend = wgt::Backend::Noop;

    type Instance = TestInstance;
    type Surface = TestSurface;
    type Adapter = TestAdapter;
    type Device = TestDevice;
    type Queue = TestQueue;
    type CommandEncoder = TestEncoder;
    type CommandBuffer = TestCommandBuffer;
    type Buffer = TestBuffer;
    type Texture = TestResource;
    type SurfaceTexture = TestResource;
    type TextureView = TestResource;
    type Sampler = TestResource;
    type QuerySet = TestResource;
    type Fence = TestFence;
    type AccelerationStructure = TestResource;
    type PipelineCache = TestResource;
    type BindGroupLayout = TestResource;
    type BindGroup = TestBindGroup;
    type PipelineLayout = TestResource;
    type ShaderModule = TestResource;
    type RenderPipeline = TestResource;
    type RayTracingPipeline = TestResource;
    type ComputePipeline = TestResource;
}

impl hal::Instance for TestInstance {
    type A = TestApi;

    unsafe fn init(_desc: &hal::InstanceDescriptor<'_>) -> Result<Self, hal::InstanceError> {
        unreachable!("adapter is imported directly via create_adapter_from_hal")
    }

    unsafe fn create_surface(
        &self,
        _display_handle: rwh::RawDisplayHandle,
        _window_handle: rwh::RawWindowHandle,
    ) -> Result<TestSurface, hal::InstanceError> {
        unreachable!("surfaces are unused")
    }

    unsafe fn enumerate_adapters(
        &self,
        _surface_hint: Option<&TestSurface>,
    ) -> Vec<hal::ExposedAdapter<TestApi>> {
        unreachable!("adapter is imported directly via create_adapter_from_hal")
    }
}

impl hal::Surface for TestSurface {
    type A = TestApi;

    unsafe fn configure(
        &self,
        _device: &TestDevice,
        _config: &hal::SurfaceConfiguration,
    ) -> Result<(), hal::SurfaceError> {
        unreachable!("surfaces are unused")
    }

    unsafe fn unconfigure(&self, _device: &TestDevice) {
        unreachable!("surfaces are unused")
    }

    unsafe fn acquire_texture(
        &self,
        _timeout: Option<Duration>,
        _fence: &TestFence,
    ) -> Result<hal::AcquiredSurfaceTexture<TestApi>, hal::SurfaceError> {
        unreachable!("surfaces are unused")
    }

    unsafe fn discard_texture(&self, _texture: TestResource) {
        unreachable!("surfaces are unused")
    }
}

impl hal::Adapter for TestAdapter {
    type A = TestApi;

    unsafe fn open(
        &self,
        _features: wgt::Features,
        _limits: &wgt::Limits,
        _memory_hints: &wgt::MemoryHints,
    ) -> Result<hal::OpenDevice<TestApi>, hal::DeviceError> {
        Ok(hal::OpenDevice {
            device: TestDevice {
                state: Arc::clone(&self.state),
            },
            queue: TestQueue {
                timestamp_period: self.timestamp_period,
            },
        })
    }

    unsafe fn texture_format_capabilities(
        &self,
        _format: wgt::TextureFormat,
    ) -> hal::TextureFormatCapabilities {
        hal::TextureFormatCapabilities::empty()
    }

    unsafe fn surface_capabilities(
        &self,
        _surface: &TestSurface,
    ) -> Option<hal::SurfaceCapabilities> {
        None
    }

    unsafe fn get_presentation_timestamp(&self) -> wgt::PresentationTimestamp {
        wgt::PresentationTimestamp::INVALID_TIMESTAMP
    }

    fn get_ordered_buffer_usages(&self) -> wgt::BufferUses {
        wgt::BufferUses::INCLUSIVE | wgt::BufferUses::MAP_WRITE
    }

    fn get_ordered_texture_usages(&self) -> wgt::TextureUses {
        wgt::TextureUses::INCLUSIVE
            | wgt::TextureUses::COLOR_TARGET
            | wgt::TextureUses::DEPTH_WRITE
            | wgt::TextureUses::STENCIL_WRITE
    }
}

impl hal::Queue for TestQueue {
    type A = TestApi;

    unsafe fn submit(
        &self,
        _command_buffers: &[&TestCommandBuffer],
        _surface_textures: &[&TestResource],
        (fence, fence_value): (&TestFence, hal::FenceValue),
    ) -> Result<(), hal::DeviceError> {
        fence.0.store(fence_value, Ordering::Release);
        Ok(())
    }

    unsafe fn present(
        &self,
        _surface: &TestSurface,
        _texture: TestResource,
        _damage_rects: &[wgt::Rect<u32>],
    ) -> Result<(), hal::SurfaceError> {
        Ok(())
    }

    unsafe fn get_timestamp_period(&self) -> f32 {
        self.timestamp_period
    }

    unsafe fn wait_for_idle(&self) -> Result<(), hal::DeviceError> {
        Ok(())
    }
}

impl hal::Device for TestDevice {
    type A = TestApi;

    unsafe fn create_buffer(
        &self,
        desc: &hal::BufferDescriptor,
    ) -> Result<(TestBuffer, wgt::BufferAddress), hal::DeviceError> {
        let size = usize::try_from(desc.size).map_err(|_| hal::DeviceError::OutOfMemory)?;
        let mut state = self.lock_state();
        let id = state.alloc_id();
        assert!(state.live_buffers.insert(id));
        state.events.push(Event::CreateBuffer(id));
        Ok((TestBuffer::allocated(id, size), desc.size))
    }

    unsafe fn destroy_buffer(&self, buffer: TestBuffer) {
        let mut state = self.lock_state();
        assert!(
            state.live_buffers.remove(&buffer.id),
            "destroy_buffer called for unregistered or already-destroyed buffer {}",
            buffer.id
        );
        state.events.push(Event::DestroyBuffer(buffer.id));
    }

    unsafe fn add_raw_buffer(&self, buffer: &TestBuffer) {
        let mut state = self.lock_state();
        assert!(
            state.live_buffers.insert(buffer.id),
            "add_raw_buffer called twice for buffer {}",
            buffer.id
        );
        state.events.push(Event::AddRawBuffer(buffer.id));
    }

    unsafe fn map_buffer(
        &self,
        buffer: &TestBuffer,
        range: hal::MemoryRange,
    ) -> Result<hal::BufferMapping, hal::DeviceError> {
        let start = usize::try_from(range.start).map_err(|_| hal::DeviceError::OutOfMemory)?;
        let end = usize::try_from(range.end).map_err(|_| hal::DeviceError::OutOfMemory)?;
        let slice = buffer
            .storage
            .get(start..end)
            .ok_or(hal::DeviceError::Unexpected)?;
        Ok(hal::BufferMapping {
            ptr: std::ptr::NonNull::new(slice.as_ptr().cast::<u8>().cast_mut()).unwrap(),
            is_coherent: true,
        })
    }

    unsafe fn unmap_buffer(&self, _buffer: &TestBuffer) {}
    unsafe fn flush_mapped_ranges<I>(&self, _buffer: &TestBuffer, _ranges: I) {}
    unsafe fn invalidate_mapped_ranges<I>(&self, _buffer: &TestBuffer, _ranges: I) {}

    unsafe fn create_texture(
        &self,
        _desc: &hal::TextureDescriptor,
    ) -> Result<TestResource, hal::DeviceError> {
        Ok(TestResource)
    }
    unsafe fn destroy_texture(&self, _texture: TestResource) {}
    unsafe fn add_raw_texture(&self, _texture: &TestResource) {}

    unsafe fn create_texture_view(
        &self,
        _texture: &TestResource,
        _desc: &hal::TextureViewDescriptor,
    ) -> Result<TestResource, hal::DeviceError> {
        Ok(TestResource)
    }
    unsafe fn destroy_texture_view(&self, _view: TestResource) {}

    unsafe fn create_sampler(
        &self,
        _desc: &hal::SamplerDescriptor,
    ) -> Result<TestResource, hal::DeviceError> {
        Ok(TestResource)
    }
    unsafe fn destroy_sampler(&self, _sampler: TestResource) {}

    unsafe fn create_command_encoder(
        &self,
        _desc: &hal::CommandEncoderDescriptor<TestQueue>,
    ) -> Result<TestEncoder, hal::DeviceError> {
        Ok(TestEncoder)
    }

    unsafe fn create_bind_group_layout(
        &self,
        _desc: &hal::BindGroupLayoutDescriptor,
    ) -> Result<TestResource, hal::DeviceError> {
        self.lock_state().live_bgls += 1;
        Ok(TestResource)
    }

    unsafe fn destroy_bind_group_layout(&self, _bg_layout: TestResource) {
        let mut state = self.lock_state();
        state.live_bgls = state
            .live_bgls
            .checked_sub(1)
            .expect("bind group layout underflow");
    }

    unsafe fn create_pipeline_layout(
        &self,
        _desc: &hal::PipelineLayoutDescriptor<TestResource>,
    ) -> Result<TestResource, hal::DeviceError> {
        self.lock_state().live_pipeline_layouts += 1;
        Ok(TestResource)
    }

    unsafe fn destroy_pipeline_layout(&self, _pipeline_layout: TestResource) {
        let mut state = self.lock_state();
        state.live_pipeline_layouts = state
            .live_pipeline_layouts
            .checked_sub(1)
            .expect("pipeline layout underflow");
    }

    unsafe fn create_bind_group(
        &self,
        desc: &hal::BindGroupDescriptor<
            TestResource,
            TestBuffer,
            TestResource,
            TestResource,
            TestResource,
        >,
    ) -> Result<TestBindGroup, hal::DeviceError> {
        let mut state = self.lock_state();
        let label = desc.label.unwrap_or_default();
        if let Some(needle) = state.fail_bind_group_containing {
            if label.contains(needle) {
                return Err(hal::DeviceError::OutOfMemory);
            }
        }
        let id = state.alloc_id();
        assert!(state.live_bind_groups.insert(id));
        state.events.push(Event::CreateBindGroup {
            id,
            label: label.to_owned(),
        });
        Ok(TestBindGroup { id })
    }

    unsafe fn destroy_bind_group(&self, group: TestBindGroup) {
        let mut state = self.lock_state();
        assert!(
            state.live_bind_groups.remove(&group.id),
            "destroy_bind_group called twice or for unknown group {}",
            group.id
        );
        state.events.push(Event::DestroyBindGroup(group.id));
    }

    unsafe fn create_shader_module(
        &self,
        _desc: &hal::ShaderModuleDescriptor,
        _shader: hal::ShaderInput,
    ) -> Result<TestResource, hal::ShaderError> {
        self.lock_state().live_shader_modules += 1;
        Ok(TestResource)
    }

    unsafe fn destroy_shader_module(&self, _module: TestResource) {
        let mut state = self.lock_state();
        state.live_shader_modules = state
            .live_shader_modules
            .checked_sub(1)
            .expect("shader module underflow");
    }

    unsafe fn create_render_pipeline(
        &self,
        _desc: &hal::RenderPipelineDescriptor<TestResource, TestResource, TestResource>,
    ) -> Result<TestResource, hal::PipelineError> {
        Ok(TestResource)
    }
    unsafe fn destroy_render_pipeline(&self, _pipeline: TestResource) {}

    unsafe fn create_compute_pipeline(
        &self,
        _desc: &hal::ComputePipelineDescriptor<TestResource, TestResource, TestResource>,
    ) -> Result<TestResource, hal::PipelineError> {
        let mut state = self.lock_state();
        if state.fail_compute_pipeline {
            return Err(hal::PipelineError::Device(hal::DeviceError::Lost));
        }
        state.live_compute_pipelines += 1;
        Ok(TestResource)
    }

    unsafe fn destroy_compute_pipeline(&self, _pipeline: TestResource) {
        let mut state = self.lock_state();
        state.live_compute_pipelines = state
            .live_compute_pipelines
            .checked_sub(1)
            .expect("compute pipeline underflow");
    }

    unsafe fn create_ray_tracing_pipeline(
        &self,
        _desc: &hal::RayTracingPipelineDescriptor<TestResource, TestResource, TestResource>,
    ) -> Result<TestResource, hal::PipelineError> {
        Ok(TestResource)
    }
    unsafe fn destroy_ray_tracing_pipeline(&self, _pipeline: TestResource) {}

    unsafe fn get_raytracing_pipeline_group_data(
        &self,
        _pipeline: &TestResource,
        groups: Range<u32>,
    ) -> Result<Vec<u8>, hal::DeviceError> {
        Ok(vec![0; groups.count()])
    }

    unsafe fn create_pipeline_cache(
        &self,
        _desc: &hal::PipelineCacheDescriptor<'_>,
    ) -> Result<TestResource, hal::PipelineCacheError> {
        Ok(TestResource)
    }
    unsafe fn destroy_pipeline_cache(&self, _cache: TestResource) {}

    unsafe fn create_query_set(
        &self,
        _desc: &wgt::QuerySetDescriptor<hal::Label>,
    ) -> Result<TestResource, hal::DeviceError> {
        Ok(TestResource)
    }
    unsafe fn destroy_query_set(&self, _set: TestResource) {}

    unsafe fn create_fence(&self) -> Result<TestFence, hal::DeviceError> {
        Ok(TestFence(AtomicU64::new(0)))
    }
    unsafe fn destroy_fence(&self, _fence: TestFence) {}

    unsafe fn get_fence_value(&self, fence: &TestFence) -> Result<hal::FenceValue, hal::DeviceError> {
        Ok(fence.0.load(Ordering::Acquire))
    }

    unsafe fn wait(
        &self,
        _fence: &TestFence,
        _value: hal::FenceValue,
        _timeout: Option<Duration>,
    ) -> Result<bool, hal::DeviceError> {
        Ok(true)
    }

    unsafe fn start_graphics_debugger_capture(&self) -> bool {
        false
    }
    unsafe fn stop_graphics_debugger_capture(&self) {}

    unsafe fn create_acceleration_structure(
        &self,
        _desc: &hal::AccelerationStructureDescriptor,
    ) -> Result<TestResource, hal::DeviceError> {
        Ok(TestResource)
    }
    unsafe fn get_acceleration_structure_build_sizes<'a>(
        &self,
        _desc: &hal::GetAccelerationStructureBuildSizesDescriptor<'a, TestBuffer>,
    ) -> hal::AccelerationStructureBuildSizes {
        Default::default()
    }
    unsafe fn get_acceleration_structure_device_address(
        &self,
        _acceleration_structure: &TestResource,
    ) -> wgt::BufferAddress {
        0
    }
    unsafe fn destroy_acceleration_structure(&self, _acceleration_structure: TestResource) {}

    fn tlas_instance_to_bytes(&self, _instance: hal::TlasInstance, _to_extend: &mut Vec<u8>) {}

    fn get_internal_counters(&self) -> wgt::HalCounters {
        Default::default()
    }

    fn check_if_oom(&self) -> Result<(), hal::DeviceError> {
        Ok(())
    }
}

#[allow(unused_variables)]
impl hal::CommandEncoder for TestEncoder {
    type A = TestApi;

    unsafe fn begin_encoding(&mut self, label: hal::Label) -> Result<(), hal::DeviceError> {
        Ok(())
    }
    unsafe fn discard_encoding(&mut self) {}
    unsafe fn end_encoding(&mut self) -> Result<TestCommandBuffer, hal::DeviceError> {
        Ok(TestCommandBuffer)
    }
    unsafe fn reset_all<I>(&mut self, command_buffers: I) {}
    unsafe fn transition_buffers<'a, T>(&mut self, barriers: T)
    where
        T: Iterator<Item = hal::BufferBarrier<'a, TestBuffer>>,
    {
    }
    unsafe fn transition_textures<'a, T>(&mut self, barriers: T)
    where
        T: Iterator<Item = hal::TextureBarrier<'a, TestResource>>,
    {
    }
    unsafe fn clear_buffer(&mut self, buffer: &TestBuffer, range: hal::MemoryRange) {}
    unsafe fn copy_buffer_to_buffer<T>(&mut self, src: &TestBuffer, dst: &TestBuffer, regions: T)
    where
        T: Iterator<Item = hal::BufferCopy>,
    {
    }
    unsafe fn copy_texture_to_texture<T>(
        &mut self,
        src: &TestResource,
        src_usage: wgt::TextureUses,
        dst: &TestResource,
        regions: T,
    ) {
    }
    unsafe fn copy_buffer_to_texture<T>(
        &mut self,
        src: &TestBuffer,
        dst: &TestResource,
        regions: T,
    ) {
    }
    unsafe fn copy_texture_to_buffer<T>(
        &mut self,
        src: &TestResource,
        src_usage: wgt::TextureUses,
        dst: &TestBuffer,
        regions: T,
    ) {
    }
    unsafe fn begin_query(&mut self, set: &TestResource, index: u32) {}
    unsafe fn end_query(&mut self, set: &TestResource, index: u32) {}
    unsafe fn write_timestamp(&mut self, set: &TestResource, index: u32) {}
    unsafe fn read_acceleration_structure_compact_size(
        &mut self,
        acceleration_structure: &TestResource,
        buf: &TestBuffer,
    ) {
    }
    unsafe fn reset_queries(&mut self, set: &TestResource, range: Range<u32>) {}
    unsafe fn copy_query_results(
        &mut self,
        set: &TestResource,
        range: Range<u32>,
        buffer: &TestBuffer,
        offset: wgt::BufferAddress,
        stride: wgt::BufferSize,
    ) {
    }
    unsafe fn begin_render_pass(
        &mut self,
        desc: &hal::RenderPassDescriptor<TestResource, TestResource>,
    ) -> Result<(), hal::DeviceError> {
        Ok(())
    }
    unsafe fn end_render_pass(&mut self) {}
    unsafe fn set_bind_group(
        &mut self,
        layout: &TestResource,
        index: u32,
        group: &TestBindGroup,
        dynamic_offsets: &[wgt::DynamicOffset],
    ) {
    }
    unsafe fn set_immediates(&mut self, layout: &TestResource, offset_bytes: u32, data: &[u32]) {}
    unsafe fn insert_debug_marker(&mut self, label: &str) {}
    unsafe fn begin_debug_marker(&mut self, group_label: &str) {}
    unsafe fn end_debug_marker(&mut self) {}
    unsafe fn set_render_pipeline(&mut self, pipeline: &TestResource) {}
    unsafe fn set_index_buffer<'a>(
        &mut self,
        binding: hal::BufferBinding<'a, TestBuffer, wgt::BufferAddress>,
        format: wgt::IndexFormat,
    ) {
    }
    unsafe fn set_vertex_buffer<'a>(
        &mut self,
        index: u32,
        binding: hal::BufferBinding<'a, TestBuffer, wgt::BufferAddress>,
    ) {
    }
    unsafe fn set_viewport(&mut self, rect: &hal::Rect<f32>, depth_range: Range<f32>) {}
    unsafe fn set_scissor_rect(&mut self, rect: &hal::Rect<u32>) {}
    unsafe fn set_stencil_reference(&mut self, value: u32) {}
    unsafe fn set_blend_constants(&mut self, color: &[f32; 4]) {}
    unsafe fn draw(
        &mut self,
        first_vertex: u32,
        vertex_count: u32,
        first_instance: u32,
        instance_count: u32,
    ) {
    }
    unsafe fn draw_indexed(
        &mut self,
        first_index: u32,
        index_count: u32,
        base_vertex: i32,
        first_instance: u32,
        instance_count: u32,
    ) {
    }
    unsafe fn draw_mesh_tasks(
        &mut self,
        group_count_x: u32,
        group_count_y: u32,
        group_count_z: u32,
    ) {
    }
    unsafe fn draw_indirect(
        &mut self,
        buffer: &TestBuffer,
        offset: wgt::BufferAddress,
        draw_count: u32,
    ) {
    }
    unsafe fn draw_indexed_indirect(
        &mut self,
        buffer: &TestBuffer,
        offset: wgt::BufferAddress,
        draw_count: u32,
    ) {
    }
    unsafe fn draw_mesh_tasks_indirect(
        &mut self,
        buffer: &TestBuffer,
        offset: wgt::BufferAddress,
        draw_count: u32,
    ) {
    }
    unsafe fn draw_indirect_count(
        &mut self,
        buffer: &TestBuffer,
        offset: wgt::BufferAddress,
        count_buffer: &TestBuffer,
        count_offset: wgt::BufferAddress,
        max_count: u32,
    ) {
    }
    unsafe fn draw_indexed_indirect_count(
        &mut self,
        buffer: &TestBuffer,
        offset: wgt::BufferAddress,
        count_buffer: &TestBuffer,
        count_offset: wgt::BufferAddress,
        max_count: u32,
    ) {
    }
    unsafe fn draw_mesh_tasks_indirect_count(
        &mut self,
        buffer: &TestBuffer,
        offset: wgt::BufferAddress,
        count_buffer: &TestBuffer,
        count_offset: wgt::BufferAddress,
        max_count: u32,
    ) {
    }
    unsafe fn begin_compute_pass(&mut self, desc: &hal::ComputePassDescriptor<TestResource>) {}
    unsafe fn end_compute_pass(&mut self) {}
    unsafe fn set_compute_pipeline(&mut self, pipeline: &TestResource) {}
    unsafe fn dispatch_workgroups(&mut self, count: [u32; 3]) {}
    unsafe fn dispatch_workgroups_indirect(
        &mut self,
        buffer: &TestBuffer,
        offset: wgt::BufferAddress,
    ) {
    }
    unsafe fn build_acceleration_structures<'a, T>(
        &mut self,
        _descriptor_count: u32,
        _descriptors: T,
    ) where
        TestApi: 'a,
        T: IntoIterator<Item = hal::BuildAccelerationStructureDescriptor<'a, TestBuffer, TestResource>>,
    {
    }
    unsafe fn place_acceleration_structure_barrier(
        &mut self,
        _barriers: hal::AccelerationStructureBarrier,
    ) {
    }
    unsafe fn copy_acceleration_structure_to_acceleration_structure(
        &mut self,
        src: &TestResource,
        dst: &TestResource,
        copy: wgt::AccelerationStructureCopy,
    ) {
    }
    unsafe fn set_acceleration_structure_dependencies(
        command_buffers: &[&TestCommandBuffer],
        dependencies: &[&TestResource],
    ) {
    }
    unsafe fn begin_ray_tracing_pass(&mut self, _desc: &hal::RayTracingPassDescriptor) {}
    unsafe fn end_ray_tracing_pass(&mut self) {}
    unsafe fn set_ray_tracing_pipeline(&mut self, _pipeline: &TestResource) {}
    unsafe fn trace_rays(
        &mut self,
        _count: [u32; 3],
        _ray_generation_group_data: hal::PipelineGroupData<TestBuffer>,
        _miss_group_data: hal::PipelineGroupData<TestBuffer>,
        _intersection_group_data: hal::PipelineGroupData<TestBuffer>,
    ) {
    }
    unsafe fn trace_rays_indirect(
        &mut self,
        _buffer: &TestBuffer,
        _offset: wgt::BufferAddress,
        _ray_generation_group_data: hal::PipelineGroupData<TestBuffer>,
        _miss_group_data: hal::PipelineGroupData<TestBuffer>,
        _intersection_group_data: hal::PipelineGroupData<TestBuffer>,
    ) {
    }
}

fn ready<T>(future: impl Future<Output = T>) -> T {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("error scope future resolved asynchronously"),
    }
}

fn open_test_device() -> (wgpu::Device, Arc<Mutex<HookState>>) {
    let state = Arc::new(Mutex::new(HookState::default()));
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::empty(),
        flags: wgpu::InstanceFlags::DEBUG
            | wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL
            | wgpu::InstanceFlags::AUTOMATIC_TIMESTAMP_NORMALIZATION,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let limits = wgt::Limits::default();
    let exposed: hal::ExposedAdapter<TestApi> = hal::ExposedAdapter {
        adapter: TestAdapter {
            state: Arc::clone(&state),
            timestamp_period: 2.0,
        },
        info: wgt::AdapterInfo {
            name: String::from("test hal import backend"),
            driver: String::from("test"),
            ..wgt::AdapterInfo::new(wgt::DeviceType::Cpu, wgt::Backend::Noop)
        },
        features: wgt::Features::empty(),
        capabilities: hal::Capabilities {
            limits: limits.clone(),
            alignments: hal::Alignments {
                buffer_copy_offset: wgt::BufferSize::MIN,
                buffer_copy_pitch: wgt::BufferSize::MIN,
                uniform_bounds_check_alignment: wgt::BufferSize::MIN,
                raw_tlas_instance_size: 0,
                ray_tracing_scratch_buffer_alignment: 1,
                ray_tracing_pipeline_group_data_size: 1,
                ray_tracing_pipeline_group_data_alignment: 1,
                ray_tracing_pipeline_data_offset_alignment: 1,
            },
            downlevel: wgt::DownlevelCapabilities {
                flags: wgt::DownlevelFlags::all(),
                limits: wgt::DownlevelLimits {},
                shader_model: wgt::ShaderModel::Sm5,
            },
            cooperative_matrix_properties: Vec::new(),
            ray_tracing_invocation_reorder_mode: wgt::RayTracingInvocationReorderMode::None,
        },
    };
    // SAFETY: `exposed` and `open` belong to `TestApi` and match the descriptor limits.
    let (device, queue) = unsafe {
        let adapter = instance.create_adapter_from_hal(exposed);
        let open: hal::OpenDevice<TestApi> = hal::OpenDevice {
            device: TestDevice {
                state: Arc::clone(&state),
            },
            queue: TestQueue {
                timestamp_period: 2.0,
            },
        };
        adapter.create_device_from_hal(
            open,
            &wgpu::DeviceDescriptor {
                label: Some("hal-import-cleanup-test"),
                required_limits: limits,
                ..Default::default()
            },
        )
    }
    .expect("test HAL device imports");
    drop(queue);
    state.lock().unwrap().events.clear();
    (device, state)
}

fn event_index(events: &[Event], target: &Event) -> usize {
    events
        .iter()
        .position(|event| event == target)
        .unwrap_or_else(|| panic!("missing event {target:?} in {events:?}"))
}

fn indirect_query_desc(label: &str) -> wgpu::BufferDescriptor<'_> {
    wgpu::BufferDescriptor {
        label: Some(label),
        size: 64,
        usage: wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::QUERY_RESOLVE,
        mapped_at_creation: false,
    }
}

#[test]
fn failed_lazy_indirect_validation_destroys_imported_buffer() {
    let (device, state) = open_test_device();
    let baseline = state.lock().unwrap().resource_counts();
    assert_eq!(
        baseline.5, 1,
        "only the timestamp normalizer compute pipeline should exist before any INDIRECT buffer"
    );

    let lost_reason = Arc::new(Mutex::new(None));
    let lost_sink = Arc::clone(&lost_reason);
    device.set_device_lost_callback(move |reason, message| {
        *lost_sink.lock().unwrap() = Some((reason, message));
    });

    let imported_id = {
        let mut guard = state.lock().unwrap();
        guard.fail_compute_pipeline = true;
        guard.alloc_id()
    };

    // SAFETY: `TestBuffer` belongs to `TestDevice`, has non-zero size 64 matching `desc`.
    let buffer = unsafe {
        device.create_buffer_from_hal::<TestApi>(
            TestBuffer::imported(imported_id),
            &indirect_query_desc("failing-lazy-import"),
        )
    };

    let lost = lost_reason
        .lock()
        .unwrap()
        .clone()
        .expect("lazy indirect-validation failure must notify device_lost");
    assert_eq!(lost.0, wgpu::DeviceLostReason::Unknown);

    {
        let guard = state.lock().unwrap();
        assert_eq!(
            guard.resource_counts(),
            baseline,
            "failed lazy indirect-validation import must not leak HAL resources: {:?}",
            guard.events
        );
        let norm_bg_id = guard
            .events
            .iter()
            .find_map(|event| match event {
                Event::CreateBindGroup { id, label }
                    if label.contains("Timestamp normalization") =>
                {
                    Some(*id)
                }
                _ => None,
            })
            .expect("timestamp normalization bind group created before lazy indirect init");
        let add_pos = event_index(&guard.events, &Event::AddRawBuffer(imported_id));
        let destroy_bg_pos = event_index(&guard.events, &Event::DestroyBindGroup(norm_bg_id));
        let destroy_buf_pos = event_index(&guard.events, &Event::DestroyBuffer(imported_id));
        assert!(add_pos < destroy_bg_pos, "buffer registered before cleanup");
        assert!(
            destroy_bg_pos < destroy_buf_pos,
            "timestamp normalization bind group must be destroyed before buffer: {:?}",
            guard.events
        );
    }

    let events_before_drop = state.lock().unwrap().events.len();
    drop(buffer);
    assert_eq!(
        state.lock().unwrap().events.len(),
        events_before_drop,
        "dropping the invalid fallback Buffer must not call destroy_buffer again"
    );
}

#[test]
fn failed_indirect_draw_bind_group_destroys_imported_and_created_buffers() {
    let (device, state) = open_test_device();
    // Initialize lazy indirect validation once via a valid imported buffer.
    let warmup_id = state.lock().unwrap().alloc_id();
    // SAFETY: `TestBuffer` belongs to `TestDevice`, non-zero size 64 matches `desc`.
    let warmup = unsafe {
        device.create_buffer_from_hal::<TestApi>(
            TestBuffer::imported(warmup_id),
            &wgpu::BufferDescriptor {
                label: Some("warmup"),
                size: 64,
                usage: wgpu::BufferUsages::INDIRECT,
                mapped_at_creation: false,
            },
        )
    };
    drop(warmup);

    let baseline = {
        let mut guard = state.lock().unwrap();
        guard.events.clear();
        guard.fail_bind_group_containing = Some("Indirect draw validation source bind group");
        guard.resource_counts()
    };

    // 1) Imported HAL buffer.
    let imported_id = state.lock().unwrap().alloc_id();
    let scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    // SAFETY: `TestBuffer` belongs to `TestDevice`, non-zero size 64 matches `desc`.
    let imported = unsafe {
        device.create_buffer_from_hal::<TestApi>(
            TestBuffer::imported(imported_id),
            &indirect_query_desc("failing-draw-bg-import"),
        )
    };
    assert!(
        matches!(ready(scope.pop()), Some(wgpu::Error::OutOfMemory { .. })),
        "expected OutOfMemory from failed indirect draw bind group on import"
    );
    {
        let guard = state.lock().unwrap();
        assert_eq!(
            guard.resource_counts(),
            baseline,
            "failed draw bind group on import leaked resources: {:?}",
            guard.events
        );
        let destroy_buf_pos = event_index(&guard.events, &Event::DestroyBuffer(imported_id));
        let mut destroyed_bgs = 0;
        for event in &guard.events {
            if let Event::CreateBindGroup { id, .. } = event {
                let pos = event_index(&guard.events, &Event::DestroyBindGroup(*id));
                assert!(
                    pos < destroy_buf_pos,
                    "bind group {id} destroyed after buffer {imported_id}: {:?}",
                    guard.events
                );
                destroyed_bgs += 1;
            }
        }
        assert_eq!(
            destroyed_bgs, 2,
            "both timestamp normalization and dispatch bind groups should be created and destroyed"
        );
    }
    let before_drop = state.lock().unwrap().events.len();
    drop(imported);
    assert_eq!(state.lock().unwrap().events.len(), before_drop);

    // 2) Device-created buffer.
    state.lock().unwrap().events.clear();
    let scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let created = device.create_buffer(&indirect_query_desc("failing-draw-bg-create"));
    assert!(
        matches!(ready(scope.pop()), Some(wgpu::Error::OutOfMemory { .. })),
        "expected OutOfMemory from failed indirect draw bind group on create_buffer"
    );
    {
        let guard = state.lock().unwrap();
        assert_eq!(
            guard.resource_counts(),
            baseline,
            "failed draw bind group on create_buffer leaked resources: {:?}",
            guard.events
        );
        let created_id = guard
            .events
            .iter()
            .find_map(|event| match event {
                Event::CreateBuffer(id) => Some(*id),
                _ => None,
            })
            .expect("create_buffer allocated HAL buffer");
        let destroy_buf_pos = event_index(&guard.events, &Event::DestroyBuffer(created_id));
        let mut destroyed_bgs = 0;
        for event in &guard.events {
            if let Event::CreateBindGroup { id, .. } = event {
                let pos = event_index(&guard.events, &Event::DestroyBindGroup(*id));
                assert!(pos < destroy_buf_pos);
                destroyed_bgs += 1;
            }
        }
        assert_eq!(destroyed_bgs, 2);
    }
    let before_drop = state.lock().unwrap().events.len();
    drop(created);
    assert_eq!(state.lock().unwrap().events.len(), before_drop);
}

#[test]
fn failed_timestamp_normalization_destroys_imported_buffer() {
    let (device, state) = open_test_device();
    let baseline = state.lock().unwrap().resource_counts();
    let imported_id = {
        let mut guard = state.lock().unwrap();
        guard.fail_bind_group_containing = Some("Timestamp normalization");
        guard.alloc_id()
    };

    let scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    // SAFETY: `TestBuffer` belongs to `TestDevice`, non-zero size 64 matches `desc`.
    let buffer = unsafe {
        device.create_buffer_from_hal::<TestApi>(
            TestBuffer::imported(imported_id),
            &indirect_query_desc("failing-norm-import"),
        )
    };
    assert!(
        matches!(ready(scope.pop()), Some(wgpu::Error::OutOfMemory { .. })),
        "expected OutOfMemory from timestamp normalization failure"
    );
    {
        let guard = state.lock().unwrap();
        assert_eq!(guard.resource_counts(), baseline);
        assert_eq!(
            guard.events,
            vec![
                Event::AddRawBuffer(imported_id),
                Event::DestroyBuffer(imported_id),
            ]
        );
    }
    let before_drop = state.lock().unwrap().events.len();
    drop(buffer);
    assert_eq!(state.lock().unwrap().events.len(), before_drop);
}

#[test]
fn successful_indirect_buffer_import_transfers_ownership_to_buffer() {
    let (device, state) = open_test_device();
    let imported_id = state.lock().unwrap().alloc_id();

    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    // SAFETY: `TestBuffer` belongs to `TestDevice`, non-zero size 64 matches `desc`.
    let buffer = unsafe {
        device.create_buffer_from_hal::<TestApi>(
            TestBuffer::imported(imported_id),
            &indirect_query_desc("ok-import"),
        )
    };
    assert!(ready(scope.pop()).is_none());

    let owned_bg_ids: Vec<u64> = {
        let guard = state.lock().unwrap();
        assert!(
            guard.live_buffers.contains(&imported_id),
            "live imported buffer must stay owned until dropped"
        );
        assert!(
            !guard.events.contains(&Event::DestroyBuffer(imported_id)),
            "successful import must not call destroy_buffer early"
        );
        guard
            .events
            .iter()
            .filter_map(|event| match event {
                Event::CreateBindGroup { id, label }
                    if label.contains("Timestamp normalization")
                        || label.contains("source bind group") =>
                {
                    Some(*id)
                }
                _ => None,
            })
            .collect()
    };
    assert_eq!(owned_bg_ids.len(), 3);

    drop(buffer);

    let guard = state.lock().unwrap();
    assert!(!guard.live_buffers.contains(&imported_id));
    let destroy_buf_pos = event_index(&guard.events, &Event::DestroyBuffer(imported_id));
    for bg_id in owned_bg_ids {
        let pos = event_index(&guard.events, &Event::DestroyBindGroup(bg_id));
        assert!(
            pos < destroy_buf_pos,
            "owned bind group {bg_id} must be destroyed before buffer {imported_id}"
        );
    }
}
