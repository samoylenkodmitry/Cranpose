use cranpose_ui_graphics::SubstrateSpec;

use super::{
    BlurSpec,
    blur_draw::{BlurSource, blur_block},
};
use crate::scissor::read_scissor;

type TexelRect = (u32, u32, u32, u32);

// One blur of a stage's side passes: the texels it blurs, its slot in the
// scratch textures and the region that receives the picture.
#[derive(Clone, Copy)]
pub(crate) struct BlurRegion {
    pub(crate) source: TexelRect,
    pub(crate) scratch: TexelRect,
    pub(crate) dest: TexelRect,
    pub(crate) blur: BlurSpec,
    pub(crate) read: Option<TexelRect>,
    pub(crate) input: BlurInput,
}

// What the horizontal pass of a blur reads.
#[derive(Clone, Copy)]
pub(crate) enum BlurInput {
    // Its source, averaged into its slot of the scratch first where that is
    // coarser.
    Source,
    // The same, and a wide blur of this radius reads the average too.
    SharedSource { wide_radius_px: f32 },
    // The average of the source that another blur leaves in this slot.
    AverageOf(TexelRect),
}

impl BlurInput {
    // The input of a blur that leaves its average to the wide one among
    // `substrates`, if there is one.
    pub(crate) fn shared_with(substrates: impl IntoIterator<Item = SubstrateSpec>) -> Self {
        substrates
            .into_iter()
            .find_map(|spec| match spec {
                SubstrateSpec::WideBlur { radius_px } => Some(Self::SharedSource {
                    wide_radius_px: radius_px,
                }),
                _ => None,
            })
            .unwrap_or(Self::Source)
    }
}

pub(super) fn kernel_margin((radius_x, radius_y): (f32, f32)) -> (u32, u32) {
    (radius_x.ceil() as u32 + 1, radius_y.ceil() as u32 + 1)
}

impl BlurRegion {
    // The block of source texels that the downsample pass averages for this
    // blur, one when it averages none.
    pub(super) fn average_block(&self) -> u32 {
        match self.input {
            BlurInput::Source | BlurInput::SharedSource { .. } => {
                blur_block(self.source, self.scratch)
            }
            BlurInput::AverageOf(_) => 1,
        }
    }

    // The texture and the texels that the horizontal pass reads.
    pub(super) fn input(&self) -> (BlurSource, TexelRect) {
        let averaged = match self.input {
            BlurInput::Source | BlurInput::SharedSource { .. } => self.scratch,
            BlurInput::AverageOf(slot) => slot,
        };
        if blur_block(self.source, averaged) > 1 {
            (BlurSource::Secondary, averaged)
        } else {
            (BlurSource::Primary, self.source)
        }
    }

    // The radius in the texels that each pass reads.
    pub(super) fn kernel_radius(&self) -> (f32, f32) {
        self.texels_of((self.blur.radius_x, self.blur.radius_y))
    }

    fn texels_of(&self, (radius_x, radius_y): (f32, f32)) -> (f32, f32) {
        let (_, input) = self.input();
        (
            radius_x * input.2 as f32 / self.source.2.max(1) as f32,
            radius_y * self.scratch.3 as f32 / self.source.3.max(1) as f32,
        )
    }

    // The texels of the downsample that this blur or a wide one reads.
    pub(super) fn average_scissor(&self) -> TexelRect {
        let radius = match self.input {
            BlurInput::SharedSource { wide_radius_px } => (
                self.blur.radius_x.max(wide_radius_px),
                self.blur.radius_y.max(wide_radius_px),
            ),
            BlurInput::Source | BlurInput::AverageOf(_) => (self.blur.radius_x, self.blur.radius_y),
        };
        self.scissor(kernel_margin(self.texels_of(radius)))
    }

    pub(super) fn horizontal_scissor(&self) -> TexelRect {
        let (_, margin) = kernel_margin(self.kernel_radius());
        self.scissor((0, margin))
    }

    pub(super) fn vertical_scissor(&self) -> TexelRect {
        if self.dest.2 == self.scratch.2 && self.dest.3 == self.scratch.3 {
            let (x, y, width, height) = self.scissor((0, 0));
            (
                self.dest.0 + (x - self.scratch.0),
                self.dest.1 + (y - self.scratch.1),
                width,
                height,
            )
        } else {
            self.dest
        }
    }

    fn scissor(&self, margin: (u32, u32)) -> TexelRect {
        read_scissor(
            self.source,
            self.scratch,
            self.read,
            margin,
            self.blur.tile_mode,
        )
    }
}
