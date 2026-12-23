use cranpose_render_common::geometry::{BLUR_TAP_PAIRS, BlurKernel, KernelCentre};
use cranpose_ui::Axis;
use cranpose_ui_graphics::TileMode;

use super::{EffectRenderer, blur_pipelines::BlurPipeline, tile_mode_uniform_value};
use crate::{frame_graph::UniformUpload, offscreen::OffscreenTarget};

/// The block of source texels one pixel of a blur's scratch stands for: one
/// when `scratch` is `source`'s size.
pub(super) fn blur_block(source: (u32, u32, u32, u32), scratch: (u32, u32, u32, u32)) -> u32 {
    (source.2 as f32 / scratch.2.max(1) as f32).round().max(1.0) as u32
}

#[derive(Clone, Copy)]
pub(super) struct BlurDraw {
    pub(super) source: BlurSource,
    pub(super) uniforms: BlurUniformSpec,
    pub(super) filter: BlurFilter,
    pub(super) scissor: Option<(u32, u32, u32, u32)>,
}

#[derive(Clone, Copy)]
pub(super) enum BlurSource {
    Primary,
    Secondary,
}

pub(super) struct BlurSourceSet<'a> {
    pub(super) primary: &'a OffscreenTarget,
    pub(super) secondary: &'a OffscreenTarget,
}

impl<'a> BlurSourceSet<'a> {
    pub(super) fn single(target: &'a OffscreenTarget) -> Self {
        BlurSourceSet {
            primary: target,
            secondary: target,
        }
    }

    pub(super) fn resolve(&self, source: BlurSource) -> &OffscreenTarget {
        match source {
            BlurSource::Primary => self.primary,
            BlurSource::Secondary => self.secondary,
        }
    }
}

pub(super) struct PreparedBlurDraw {
    pub(super) source: BlurSource,
    pub(super) uniform: UniformUpload,
    pub(super) pipeline: BlurPipeline,
    pub(super) scissor: Option<(u32, u32, u32, u32)>,
}

#[derive(Clone, Copy)]
pub(super) struct BlurUniformSpec {
    pub(super) axis: Axis,
    pub(super) sampled: (u32, u32),
    pub(super) source: [f32; 4],
    pub(super) dest: [f32; 4],
    pub(super) radius: (f32, f32),
    pub(super) tile_mode: TileMode,
}

#[derive(Clone, Copy)]
pub(super) enum BlurFilter {
    // The kernel, with the picture of the tail that it mixes in.
    Kernel(Option<TailRead>),
    TailPicture,
    Downsample(u32),
    Mean,
}

// Where the vertical pass reads the picture of a tail, and the tail's share and
// lightening.
#[derive(Clone, Copy)]
pub(super) struct TailRead {
    pub(super) region: [f32; 4],
    pub(super) mix: [f32; 2],
}

#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct BlurUniforms {
    pub(super) direction_and_radius: [f32; 4],
    pub(super) texture_size_and_tile_mode: [f32; 4],
    pub(super) source_region: [f32; 4],
    pub(super) dest_region: [f32; 4],
    pub(super) pairs: [[f32; 4]; BLUR_TAP_PAIRS],
    pub(super) kernel: [f32; 4],
    pub(super) tail: [f32; 4],
}

impl BlurUniformSpec {
    // The uniforms of one blur pass that samples `sampled`, reads its `source`
    // region and writes the `dest` region of the target. The radius counts
    // texels of the source.
    pub(super) fn uniforms(
        &self,
        renderer: &EffectRenderer,
        centre: KernelCentre,
        tail: Option<TailRead>,
    ) -> BlurUniforms {
        let (direction, kernel_radius) = match self.axis {
            Axis::Horizontal => ([1.0, 0.0], self.radius.0),
            Axis::Vertical => ([0.0, 1.0], self.radius.1),
        };
        let key = (kernel_radius.to_bits(), centre);
        let mut kernels = renderer.blur_kernels.borrow_mut();
        let kernel =
            kernels.find_or_insert_with(key, |_| BlurKernel::of_radius(kernel_radius, centre));
        let [share, lighten] = tail.map_or([0.0; 2], |tail| tail.mix);
        BlurUniforms {
            direction_and_radius: [direction[0], direction[1], self.radius.0, self.radius.1],
            texture_size_and_tile_mode: [
                self.sampled.0 as f32,
                self.sampled.1 as f32,
                tile_mode_uniform_value(self.tile_mode),
                0.0,
            ],
            source_region: self.source,
            dest_region: self.dest,
            pairs: kernel
                .pairs
                .map(|pair| [pair.inner, pair.outer, pair.offset, pair.weight]),
            kernel: [
                kernel.pair_count as f32,
                kernel.total_weight,
                share,
                lighten,
            ],
            tail: tail.map_or([0.0; 4], |tail| tail.region),
        }
    }
}

impl BlurDraw {
    pub(super) fn uniforms(&self, renderer: &EffectRenderer) -> BlurUniforms {
        let (centre, tail) = match self.filter {
            BlurFilter::Kernel(tail) => (KernelCentre::Texel, tail),
            BlurFilter::TailPicture => (KernelCentre::Corner, None),
            BlurFilter::Downsample(_) | BlurFilter::Mean => (KernelCentre::Texel, None),
        };
        self.uniforms.uniforms(renderer, centre, tail)
    }

    pub(super) fn pipeline(&self) -> BlurPipeline {
        let tile_mode = tile_mode_uniform_value(self.uniforms.tile_mode) as usize;
        match self.filter {
            BlurFilter::Downsample(block) => BlurPipeline::Downsample { block, tile_mode },
            BlurFilter::Kernel(None) => BlurPipeline::Kernel { tile_mode },
            BlurFilter::Kernel(Some(_)) => BlurPipeline::KernelWithTail,
            BlurFilter::TailPicture => BlurPipeline::TailPicture,
            BlurFilter::Mean => BlurPipeline::Mean,
        }
    }
}
