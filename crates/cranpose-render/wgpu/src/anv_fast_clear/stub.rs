use super::spec::PreClearPass;
use crate::{
    GpuTarget,
    draw_pass::{PassSegments, TrackedPass},
    frame_graph::FrameCommandRecorder,
};

pub(crate) struct PreClearToken;

#[derive(Clone)]
pub(crate) struct AnvFastClear;

impl AnvFastClear {
    pub(crate) fn new(_target: &GpuTarget, _composition_format: wgpu::TextureFormat) -> Self {
        Self
    }

    #[cfg(test)]
    pub(crate) fn unneeded() -> Self {
        Self
    }

    pub(crate) fn prepare_pass<C: FrameCommandRecorder>(
        &self,
        _device: &wgpu::Device,
        _recorder: &mut C,
        _segments: PassSegments<'_>,
        _pass: PreClearPass<'_>,
        _load_op: &mut wgpu::LoadOp<wgpu::Color>,
    ) -> PreClearToken {
        PreClearToken
    }

    pub(crate) fn prepare_whole(
        &self,
        _device: &wgpu::Device,
        _target: &wgpu::Texture,
        _load_op: wgpu::LoadOp<wgpu::Color>,
    ) -> PreClearToken {
        PreClearToken
    }

    pub(crate) fn draw_whole(&self, _pass: &mut wgpu::RenderPass<'_>, _token: &PreClearToken) {}

    pub(crate) fn draw_pre_clear(&self, _pass: &mut TrackedPass<'_, '_>, _token: &PreClearToken) {}

    pub(crate) fn finish_pass(&self, _device: &wgpu::Device, _token: &PreClearToken) {}
}
