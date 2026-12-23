use cranpose_ui_graphics::{SubstrateSpec, TileMode};

use super::{
    BlurSpec,
    blur_draw::{BlurDraw, BlurFilter, BlurSource, BlurUniformSpec, TailRead, blur_block},
    blur_tail::{BlurTail, tail_reach_px},
};
use crate::scissor::read_scissor;

pub(super) type TexelRect = (u32, u32, u32, u32);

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
    pub(crate) tail: Option<BlurTail>,
}

// What the horizontal pass of a blur reads.
#[derive(Clone, Copy)]
pub(crate) enum BlurInput {
    // Its source, averaged into its slot of the scratch first where that is
    // coarser.
    Source,
    // The same. Others read the average too, up to `reach_px` from a pixel.
    SharedSource { reach_px: f32 },
    // The average of the source that another blur leaves in this slot.
    AverageOf(TexelRect),
}

impl BlurInput {
    // The input of a blur before a shader. It leaves its average to the wide
    // blur among the shader's `substrates`, if there is one.
    pub(crate) fn shared_with_wide(substrates: impl IntoIterator<Item = SubstrateSpec>) -> Self {
        Self::shared_with(
            substrates
                .into_iter()
                .filter(|spec| matches!(spec, SubstrateSpec::WideBlur { .. })),
        )
    }

    // The input of a blur whose average these `readers` take too.
    fn shared_with(readers: impl Iterator<Item = SubstrateSpec>) -> Self {
        let reach_px = readers.fold(0.0, |reach: f32, spec| {
            reach.max(match spec {
                SubstrateSpec::Blur { radius_px } | SubstrateSpec::WideBlur { radius_px } => {
                    radius_px
                }
                SubstrateSpec::Tail { radius_px, .. } => tail_reach_px(radius_px),
                SubstrateSpec::Average { .. } | SubstrateSpec::Mean => 0.0,
            })
        });
        Self::SharedSource { reach_px }
    }
}

// The blurs among the substrates of one shader, made in their order. They share
// what they can: a wide blur, the tail and each blur with a scratch of the same
// size read one average.
pub(crate) struct SubstrateBlurs {
    source: TexelRect,
    read: Option<TexelRect>,
    tail: Option<BlurTail>,
    // The average that a wide blur reads: that of the blur before the shader or
    // of the first one.
    average: Option<TexelRect>,
    first: Option<FirstBlur>,
}

#[derive(Clone, Copy)]
struct FirstBlur {
    radius_px: f32,
    scratch: TexelRect,
}

impl SubstrateBlurs {
    // `before` is the slot of the blur before the shader.
    pub(crate) fn new(
        source: TexelRect,
        read: Option<TexelRect>,
        before: Option<TexelRect>,
        tail: Option<BlurTail>,
    ) -> Self {
        Self {
            source,
            read,
            tail,
            average: before,
            first: None,
        }
    }

    // The region of the next blur, `spec` in its slot of the scratch. `all` holds
    // each substrate of the shader with the size of its slot.
    pub(crate) fn next(
        &mut self,
        spec: SubstrateSpec,
        scratch: TexelRect,
        picture: (u32, u32),
        all: impl Iterator<Item = (SubstrateSpec, (u32, u32))>,
    ) -> Option<BlurRegion> {
        let size = (scratch.2, scratch.3);
        let (radius_px, input, tail) = match spec {
            SubstrateSpec::WideBlur { radius_px } => {
                (radius_px, BlurInput::AverageOf(self.average?), None)
            }
            SubstrateSpec::Blur { radius_px } => match self.first {
                Some(first) => {
                    let shares = (first.scratch.2, first.scratch.3) == size;
                    let input = if shares {
                        BlurInput::AverageOf(first.scratch)
                    } else {
                        BlurInput::Source
                    };
                    let part = radius_px / first.radius_px;
                    let tail = self.tail.map(|tail| tail.for_later_blur(part));
                    (radius_px, input, tail)
                }
                None => {
                    let wide_reads_it = self.average.is_none();
                    self.first = Some(FirstBlur { radius_px, scratch });
                    self.average.get_or_insert(scratch);
                    let readers = all.filter(|(spec, of)| match spec {
                        SubstrateSpec::WideBlur { .. } => wide_reads_it,
                        SubstrateSpec::Blur { .. } => *of == size,
                        _ => true,
                    });
                    let input = BlurInput::shared_with(readers.map(|(spec, _)| spec));
                    (radius_px, input, self.tail)
                }
            },
            _ => return None,
        };
        Some(BlurRegion {
            source: self.source,
            scratch,
            dest: (scratch.0, scratch.1, picture.0, picture.1),
            blur: BlurSpec::uniform(radius_px, TileMode::Clamp),
            read: self.read,
            input,
            tail,
        })
    }
}

pub(super) fn kernel_margin((radius_x, radius_y): (f32, f32)) -> (u32, u32) {
    (radius_x.ceil() as u32 + 1, radius_y.ceil() as u32 + 1)
}

impl BlurRegion {
    // A blur that shares nothing with another one.
    pub(crate) fn alone(
        source: TexelRect,
        scratch: TexelRect,
        dest: TexelRect,
        blur: BlurSpec,
    ) -> Self {
        Self {
            source,
            scratch,
            dest,
            blur,
            read: None,
            input: BlurInput::Source,
            tail: None,
        }
    }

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

    // How the vertical pass reads the tail.
    pub(super) fn tail_read(&self) -> Option<TailRead> {
        let tail = self.tail?;
        let (_, average) = self.input();
        Some(tail.read(
            (average.2, average.3),
            self.texels_of((tail.radius_px(), 0.0)).0,
        ))
    }

    // The draw of the tail's picture beside `blur`, the horizontal pass of this
    // region: the region whose average the others read draws it.
    pub(super) fn tail_picture_draw(&self, blur: BlurDraw) -> Option<BlurDraw> {
        let tail = self
            .tail
            .filter(|_| matches!(self.input, BlurInput::SharedSource { .. }))?;
        Some(BlurDraw {
            uniforms: BlurUniformSpec {
                dest: self.tail_read()?.region,
                radius: self.texels_of((tail.radius_px(), 0.0)),
                ..blur.uniforms
            },
            filter: BlurFilter::TailPicture,
            scissor: Some(tail.picture()),
            ..blur
        })
    }

    fn texels_of(&self, (radius_x, radius_y): (f32, f32)) -> (f32, f32) {
        let (_, input) = self.input();
        (
            radius_x * input.2 as f32 / self.source.2.max(1) as f32,
            radius_y * self.scratch.3 as f32 / self.source.3.max(1) as f32,
        )
    }

    // The texels of the downsample that this blur or another one reads.
    pub(super) fn average_scissor(&self) -> TexelRect {
        let radius = match self.input {
            BlurInput::SharedSource { reach_px } => (
                self.blur.radius_x.max(reach_px),
                self.blur.radius_y.max(reach_px),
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
