use super::spec::PreClearPass;
use crate::draw_pass::PassSegments;

pub(crate) struct AnvFastClear;

impl AnvFastClear {
    pub(crate) fn new(_device: &wgpu::Device) -> Self {
        Self
    }

    pub(crate) fn arm_pass(
        &self,
        _device: &wgpu::Device,
        _segments: PassSegments<'_>,
        _pass: PreClearPass<'_>,
    ) -> bool {
        false
    }

    pub(crate) fn clear_pass(_device: &wgpu::Device) {}
}
