// Intel Mesa ANV through 26.3.x can blend stale backing pixels in place of
// the clear colour on fast-cleared Gen12 FCV_CCS_E attachments. This module
// arms the Vulkan HAL with scissored `vkCmdClearAttachments` rects covering
// only the un-occluded blended regions of cleared scene passes. A target that
// later submits blend over gets one over all of it.

use super::{
    rects::{MAX_PRE_CLEAR_RECTS, collect_pre_clear_rects},
    spec::PreClearPass,
};
use crate::{
    GpuTarget,
    draw_pass::{PassSegments, TrackedPass},
    frame_graph::FrameCommandRecorder,
};

pub(crate) struct PreClearToken(bool);

#[derive(Clone)]
pub(crate) struct AnvFastClear {
    enabled: bool,
}

impl AnvFastClear {
    pub(crate) fn new(target: &GpuTarget, _composition_format: wgpu::TextureFormat) -> Self {
        Self {
            enabled: crate::anv_hal::device_has_anv_fast_clear_bug(&target.device),
        }
    }

    #[cfg(test)]
    pub(crate) fn unneeded() -> Self {
        Self { enabled: false }
    }

    pub(crate) fn prepare_pass<C: FrameCommandRecorder>(
        &self,
        device: &wgpu::Device,
        _recorder: &mut C,
        segments: PassSegments<'_>,
        pass: PreClearPass<'_>,
        load_op: &mut wgpu::LoadOp<wgpu::Color>,
    ) -> PreClearToken {
        if !self.enabled || !matches!(*load_op, wgpu::LoadOp::Clear(_)) {
            return PreClearToken(false);
        }
        let target_size = (pass.target.width, pass.target.height);
        let rects = collect_pre_clear_rects(segments, target_size, pass.layout);
        if rects.is_empty() {
            return PreClearToken(false);
        }
        let slice = rects.as_slice();
        let mut raw = [[0u32; 4]; MAX_PRE_CLEAR_RECTS];
        for (dst, &rect) in raw.iter_mut().zip(slice) {
            let (x, y, w, h) = rect.scissor();
            *dst = [x, y, w, h];
        }
        crate::anv_hal::arm_pass_clear_rects(device, &raw[..slice.len()]);
        PreClearToken(true)
    }

    // Lets the pass that begins next with `load_op` write its clear into all of
    // `target`, for the submits after it that blend over it.
    pub(crate) fn prepare_whole(
        &self,
        device: &wgpu::Device,
        target: &wgpu::Texture,
        load_op: wgpu::LoadOp<wgpu::Color>,
    ) -> PreClearToken {
        let arms = self.enabled && matches!(load_op, wgpu::LoadOp::Clear(_));
        if arms {
            crate::anv_hal::arm_pass_clear_rects(
                device,
                &[[0, 0, target.width(), target.height()]],
            );
        }
        PreClearToken(arms)
    }

    pub(crate) fn draw_whole(&self, _pass: &mut wgpu::RenderPass<'_>, _token: &PreClearToken) {}

    pub(crate) fn draw_pre_clear(&self, _pass: &mut TrackedPass<'_, '_>, _token: &PreClearToken) {}

    pub(crate) fn finish_pass(&self, device: &wgpu::Device, token: &PreClearToken) {
        if token.0 {
            crate::anv_hal::clear_pass_clear_rects(device);
        }
    }
}
