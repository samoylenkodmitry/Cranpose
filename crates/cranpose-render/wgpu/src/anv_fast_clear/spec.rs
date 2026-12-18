use crate::{
    draw_pass::{PassTarget, SegmentLayout},
    render::PassDepth,
};

#[derive(Clone, Copy)]
#[allow(
    dead_code,
    reason = "fields are read only on Vulkan and browser wasm32 targets with the ANV fast-clear path"
)]
pub(crate) struct PreClearPass<'a> {
    pub(crate) target: PassTarget<'a>,
    pub(crate) layout: SegmentLayout,
    pub(crate) depth: PassDepth,
}

impl<'a> PreClearPass<'a> {
    pub(crate) fn new(target: PassTarget<'a>, layout: SegmentLayout, depth: PassDepth) -> Self {
        Self {
            target,
            layout,
            depth,
        }
    }
}
