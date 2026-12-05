use crate::offscreen::OffscreenTarget;

// Whether a pass's colour attachment has hardware multisampling.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TargetSamples {
    Single,
    Multi,
}

impl TargetSamples {
    pub(crate) fn of(target: &OffscreenTarget) -> Self {
        if target.is_multisampled() {
            Self::Multi
        } else {
            Self::Single
        }
    }
}

// A render target, its size in pixels, and whether its attachment is multisampled.
#[derive(Clone, Copy)]
pub(crate) struct PassTarget<'a> {
    pub(crate) view: &'a wgpu::TextureView,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) samples: TargetSamples,
}

impl<'a> PassTarget<'a> {
    pub(crate) fn of(target: &'a OffscreenTarget) -> Self {
        Self {
            view: &target.view,
            width: target.width,
            height: target.height,
            samples: TargetSamples::of(target),
        }
    }

    pub(crate) fn single_sampled(view: &'a wgpu::TextureView, width: u32, height: u32) -> Self {
        Self {
            view,
            width,
            height,
            samples: TargetSamples::Single,
        }
    }
}
