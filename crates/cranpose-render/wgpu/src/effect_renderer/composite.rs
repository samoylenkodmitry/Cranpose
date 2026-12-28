use std::ops::Range;

use cranpose_ui_graphics::BlendMode;

use super::{
    BlitKind, BlitVariant, CompositeBatchItem, CompositePassOptions, CompositeSampleMode,
    CompositeVariant, EffectRenderer, PreparedCompositeDraw, PreparedProjectiveComposite,
    ProjectiveBlitUniforms, ProjectiveBlitVertex, ProjectiveCompositeItem, ProjectiveVariant,
    TexelLayer,
    uniform_values::composite_sampling_mode_value,
    upload_specs::{blit_uniform_spec, projective_blit_uniform_spec, projective_blit_vertex_spec},
};
use crate::{
    draw_pass::TrackedPass,
    fixed_pipeline::{FixedPipeline, FixedPipelineJob},
    frame_graph::{BufferUpload, FrameCommandRecorder, UniformUpload, UploadAllocatorId},
    lazy_resource::Pending,
    pipeline_compiler::CompileLane,
    render::PassDepth,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CompositeMask {
    None,
    Rounded,
}

impl CompositeMask {
    pub(super) fn rounded(masked: bool) -> Self {
        if masked { Self::Rounded } else { Self::None }
    }
}

// Where a composite draw has its values: in uniforms of its own, or at a place
// among the instances of the pass, which one draw reads for all of a texture.
pub(super) enum CompositeValues {
    Uniform(UniformUpload),
    Texels(u32),
}

impl PreparedCompositeDraw {
    // The instance of a texel copy.
    pub(crate) fn texels(&self) -> Option<u32> {
        match self.values {
            CompositeValues::Uniform(_) => None,
            CompositeValues::Texels(at) => Some(at),
        }
    }

    // Whether the pipeline that draws one instance draws that of `other` too.
    pub(crate) fn draws_with(&self, other: &Self) -> bool {
        self.blend_mode == other.blend_mode && self.variant == other.variant
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "composite draws in their file"
)]
impl EffectRenderer {
    pub(crate) fn prepare_composite_draw<C: FrameCommandRecorder>(
        &mut self,
        (recorder, layers): (&mut C, &mut Vec<TexelLayer>),
        device: &wgpu::Device,
        load_op: wgpu::LoadOp<wgpu::Color>,
        item: &CompositeBatchItem<'_>,
    ) -> PreparedCompositeDraw {
        let (variant, layer) = self.blit_of(device, item);
        self.prefetch_blit(CompileLane::WarmUp, device, item.blend_mode, variant);
        let _: &wgpu::BindGroup = item.source.get_or_create_bind_group(
            device,
            &self.effect_texture_bind_group_layout,
            &self.effect_linear_sampler,
        );
        let [whole, reach] = [None, item.scissor]
            .map(|scissor| item.dest_viewport.and_then(|dest| dest.pixels(scissor)));
        let prepared = |values, scissor| PreparedCompositeDraw {
            values,
            scissor,
            reach,
            blend_mode: item.blend_mode,
            variant,
        };
        if let Some(layer) = layer {
            layers.push(layer);
            let at = u32::try_from(layers.len() - 1).expect("a pass has fewer layers");
            return prepared(CompositeValues::Texels(at), None);
        }
        let options = CompositePassOptions {
            alpha: item.alpha,
            load_op,
            scissor: item.scissor,
            rounded_mask: item.rounded_mask,
            blend_mode: item.blend_mode,
            dest_viewport: item.dest_viewport,
            source_viewport: item.source_viewport,
            sample_mode: item.sample_mode,
        };
        let mut uniforms = Self::composite_pass_uniforms(options);
        uniforms.depth[0] = item.depth.unwrap_or(0.0);
        let uniform = recorder.upload_uniform(
            UploadAllocatorId::Blit,
            blit_uniform_spec(),
            device,
            &self.blit_uniform_bind_group_layout,
            bytemuck::bytes_of(&uniforms),
        );
        // One that cuts nothing would only keep the draw from the last one's.
        let scissor = item.scissor.filter(|_| reach.is_none() || reach != whole);
        prepared(CompositeValues::Uniform(uniform), scissor)
    }

    /// Builds, once the frame ends, the blit a later frame's composite of
    /// `blend_mode`, sampled as `sample_mode` through a mask or not, draws
    /// with.
    pub(crate) fn prefetch_later_composite(
        &self,
        device: &wgpu::Device,
        blend_mode: BlendMode,
        sample_mode: CompositeSampleMode,
        masked: bool,
    ) {
        self.prefetch_blit(
            CompileLane::Later,
            device,
            blend_mode,
            BlitVariant {
                kind: BlitKind::of(
                    self.adapter_backend,
                    sample_mode,
                    CompositeMask::rounded(masked),
                ),
                depth: PassDepth::Off,
            },
        );
    }

    /// Queues the build of the blit `draw` would take in a pass with a depth
    /// buffer or without one on `lane` when it is missing, handing `awaited`
    /// the pipeline while it is still to land.
    pub(crate) fn prefetch_composite_pipeline(
        &self,
        device: &wgpu::Device,
        draw: &PreparedCompositeDraw,
        (depth, lane): (PassDepth, CompileLane),
        awaited: &mut impl FnMut(Pending<wgpu::RenderPipeline>),
    ) {
        let variant = BlitVariant {
            depth,
            ..draw.variant
        };
        if let Some(pending) = self.prefetch_blit(lane, device, draw.blend_mode, variant) {
            awaited(pending);
        }
    }

    pub(super) fn prefetch_blit(
        &self,
        lane: CompileLane,
        device: &wgpu::Device,
        blend_mode: BlendMode,
        variant: BlitVariant,
    ) -> Option<Pending<wgpu::RenderPipeline>> {
        let (blit, _, _) = self.blit_pipeline_target(blend_mode, variant);
        blit.prefetch(lane, &self.compiler, self.adapter_backend, || {
            self.blit_pipeline_job(device, blend_mode, variant)
        })
    }

    fn layer_stand_in(
        &self,
        mode: BlendMode,
        pipeline: &FixedPipeline,
        job: impl Fn() -> FixedPipelineJob,
    ) -> Option<crate::instant_triangles::LayerStandIn> {
        use crate::pending_pipelines::{PendingKind, PendingPipeline};
        let own = pipeline.ready_or_queue(&self.compiler, self.adapter_backend, job);
        (!own).then(|| {
            pipeline.note_drawn(&self.recorder);
            (
                crate::instant_triangles::InstantBlend::of(mode),
                PendingPipeline::fixed(pipeline, PendingKind::Other),
            )
        })
    }

    pub(crate) fn composite_stand_in(
        &self,
        device: &wgpu::Device,
        draw: &PreparedCompositeDraw,
    ) -> Option<crate::instant_triangles::LayerStandIn> {
        let (blit, _, _) = self.blit_pipeline_target(draw.blend_mode, draw.variant);
        self.layer_stand_in(draw.blend_mode, blit, || {
            self.blit_pipeline_job(device, draw.blend_mode, draw.variant)
        })
    }

    pub(crate) fn projective_stand_in(
        &self,
        device: &wgpu::Device,
        draw: &PreparedProjectiveComposite,
    ) -> Option<crate::instant_triangles::LayerStandIn> {
        let (pipeline, _, _) = self.projective_pipeline_target(draw.blend_mode, draw.variant);
        self.layer_stand_in(draw.blend_mode, pipeline, || {
            self.projective_pipeline_job(device, draw.blend_mode, draw.variant)
        })
        // Triangles lose the perspective, which the plain blit keeps.
        .filter(|_| {
            self.built_plain_projective(draw.blend_mode, draw.variant)
                .is_none()
        })
    }

    // The projective blit without the rounded clip of `variant`, where it is
    // built.
    pub(super) fn built_plain_projective(
        &self,
        blend_mode: BlendMode,
        variant: ProjectiveVariant,
    ) -> Option<&wgpu::RenderPipeline> {
        let plain = variant.without_clip()?;
        let (pipeline, _, _) = self.projective_pipeline_target(blend_mode, plain);
        pipeline.built_if_unheld(&self.compiler)
    }

    pub(crate) fn draw_prepared_composite(
        &self,
        pass: &mut TrackedPass<'_, '_>,
        (device, viewport): (&wgpu::Device, (u32, u32)),
        (draw, instances): (&PreparedCompositeDraw, Range<u32>),
        (texture, layers): (&wgpu::BindGroup, Option<&BufferUpload>),
    ) {
        let Some(pipeline) = self.blit_pipeline(device, draw.blend_mode, draw.variant) else {
            return;
        };
        pass.set_viewport(viewport);
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, texture, &[]);
        match (&draw.values, layers) {
            (CompositeValues::Uniform(uniform), _) => {
                pass.set_bind_group(1, &uniform.bind_group, &[uniform.offset]);
            }
            (CompositeValues::Texels(_), Some(layers)) => {
                pass.set_vertex_buffer(0, layers.slice());
            }
            (CompositeValues::Texels(_), None) => return,
        }
        let (x, y, w, h) = draw.scissor.unwrap_or((0, 0, viewport.0, viewport.1));
        pass.set_scissor_rect(x, y, w, h);
        pass.draw(0..4, instances);
    }

    pub(crate) fn prepare_projective_composite_draw<C: FrameCommandRecorder>(
        &mut self,
        recorder: &mut C,
        device: &wgpu::Device,
        item: &ProjectiveCompositeItem<'_>,
    ) -> PreparedProjectiveComposite {
        let variant = ProjectiveVariant {
            composite: CompositeVariant::new(
                item.sample_mode == CompositeSampleMode::Texels,
                item.depth.map_or(PassDepth::Off, |_| PassDepth::On),
            ),
            mask: CompositeMask::rounded(item.rounded_mask.is_some()),
        };
        self.prefetch_projective(CompileLane::WarmUp, device, item.blend_mode, variant);
        let vertices = item
            .dest_strip
            .map(|position| ProjectiveBlitVertex { position });
        let uniforms = ProjectiveBlitUniforms {
            viewport: [item.viewport.0 as f32, item.viewport.1 as f32],
            source_size: [item.source.width as f32, item.source.height as f32],
            inverse_row0: [
                item.inverse[0][0],
                item.inverse[0][1],
                item.inverse[0][2],
                0.0,
            ],
            inverse_row1: [
                item.inverse[1][0],
                item.inverse[1][1],
                item.inverse[1][2],
                0.0,
            ],
            inverse_row2: [
                item.inverse[2][0],
                item.inverse[2][1],
                item.inverse[2][2],
                0.0,
            ],
            alpha: [item.alpha.clamp(0.0, 1.0), 0.0, 0.0, 0.0],
            sampling: [
                composite_sampling_mode_value(item.sample_mode),
                0.0,
                0.0,
                0.0,
            ],
            source_region: item
                .source_region
                .map_or([0.0; 4], |(x, y, width, height)| [x, y, width, height]),
            depth: [item.depth.unwrap_or(0.0), 0.0, 0.0, 0.0],
            mask_rect: item.rounded_mask.map_or([0.0; 4], |mask| mask.rect),
            mask_radii: item.rounded_mask.map_or([0.0; 4], |mask| mask.radii),
        };
        let sampler = &self.effect_linear_sampler;
        let _: &wgpu::BindGroup = item.source.get_or_create_bind_group(
            device,
            &self.effect_texture_bind_group_layout,
            sampler,
        );
        let vertices = recorder.upload_buffer(
            projective_blit_vertex_spec(),
            device,
            bytemuck::cast_slice(&vertices),
        );
        let uniform = recorder.upload_uniform(
            UploadAllocatorId::ProjectiveBlitUniform,
            projective_blit_uniform_spec(),
            device,
            &self.blit_uniform_bind_group_layout,
            bytemuck::bytes_of(&uniforms),
        );
        PreparedProjectiveComposite {
            uniform,
            vertices,
            vertex_count: item.dest_corners,
            blend_mode: item.blend_mode,
            variant,
            scissor: item.scissor,
        }
    }

    /// Queues the build of the projective blit `draw` would take in a pass
    /// with a depth buffer or without one on `lane` when it is missing,
    /// handing `awaited` the pipeline while it is still to land.
    pub(crate) fn prefetch_projective_pipeline(
        &self,
        device: &wgpu::Device,
        draw: &PreparedProjectiveComposite,
        (depth, lane): (PassDepth, CompileLane),
        awaited: &mut impl FnMut(Pending<wgpu::RenderPipeline>),
    ) {
        let variant = ProjectiveVariant {
            composite: CompositeVariant {
                depth,
                ..draw.variant.composite
            },
            ..draw.variant
        };
        if let Some(pending) = self.prefetch_projective(lane, device, draw.blend_mode, variant) {
            awaited(pending);
        }
    }

    pub(super) fn prefetch_projective(
        &self,
        lane: CompileLane,
        device: &wgpu::Device,
        blend_mode: BlendMode,
        variant: ProjectiveVariant,
    ) -> Option<Pending<wgpu::RenderPipeline>> {
        let (projective, _, _) = self.projective_pipeline_target(blend_mode, variant);
        projective.prefetch(lane, &self.compiler, self.adapter_backend, || {
            self.projective_pipeline_job(device, blend_mode, variant)
        })
    }

    pub(crate) fn draw_prepared_projective_composite(
        &self,
        pass: &mut TrackedPass<'_, '_>,
        (device, viewport): (&wgpu::Device, (u32, u32)),
        draw: &PreparedProjectiveComposite,
        texture: &wgpu::BindGroup,
    ) {
        let Some(pipeline) = self.projective_blit_pipeline(device, draw.blend_mode, draw.variant)
        else {
            return;
        };
        pass.set_viewport(viewport);
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, texture, &[]);
        pass.set_bind_group(1, &draw.uniform.bind_group, &[draw.uniform.offset]);
        pass.set_vertex_buffer(0, draw.vertices.slice());
        let (x, y, w, h) = draw.scissor.unwrap_or((0, 0, viewport.0, viewport.1));
        pass.set_scissor_rect(x, y, w, h);
        pass.draw(0..draw.vertex_count, 0..1);
    }
}
