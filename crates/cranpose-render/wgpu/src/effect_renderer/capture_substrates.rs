use cranpose_render_common::geometry::substrate_scratch_block;
use cranpose_ui_graphics::SubstrateSpec;

use super::{
    BlurSpec,
    blur_tail::tail_picture_size,
    scratch_targets::{blur_scratch_size, scratch_size_at},
};

// The texels of a wide blur's input that one texel of its picture stands
// for: a blur this wide leaves nothing finer.
const WIDE_BLUR_BLOCK: u32 = 4;

// How many times the radius of the blur beside it a wide blur takes at least.
// Its sigma then spans a texel of its picture or more.
const WIDE_BLUR_RATIO: f32 = 4.0;

// What a substrate of a capture takes: its slot in the scratch textures of
// the side passes, and the picture that the shader reads. It reads none of a
// tail.
#[derive(Clone, Copy)]
pub(crate) struct SubstrateSizes {
    pub(crate) scratch: (u32, u32),
    pub(crate) picture: Option<(u32, u32)>,
}

impl SubstrateSizes {
    fn equal(size: (u32, u32)) -> Self {
        Self {
            scratch: size,
            picture: Some(size),
        }
    }
}

// The substrates that a shader declares for a capture of `size`, beside the
// blur whose average a wide one can take: the blur that runs `before` the
// shader, or the first one that the shader declares.
#[derive(Clone, Copy)]
pub(crate) struct CaptureSubstrates<'a> {
    specs: &'a [SubstrateSpec],
    size: (u32, u32),
    averaged: Option<AveragedBlur>,
}

#[derive(Clone, Copy)]
struct AveragedBlur {
    radius_px: f32,
    scratch: (u32, u32),
}

impl<'a> CaptureSubstrates<'a> {
    pub(crate) fn new(
        specs: &'a [SubstrateSpec],
        before: Option<BlurSpec>,
        size: (u32, u32),
    ) -> Self {
        let averaged = match before {
            Some(BlurSpec {
                radius_x, radius_y, ..
            }) => Some(AveragedBlur {
                radius_px: radius_x.max(radius_y),
                scratch: blur_scratch_size(radius_x, radius_y, size.0, size.1),
            }),
            None => first_blur(specs, size),
        };
        Self {
            specs,
            size,
            averaged,
        }
    }

    // Each substrate as the renderer makes it, with its sizes. A wide blur
    // with no blur beside it to share an average with is a blur as any other.
    pub(crate) fn iter(self) -> impl Iterator<Item = (SubstrateSpec, SubstrateSizes)> + 'a {
        self.specs.iter().map(move |spec| self.planned(*spec))
    }

    fn planned(self, spec: SubstrateSpec) -> (SubstrateSpec, SubstrateSizes) {
        let (width, height) = self.size;
        let sizes = match spec {
            SubstrateSpec::Mean => SubstrateSizes {
                scratch: (1, height),
                picture: Some((1, 1)),
            },
            SubstrateSpec::Average { block } => {
                SubstrateSizes::equal((width.div_ceil(block).max(1), height.div_ceil(block).max(1)))
            }
            SubstrateSpec::Blur { radius_px } => {
                SubstrateSizes::equal(substrate_scratch_size(radius_px, self.size))
            }
            SubstrateSpec::WideBlur { radius_px } => {
                let shared = self
                    .averaged
                    .filter(|blur| radius_px >= WIDE_BLUR_RATIO * blur.radius_px);
                let Some(AveragedBlur { scratch, .. }) = shared else {
                    return self.planned(SubstrateSpec::Blur { radius_px });
                };
                // Each axis shrinks in the pass that blurs it.
                let across = scratch.0.div_ceil(WIDE_BLUR_BLOCK);
                SubstrateSizes {
                    scratch: (across, scratch.1),
                    picture: Some((across, scratch.1.div_ceil(WIDE_BLUR_BLOCK))),
                }
            }
            SubstrateSpec::Tail { radius_px, .. } => SubstrateSizes {
                scratch: first_blur(self.specs, self.size).map_or((1, 1), |first| {
                    tail_picture_size(radius_px, first.scratch, width)
                }),
                picture: None,
            },
        };
        (spec, sizes)
    }
}

fn first_blur(specs: &[SubstrateSpec], size: (u32, u32)) -> Option<AveragedBlur> {
    specs.iter().find_map(|spec| match *spec {
        SubstrateSpec::Blur { radius_px } => Some(AveragedBlur {
            radius_px,
            scratch: substrate_scratch_size(radius_px, size),
        }),
        _ => None,
    })
}

// The scratch a substrate blur of `radius_px` runs at: a low-frequency copy
// read once per fragment tolerates a coarser grid than a blur that is the
// picture, so the scale doubles at half the radius the blur's does.
fn substrate_scratch_size(radius_px: f32, (width, height): (u32, u32)) -> (u32, u32) {
    scratch_size_at(substrate_scratch_block(radius_px), width, height)
}
