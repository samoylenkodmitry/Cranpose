use std::cell::Cell;

use super::{BLUR_TILE_MODES, ShaderEntry, fullscreen_pipeline_job};
use crate::{
    fixed_pipeline::{FixedPipeline, FixedPipelineJob},
    pipeline_compiler::{CompileLane, PipelineCompiler},
    pipeline_recorder::PipelineRecorder,
    shared_shader::SharedShader,
};

/// The blocks of source texels a blur's downsample averages per scratch
/// pixel: the downscales `blur_scratch_size` chooses.
const BLUR_DOWNSAMPLE_BLOCKS: [u32; 2] = [2, 4];
const BLUR_LABELS: [&str; BLUR_TILE_MODES.len()] = [
    "effect/blur/clamp",
    "effect/blur/repeated",
    "effect/blur/mirror",
    "effect/blur/decal",
];
const BLUR_DOWNSAMPLE_LABELS: [[&str; BLUR_DOWNSAMPLE_BLOCKS.len()]; BLUR_TILE_MODES.len()] = [
    [
        "effect/blur-downsample/clamp/2",
        "effect/blur-downsample/clamp/4",
    ],
    [
        "effect/blur-downsample/repeated/2",
        "effect/blur-downsample/repeated/4",
    ],
    [
        "effect/blur-downsample/mirror/2",
        "effect/blur-downsample/mirror/4",
    ],
    [
        "effect/blur-downsample/decal/2",
        "effect/blur-downsample/decal/4",
    ],
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BlurPipeline {
    Mean,
    Downsample { block: u32, tile_mode: usize },
    Kernel { tile_mode: usize },
    // The two programs of a blur with a tail. Both clamp to the region.
    KernelWithTail,
    TailPicture,
}

impl BlurPipeline {
    /// The tile mode whose blur family this pipeline belongs to: its
    /// kernel and its downsample of each block. The mean and the programs of a
    /// tail have none.
    pub(super) fn family(self) -> Option<usize> {
        match self {
            Self::Mean | Self::KernelWithTail | Self::TailPicture => None,
            Self::Downsample { tile_mode, .. } | Self::Kernel { tile_mode } => Some(tile_mode),
        }
    }
}

/// The pipelines of the blur family of `tile_mode`.
pub(super) fn blur_family(tile_mode: usize) -> impl Iterator<Item = BlurPipeline> {
    std::iter::once(BlurPipeline::Kernel { tile_mode }).chain(
        BLUR_DOWNSAMPLE_BLOCKS
            .into_iter()
            .map(move |block| BlurPipeline::Downsample { block, tile_mode }),
    )
}

// The blur programs: a kernel per tile mode, a downsample per tile mode and
// block, and the mean, with what builds them.
pub(super) struct BlurPipelines {
    pub(super) shader: SharedShader,
    kernels: [FixedPipeline; BLUR_TILE_MODES.len()],
    downsamples: [[FixedPipeline; BLUR_DOWNSAMPLE_BLOCKS.len()]; BLUR_TILE_MODES.len()],
    mean: FixedPipeline,
    kernel_with_tail: FixedPipeline,
    tail_picture: FixedPipeline,
    // One bit per tile mode whose blur family is queued for warm-up.
    families_queued: Cell<u8>,
    // Paced on WebGL, as runtime shaders are (see `PipelineCompiler::paced`):
    // built inline, the first frames drawing a glass in the demo's Liquid UI
    // tab linked six blur programs in one frame, 16 to 65 ms each in Chrome
    // on a Huawei Mate 20 X.
    pub(super) compiler: PipelineCompiler,
    pub(super) pipeline_cache: Option<wgpu::PipelineCache>,
    pub(super) recorder: PipelineRecorder,
    pub(super) surface_format: wgpu::TextureFormat,
    pub(super) adapter_backend: wgpu::Backend,
}

impl BlurPipelines {
    pub(super) fn new(
        shader: SharedShader,
        compiler: PipelineCompiler,
        pipeline_cache: &crate::shader_cache::PipelineCacheTarget,
        recorder: PipelineRecorder,
        surface_format: wgpu::TextureFormat,
        adapter_backend: wgpu::Backend,
    ) -> Self {
        Self {
            shader,
            kernels: BLUR_LABELS.map(|label| pipeline_cache.fixed_pipeline(surface_format, label)),
            downsamples: BLUR_DOWNSAMPLE_LABELS.map(|labels| {
                labels.map(|label| pipeline_cache.fixed_pipeline(surface_format, label))
            }),
            mean: pipeline_cache.fixed_pipeline(surface_format, "effect/mean"),
            kernel_with_tail: pipeline_cache
                .fixed_pipeline(surface_format, "effect/blur/clamp/with-tail"),
            tail_picture: pipeline_cache.fixed_pipeline(surface_format, "effect/blur/tail"),
            families_queued: Cell::new(0),
            compiler,
            pipeline_cache: pipeline_cache.cache.clone(),
            recorder,
            surface_format,
            adapter_backend,
        }
    }

    pub(super) fn ready(&self, device: &wgpu::Device, pipeline: BlurPipeline) -> bool {
        self.resource(pipeline)
            .ready_or_queue(&self.compiler, self.adapter_backend, || {
                self.job(device, pipeline)
            })
    }

    pub(super) fn resource(&self, pipeline: BlurPipeline) -> &FixedPipeline {
        match pipeline {
            BlurPipeline::Mean => &self.mean,
            BlurPipeline::KernelWithTail => &self.kernel_with_tail,
            BlurPipeline::TailPicture => &self.tail_picture,
            BlurPipeline::Kernel { tile_mode } => &self.kernels[tile_mode],
            BlurPipeline::Downsample { block, tile_mode } => {
                let index = BLUR_DOWNSAMPLE_BLOCKS
                    .iter()
                    .position(|candidate| *candidate == block)
                    .unwrap_or_else(|| {
                        panic!("a blur downsample block of {block}; the scratch is 2 or 4 to 1")
                    });
                &self.downsamples[tile_mode][index]
            }
        }
    }

    pub(super) fn job(&self, device: &wgpu::Device, pipeline: BlurPipeline) -> FixedPipelineJob {
        match pipeline {
            BlurPipeline::Mean => self.mean_job(device),
            BlurPipeline::KernelWithTail => self.kernel_with_tail_job(device),
            BlurPipeline::TailPicture => self.tail_picture_job(device),
            BlurPipeline::Kernel { tile_mode } => self.kernel_job(device, tile_mode),
            BlurPipeline::Downsample { block, tile_mode } => {
                self.downsample_job(device, block, tile_mode)
            }
        }
    }

    /// The pipeline of a blur draw, built here if nothing has built it yet.
    /// The first draw of a tile mode's blur family queues the rest of the
    /// family for warm-up: the downsample block follows the radius, so an
    /// effect that blurs asks for the other block once its radius crosses
    /// a threshold, often mid-scroll.
    pub(super) fn for_draw(
        &self,
        device: &wgpu::Device,
        pipeline: BlurPipeline,
    ) -> &wgpu::RenderPipeline {
        if let Some(tile_mode) = pipeline.family() {
            let bit = 1u8 << tile_mode;
            let queued = self.families_queued.get();
            if queued & bit == 0 {
                self.families_queued.set(queued | bit);
                for sibling in blur_family(tile_mode).filter(|sibling| *sibling != pipeline) {
                    self.resource(sibling).queue(
                        &self.compiler,
                        CompileLane::WarmUp,
                        self.adapter_backend,
                        &|| self.job(device, sibling),
                    );
                }
            }
        }
        self.resource(pipeline)
            .for_draw(&self.recorder, self.adapter_backend, || {
                self.job(device, pipeline)
            })
    }

    fn kernel_job(&self, device: &wgpu::Device, tile_mode: usize) -> FixedPipelineJob {
        fullscreen_pipeline_job(
            device,
            self.pipeline_cache.as_ref(),
            "Blur Pipeline",
            ShaderEntry {
                shader: &self.shader,
                entries: (crate::render::FULLSCREEN_VS, "blur_fs"),
                constants: &[("BLUR_TILE_MODE", tile_mode as f64)],
            },
            self.surface_format,
            (wgpu::BlendState::REPLACE, None),
        )
    }

    fn kernel_with_tail_job(&self, device: &wgpu::Device) -> FixedPipelineJob {
        fullscreen_pipeline_job(
            device,
            self.pipeline_cache.as_ref(),
            "Blur With Tail Pipeline",
            ShaderEntry {
                shader: &self.shader,
                entries: (crate::render::FULLSCREEN_VS, "blur_fs"),
                constants: &[("BLUR_TILE_MODE", 0.0), ("BLUR_HAS_TAIL", 1.0)],
            },
            self.surface_format,
            (wgpu::BlendState::REPLACE, None),
        )
    }

    fn tail_picture_job(&self, device: &wgpu::Device) -> FixedPipelineJob {
        fullscreen_pipeline_job(
            device,
            self.pipeline_cache.as_ref(),
            "Blur Tail Pipeline",
            ShaderEntry {
                shader: &self.shader,
                entries: (crate::render::FULLSCREEN_VS, "blur_tail_fs"),
                constants: &[("BLUR_TILE_MODE", 0.0)],
            },
            self.surface_format,
            (wgpu::BlendState::REPLACE, None),
        )
    }

    fn mean_job(&self, device: &wgpu::Device) -> FixedPipelineJob {
        fullscreen_pipeline_job(
            device,
            self.pipeline_cache.as_ref(),
            "Mean Pipeline",
            ShaderEntry {
                shader: &self.shader,
                entries: (crate::render::FULLSCREEN_VS, "blur_mean_fs"),
                constants: &[],
            },
            self.surface_format,
            (wgpu::BlendState::REPLACE, None),
        )
    }

    fn downsample_job(
        &self,
        device: &wgpu::Device,
        block: u32,
        tile_mode: usize,
    ) -> FixedPipelineJob {
        fullscreen_pipeline_job(
            device,
            self.pipeline_cache.as_ref(),
            "Blur Downsample Pipeline",
            ShaderEntry {
                shader: &self.shader,
                entries: (crate::render::FULLSCREEN_VS, "blur_downsample_fs"),
                constants: &[
                    ("BLUR_BLOCK", f64::from(block)),
                    ("BLUR_TILE_MODE", tile_mode as f64),
                ],
            },
            self.surface_format,
            (wgpu::BlendState::REPLACE, None),
        )
    }
}
