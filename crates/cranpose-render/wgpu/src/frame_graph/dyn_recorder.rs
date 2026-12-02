// Type-erased `FrameCommandRecorder` forwarding so frame encoding compiles once
// instead of monomorphizing separately for `WgpuFrameEncoder` and `PassContext`.

use super::{
    BufferUpload, FrameCommandRecorder, FrameCommandStats, FrameTextureDescriptor,
    TextureRegionCopy, UniformUpload, UploadAllocatorId, UploadAllocatorSpec,
};
use crate::offscreen::OffscreenTarget;

impl FrameCommandRecorder for &mut (dyn FrameCommandRecorder + '_) {
    fn stage_frame_buffer_copy(
        &mut self,
        device: &wgpu::Device,
        buffer: &wgpu::Buffer,
        offset: u64,
        bytes: &[u8],
    ) -> FrameCommandStats {
        (**self).stage_frame_buffer_copy(device, buffer, offset, bytes)
    }

    fn stage_buffer_copy(
        &mut self,
        device: &wgpu::Device,
        buffer: &wgpu::Buffer,
        offset: u64,
        bytes: &[u8],
    ) -> FrameCommandStats {
        (**self).stage_buffer_copy(device, buffer, offset, bytes)
    }

    fn begin_timed_render_pass(
        &mut self,
        descriptor: &wgpu::RenderPassDescriptor<'_>,
    ) -> wgpu::RenderPass<'_> {
        (**self).begin_timed_render_pass(descriptor)
    }

    fn begin_compute_pass(&mut self, label: &'static str) -> wgpu::ComputePass<'_> {
        (**self).begin_compute_pass(label)
    }

    fn begin_frame_compute_pass(
        &mut self,
        device: &wgpu::Device,
        label: &'static str,
    ) -> wgpu::ComputePass<'_> {
        (**self).begin_frame_compute_pass(device, label)
    }

    fn upload_uniform(
        &mut self,
        id: UploadAllocatorId,
        spec: UploadAllocatorSpec,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        bytes: &[u8],
    ) -> UniformUpload {
        (**self).upload_uniform(id, spec, device, layout, bytes)
    }

    fn upload_buffer(
        &mut self,
        spec: UploadAllocatorSpec,
        device: &wgpu::Device,
        bytes: &[u8],
    ) -> BufferUpload {
        (**self).upload_buffer(spec, device, bytes)
    }

    fn acquire_transient_offscreen(
        &mut self,
        device: &wgpu::Device,
        descriptor: FrameTextureDescriptor,
    ) -> OffscreenTarget {
        (**self).acquire_transient_offscreen(device, descriptor)
    }

    fn release_transient_offscreen(
        &mut self,
        descriptor: FrameTextureDescriptor,
        target: OffscreenTarget,
    ) {
        (**self).release_transient_offscreen(descriptor, target);
    }

    fn copy_texture_region(&mut self, copy: TextureRegionCopy<'_>) {
        (**self).copy_texture_region(copy);
    }

    fn record_passes(&mut self, count: u32) {
        (**self).record_passes(count);
    }

    fn recorded_pass_count(&self) -> u32 {
        (**self).recorded_pass_count()
    }
}
