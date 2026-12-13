// Intel Mesa ANV through 26.3.x can blend stale backing pixels in place of
// the clear colour when an alpha-blended draw touches a fast-cleared Gen12
// `FCV_CCS_E` colour attachment. Arming scissored `vkCmdClearAttachments`
// rects at render-pass begin resolves only the un-occluded blended regions
// while preserving `CCS_E` compression, zero wgpu pass commands, and zero
// steady-frame allocations.

use super::{
    rects::{MAX_PRE_CLEAR_RECTS, collect_pre_clear_rects},
    spec::PreClearPass,
};
use crate::draw_pass::PassSegments;

pub(crate) struct AnvFastClear {
    enabled: bool,
}

impl AnvFastClear {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        Self {
            enabled: crate::anv_hal::device_has_anv_fast_clear_bug(device),
        }
    }

    pub(crate) fn arm_pass(
        &self,
        device: &wgpu::Device,
        segments: PassSegments<'_>,
        pass: PreClearPass<'_>,
    ) -> bool {
        if !self.enabled || !matches!(pass.load_op, wgpu::LoadOp::Clear(_)) {
            return false;
        }
        let target_size = (pass.target.width, pass.target.height);
        let rects = collect_pre_clear_rects(segments, target_size, pass.layout);
        if rects.is_empty() {
            return false;
        }
        let mut raw = [[0u32; 4]; MAX_PRE_CLEAR_RECTS];
        let len = rects.len().min(MAX_PRE_CLEAR_RECTS);
        for (dst, rect) in raw[..len].iter_mut().zip(&rects[..len]) {
            let (x, y, w, h) = rect.scissor();
            *dst = [x, y, w, h];
        }
        crate::anv_hal::arm_pass_clear_rects(device, &raw[..len]);
        true
    }

    pub(crate) fn clear_pass(device: &wgpu::Device) {
        crate::anv_hal::clear_pass_clear_rects(device);
    }
}
