use crate::draw_pass::{PassTarget, SegmentLayout};

#[derive(Clone, Copy)]
#[allow(
    dead_code,
    reason = "fields are read only on Vulkan targets with the ANV fast-clear path"
)]
pub(crate) struct PreClearPass<'a> {
    pub(crate) target: PassTarget<'a>,
    pub(crate) layout: SegmentLayout,
    pub(crate) load_op: wgpu::LoadOp<wgpu::Color>,
}

impl<'a> PreClearPass<'a> {
    pub(crate) fn new(
        target: PassTarget<'a>,
        layout: SegmentLayout,
        load_op: wgpu::LoadOp<wgpu::Color>,
    ) -> Self {
        Self {
            target,
            layout,
            load_op,
        }
    }
}
