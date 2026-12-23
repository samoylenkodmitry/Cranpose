//! The tail of the blurs of a shader (`SubstrateSpec::Tail`): a second blur,
//! far wider. The horizontal pass draws its picture from the average that the
//! first blur leaves, a few hundred pixels, and the vertical pass mixes the
//! picture into each blur.

use cranpose_ui_graphics::SubstrateSpec;

use super::{blur_draw::TailRead, blur_region::TexelRect};

// How far the tail reads from a pixel, in radii: the three rows of the picture
// on either side of it and half a row more.
const TAIL_REACH: f32 = 1.5;

#[derive(Clone, Copy)]
pub(crate) struct BlurTail {
    // The slot of the picture in the scratch.
    picture: TexelRect,
    radius_px: f32,
    share: f32,
    lighten: f32,
}

impl BlurTail {
    // The tail that `spec` declares, with its picture in `slot`.
    pub(crate) fn new(spec: SubstrateSpec, slot: Option<TexelRect>) -> Option<Self> {
        match (spec, slot) {
            (
                SubstrateSpec::Tail {
                    radius_px,
                    share,
                    lighten,
                },
                Some(picture),
            ) => Some(Self {
                picture,
                radius_px,
                share,
                lighten,
            }),
            _ => None,
        }
    }

    // The tail as a blur takes it whose radius is `part` of the first one's.
    pub(super) fn for_later_blur(self, part: f32) -> Self {
        Self {
            share: self.share * part,
            lighten: 0.0,
            ..self
        }
    }

    pub(super) fn picture(&self) -> TexelRect {
        self.picture
    }

    pub(super) fn radius_px(&self) -> f32 {
        self.radius_px
    }

    // How the vertical pass reads the picture, for an average of `texels` in which
    // the tail has `radius`. The last pixel of either axis may stand for fewer
    // texels than the others.
    pub(super) fn read(&self, texels: (u32, u32), radius: f32) -> TailRead {
        let block = tail_block(radius);
        TailRead {
            region: [
                self.picture.0 as f32,
                self.picture.1 as f32,
                texels.0 as f32 / block.0 as f32,
                texels.1 as f32 / block.1 as f32,
            ],
            mix: [self.share, self.lighten],
        }
    }
}

pub(super) fn tail_reach_px(radius_px: f32) -> f32 {
    radius_px * TAIL_REACH
}

// The texels of the average that one pixel of the picture stands for, for a tail
// of `radius` texels. Along x the vertical pass reads the picture through the
// bilinear filter, along y through a bell of six rows, whose sigma is then half
// the radius. Both are even: a pixel stands between two texels.
fn tail_block(radius: f32) -> (u32, u32) {
    let even = |texels: f32| 2 * (texels * 0.5).round().max(1.0) as u32;
    (even(radius * 4.0 / 21.0), even(radius * 3.0 / 7.0))
}

// The size of the picture of a tail of `radius_px` for an average of `texels` of
// a capture `width` pixels wide.
pub(super) fn tail_picture_size(radius_px: f32, texels: (u32, u32), width: u32) -> (u32, u32) {
    let block = tail_block(radius_px * texels.0 as f32 / width.max(1) as f32);
    (texels.0.div_ceil(block.0), texels.1.div_ceil(block.1))
}
