// The pipelines a scene's pass draws with, for each count of samples it
// takes in each pixel, and the parts they are built from.

use std::sync::Arc;

use cranpose_ui_graphics::{
    SceneWarmUp,
    space::{Light, Material, Multisample},
};

use super::GpuRenderer;
use crate::{
    collect::{LayerScene, MeshChild},
    fixed_pipeline::{FixedPipeline, FixedPipelineJob},
    pipeline_compiler::{CompileLane, CompilerSend},
    scene_pass::{
        SAMPLES, ScenePage, ScenePipeline, ScenePipelineParts, ShadedVariant, SoftShadowMode,
        VolumeVariant, scene_scissor,
    },
};

#[derive(Default)]
pub(super) struct WarmUpCursors {
    shaders: usize,
    scenes: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SceneLighting {
    Soft,
    Hard,
    Plain,
}

impl SceneLighting {
    fn from_light(light: Option<Light>) -> Self {
        match light {
            Some(light) if light.shadows && light.size > 0.0 => Self::Soft,
            Some(light) if light.shadows => Self::Hard,
            _ => Self::Plain,
        }
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "scene pipelines in their file"
)]
impl GpuRenderer {
    // Queues the shader and scene warm-ups requested since the last call.
    pub(super) fn warm_requested_shaders(&mut self) {
        let scene_requested =
            cranpose_ui_graphics::scene_warm_ups_after(self.warm_up_cursors.scenes);
        if !scene_requested.is_empty() {
            self.warm_up_cursors.scenes += scene_requested.len();
            self.warm_scene_requests(&scene_requested);
        }
        let requested = cranpose_ui_graphics::shader_warm_ups_after(self.warm_up_cursors.shaders);
        if !requested.is_empty() {
            self.warm_up_cursors.shaders += requested.len();
            self.effect_renderer.warm_shaders(&requested);
        }
    }
    // Hands `visit` every scene pipeline with the job that builds it.
    pub(super) fn for_each_scene_pipeline(
        &self,
        visit: &mut dyn FnMut(&FixedPipeline, &dyn Fn() -> FixedPipelineJob),
    ) {
        for samples in SAMPLES {
            for kind in ScenePipeline::ALL {
                visit(self.scene_pass.pipeline(kind, samples), &|| {
                    Box::new(self.scene_surface_pipeline_job(kind, samples))
                });
            }
        }
    }

    // Queues the base 2D pipelines most WebGL2 screens draw on the warm-up
    // lane so first scrolls onto rich sections find them linked outside rAF.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn warm_web_base_pipelines(&mut self) {
        if self.pipelines.adapter_backend != wgpu::Backend::Gl {
            return;
        }
        let (compiler, backend) = (&self.pipelines.compiler, self.pipelines.adapter_backend);
        for quads in [
            super::GlyphQuads::Aligned,
            super::GlyphQuads::Plain,
            super::GlyphQuads::Turned,
        ] {
            self.pipelines
                .glyph_atlas_pipeline_resource(super::PassDepth::Off, quads)
                .queue(
                    compiler,
                    CompileLane::WarmUp,
                    backend,
                    self.pipelines
                        .glyph_atlas_pipeline_job(super::PassDepth::Off, quads),
                );
        }
        self.pipelines.rrect_shadow_pipeline[super::PassDepth::Off.index()].queue(
            compiler,
            CompileLane::WarmUp,
            backend,
            self.pipelines
                .rrect_shadow_pipeline_job(super::PassDepth::Off),
        );
        self.effect_renderer.warm_composites(&self.device);
        self.output_converter.warm(&self.device, compiler, backend);
        self.pipelines
            .shape_pipelines
            .warm(super::ShapePipelineKey::SOLID_RECT.universal());
        self.pipelines
            .shape_pipelines
            .warm(super::ShapePipelineKey::SOLID_RECT.rounded_universal());
    }

    // Ensures every visible 3D scene's fixed and app-shader pipelines are
    // compiled and linked through the single preparation owner before encoding
    // the frame. Missing pipelines queue on `CompileLane::Demanded` and hold
    // presentation so no visible frame draws matte fallbacks or drops volumes.
    pub(super) fn prepare_scene_pipelines(
        &mut self,
        root: &LayerScene,
        overlay: Option<&LayerScene>,
        page: ScenePage,
    ) {
        if !self.pipelines.compiler.is_active()
            && !(cfg!(target_arch = "wasm32")
                && self.pipelines.adapter_backend == wgpu::Backend::BrowserWebGpu)
        {
            return;
        }
        self.prepare_layer_scene_pipelines(root, Some(page));
        if let Some(overlay) = overlay {
            self.prepare_layer_scene_pipelines(overlay, Some(page));
        }
    }

    fn prepare_layer_scene_pipelines(&mut self, layer: &LayerScene, page: Option<ScenePage>) {
        for child in &layer.children {
            for mesh in &child.mesh {
                if let Some(page) = page
                    && scene_scissor(&mesh.scene, child.clip, page).is_none()
                {
                    continue;
                }
                let volume = matches!(mesh.surface.material, Material::Volume(_));
                if crate::frame::composites_nothing(child) && (child.alpha == 0.0 || !volume) {
                    continue;
                }
                self.require_mesh_pipelines(mesh, child.alpha);
            }
            if !child.content.children.is_empty() {
                self.prepare_layer_scene_pipelines(&child.content, None);
            }
        }
    }

    fn require_surface_pipeline(&self, kind: ScenePipeline, samples: Multisample) {
        let _: Option<&wgpu::RenderPipeline> = self.scene_surface_pipeline(kind, samples);
    }

    fn require_mesh_pipelines(&mut self, mesh: &MeshChild, alpha: f32) {
        let samples = mesh.scene.multisample;
        let lighting = SceneLighting::from_light(mesh.scene.light);
        self.require_lighting_pipelines(samples, lighting);
        if mesh.seen != 0 {
            self.require_portal_pipelines(&mesh.surface.material, samples);
        }
        self.require_material_pipelines(mesh, samples, lighting, alpha);
    }

    fn require_lighting_pipelines(&self, samples: Multisample, lighting: SceneLighting) {
        match lighting {
            SceneLighting::Soft => {
                self.require_surface_pipeline(ScenePipeline::Shadow, Multisample::Off);
                self.require_surface_pipeline(ScenePipeline::OpaqueDepth, Multisample::Off);
                if samples != Multisample::Off {
                    self.require_surface_pipeline(ScenePipeline::OpaqueDepth, samples);
                }
                self.require_surface_pipeline(ScenePipeline::SoftShadowMask, Multisample::Off);
                self.require_surface_pipeline(ScenePipeline::ShadowedSoftMasked, samples);
                self.require_surface_pipeline(ScenePipeline::ShadowedSoft, samples);
            }
            SceneLighting::Hard => {
                self.require_surface_pipeline(ScenePipeline::Shadow, Multisample::Off);
                self.require_surface_pipeline(ScenePipeline::Shadowed, samples);
            }
            SceneLighting::Plain => {
                self.require_surface_pipeline(ScenePipeline::Plain, samples);
            }
        }
    }

    fn require_portal_pipelines(&self, material: &Material, samples: Multisample) {
        for kind in [
            ScenePipeline::WindowMark,
            ScenePipeline::WindowClear,
            ScenePipeline::WindowRestore,
            ScenePipeline::Portal,
            ScenePipeline::PortalDepth,
        ] {
            self.require_surface_pipeline(kind, samples);
        }
        match material {
            Material::Glass(_) => {
                self.require_surface_pipeline(ScenePipeline::PortalGlass, samples);
            }
            Material::Glow => self.require_surface_pipeline(ScenePipeline::PortalGlow, samples),
            _ => {}
        }
    }

    fn require_material_pipelines(
        &mut self,
        mesh: &MeshChild,
        samples: Multisample,
        lighting: SceneLighting,
        alpha: f32,
    ) {
        let in_portal = mesh.seen != 0;
        match &mesh.surface.material {
            Material::Glass(_) => {
                self.require_surface_pipeline(ScenePipeline::Glass, samples);
                self.require_surface_pipeline(ScenePipeline::Depth, samples);
            }
            Material::Glow => self.require_surface_pipeline(ScenePipeline::Glow, samples),
            Material::Shaded(shaded) => {
                let index = self.scene_pass.note_shaded(&shaded.shader);
                if in_portal {
                    let _: Option<&wgpu::RenderPipeline> =
                        self.scene_shaded_pipeline(index, (ShadedVariant::Portal, samples));
                } else if lighting == SceneLighting::Soft {
                    let mode = if alpha >= 1.0 {
                        SoftShadowMode::Masked
                    } else {
                        SoftShadowMode::Direct
                    };
                    let _: Option<(&wgpu::RenderPipeline, SoftShadowMode)> =
                        self.scene_shaded_soft_pipeline(index, samples, mode);
                } else {
                    let variant = if lighting == SceneLighting::Hard {
                        ShadedVariant::Shadowed
                    } else {
                        ShadedVariant::Plain
                    };
                    let _: Option<&wgpu::RenderPipeline> =
                        self.scene_shaded_pipeline(index, (variant, samples));
                }
            }
            Material::ShadedGlow(shaded) => {
                let index = self.scene_pass.note_shaded(&shaded.shader);
                let variant = if in_portal {
                    ShadedVariant::PortalGlow
                } else {
                    ShadedVariant::Glow
                };
                let _: Option<&wgpu::RenderPipeline> =
                    self.scene_shaded_pipeline(index, (variant, samples));
            }
            Material::Volume(volume) => {
                self.scene_pass.note_volume(&volume.shader);
                let variant = if in_portal {
                    VolumeVariant::Portal
                } else {
                    VolumeVariant::Color
                };
                let _: Option<&wgpu::RenderPipeline> =
                    self.scene_volume_pipeline(&volume.shader, (variant, samples));
            }
            Material::Lit | Material::Unlit | Material::Emissive => {}
        }
    }

    // A scene pipeline for a scene's pass of `samples`, or `None` while it
    // compiles or links through the preparation owner.
    pub(crate) fn scene_surface_pipeline(
        &self,
        kind: ScenePipeline,
        samples: Multisample,
    ) -> Option<&wgpu::RenderPipeline> {
        self.pipelines.ready_or_missing(
            &self.frame_stats,
            self.scene_pass.pipeline(kind, samples),
            crate::pending_pipelines::PendingKind::Other,
            super::renderer_pipelines::MissingPipeline::Required,
            || self.scene_surface_pipeline_job(kind, samples),
        )
    }

    // Queues requested scene fixed pipelines and app shaders on `CompileLane::WarmUp`
    // ahead of visibility so they compile and link outside frame execution.
    pub(crate) fn warm_scene_requests(&mut self, requests: &[SceneWarmUp]) {
        let compiler = self
            .pipelines
            .compiler
            .paced(self.pipelines.adapter_backend, &self.device);
        if !compiler.takes_warm_ups() {
            return;
        }
        let backend = self.pipelines.adapter_backend;
        for request in requests {
            match request {
                SceneWarmUp::Stage { light, multisample } => {
                    self.warm_stage_pipelines(&compiler, backend, *light, *multisample);
                }
                SceneWarmUp::Shaded {
                    shader,
                    light,
                    multisample,
                    solid,
                } => {
                    let index = self.scene_pass.note_shaded(shader);
                    if let Some(kept) = self.scene_pass.shaded_at(index) {
                        if *solid && light.is_some_and(|l| l.shadows && l.size > 0.0) {
                            let (format, backend) = self.scene_target();
                            crate::scene_pass::warm_solid_soft_shaded(
                                &compiler,
                                &self.device,
                                self.pipelines.pipeline_cache.clone(),
                                (format, backend, *multisample),
                                (self.scene_pipeline_parts(), kept),
                            );
                        } else {
                            let variant = shaded_warm_variant(*light);
                            kept.pipeline(variant as usize, *multisample).warm(
                                &compiler,
                                backend,
                                || {
                                    crate::scene_pass::shaded_pipeline_job(
                                        &self.device,
                                        self.pipelines.pipeline_cache.clone(),
                                        self.scene_target(),
                                        (variant, *multisample),
                                        (self.scene_pipeline_parts(), kept),
                                    )
                                },
                            );
                        }
                    }
                }
                SceneWarmUp::Volume {
                    shader,
                    multisample,
                } => {
                    self.scene_pass.note_volume(shader);
                    if let Some(kept) = self.scene_pass.volume(shader) {
                        kept.pipeline(VolumeVariant::Color as usize, *multisample)
                            .warm(&compiler, backend, || {
                                crate::scene_pass::volume_pipeline_job(
                                    &self.device,
                                    self.pipelines.pipeline_cache.clone(),
                                    self.scene_target(),
                                    (VolumeVariant::Color, *multisample),
                                    (self.scene_pipeline_parts(), kept),
                                )
                            });
                    }
                }
            }
        }
    }

    fn warm_stage_pipelines(
        &self,
        compiler: &crate::pipeline_compiler::PipelineCompiler,
        backend: wgpu::Backend,
        light: Option<Light>,
        samples: Multisample,
    ) {
        let queue_fixed = |kind: ScenePipeline, ms: Multisample| {
            self.scene_pass.pipeline(kind, ms).queue(
                compiler,
                CompileLane::WarmUp,
                backend,
                self.scene_surface_pipeline_job(kind, ms),
            );
        };
        match light {
            Some(light) if light.shadows && light.size > 0.0 => {
                queue_fixed(ScenePipeline::Shadow, Multisample::Off);
                queue_fixed(ScenePipeline::OpaqueDepth, Multisample::Off);
                if samples != Multisample::Off {
                    queue_fixed(ScenePipeline::OpaqueDepth, samples);
                }
                queue_fixed(ScenePipeline::SoftShadowMask, Multisample::Off);
                queue_fixed(ScenePipeline::ShadowedSoftMasked, samples);
                queue_fixed(ScenePipeline::ShadowedSoft, samples);
            }
            Some(light) if light.shadows => {
                queue_fixed(ScenePipeline::Shadow, Multisample::Off);
                queue_fixed(ScenePipeline::Shadowed, samples);
            }
            _ => {
                queue_fixed(ScenePipeline::Plain, samples);
            }
        }
    }

    // The pipeline of `variant` and `samples` of a volume shader a frame
    // noted; `None` while it compiles, when the frame after it lands draws
    // the volumes, or when the shader does not build.
    pub(crate) fn scene_volume_pipeline(
        &self,
        shader: &Arc<str>,
        (variant, samples): (VolumeVariant, Multisample),
    ) -> Option<&wgpu::RenderPipeline> {
        let kept = self.scene_pass.volume(shader)?;
        self.pipelines.app_shader_pipeline(
            &self.frame_stats,
            kept.pipeline(variant as usize, samples),
            || {
                crate::scene_pass::volume_pipeline_job(
                    &self.device,
                    self.pipelines.pipeline_cache.clone(),
                    self.scene_target(),
                    (variant, samples),
                    (self.scene_pipeline_parts(), kept),
                )
            },
        )
    }

    // Resolves the soft-shadow pipeline for a shaded surface in one lookup:
    // opaque surfaces use the half-resolution mask variant, while translucent
    // or alpha-lowering surfaces shade full-resolution directly without the mask.
    pub(crate) fn scene_shaded_soft_pipeline(
        &self,
        shaded_index: usize,
        samples: Multisample,
        mode: SoftShadowMode,
    ) -> Option<(&wgpu::RenderPipeline, SoftShadowMode)> {
        let kept = self.scene_pass.shaded_at(shaded_index)?;
        let try_masked = mode == SoftShadowMode::Masked && kept.alpha_preserved() != Some(false);
        if try_masked {
            let pipeline = self.pipelines.app_shader_pipeline(
                &self.frame_stats,
                kept.pipeline(ShadedVariant::ShadowedSoftMasked as usize, samples),
                || {
                    crate::scene_pass::shaded_pipeline_job(
                        &self.device,
                        self.pipelines.pipeline_cache.clone(),
                        self.scene_target(),
                        (ShadedVariant::ShadowedSoftMasked, samples),
                        (self.scene_pipeline_parts(), kept),
                    )
                },
            )?;
            if kept.preserves_alpha() {
                return Some((pipeline, SoftShadowMode::Masked));
            }
        }
        let pipeline = self.pipelines.app_shader_pipeline(
            &self.frame_stats,
            kept.pipeline(ShadedVariant::ShadowedSoft as usize, samples),
            || {
                crate::scene_pass::shaded_pipeline_job(
                    &self.device,
                    self.pipelines.pipeline_cache.clone(),
                    self.scene_target(),
                    (ShadedVariant::ShadowedSoft, samples),
                    (self.scene_pipeline_parts(), kept),
                )
            },
        )?;
        Some((pipeline, SoftShadowMode::Direct))
    }

    // The pipeline of `variant` and `samples` of a shaded surface's shader
    // a frame noted; `None` while it compiles, when the frame after it lands
    // draws the surfaces with it, or when the shader does not build.
    pub(crate) fn scene_shaded_pipeline(
        &self,
        shaded_index: usize,
        key: (ShadedVariant, Multisample),
    ) -> Option<&wgpu::RenderPipeline> {
        let kept = self.scene_pass.shaded_at(shaded_index)?;
        self.pipelines.app_shader_pipeline(
            &self.frame_stats,
            kept.pipeline(key.0 as usize, key.1),
            || {
                crate::scene_pass::shaded_pipeline_job(
                    &self.device,
                    self.pipelines.pipeline_cache.clone(),
                    self.scene_target(),
                    key,
                    (self.scene_pipeline_parts(), kept),
                )
            },
        )
    }

    // The format the scene's surfaces draw into and the backend that draws
    // them.
    fn scene_target(&self) -> (wgpu::TextureFormat, wgpu::Backend) {
        (
            self.pipelines.composition_format,
            self.pipelines.adapter_backend,
        )
    }

    // The bind group layout of a scene surface's uniforms.
    pub(crate) fn scene_uniform_layout(&self) -> &wgpu::BindGroupLayout {
        &self.scene_pipeline_parts().uniform_layout
    }

    // What a scene binds in its shadow map's place when it casts none.
    pub(crate) fn scene_no_shadow(&self) -> &wgpu::BindGroup {
        &self.scene_pipeline_parts().no_shadow
    }

    fn scene_pipeline_parts(&self) -> &ScenePipelineParts {
        self.scene_pass.parts(
            &self.device,
            self.pipelines.adapter_backend,
            &self.effect_renderer.effect_texture_bind_group_layout,
        )
    }

    fn scene_surface_pipeline_job(
        &self,
        kind: ScenePipeline,
        samples: Multisample,
    ) -> impl FnOnce() -> wgpu::RenderPipeline + CompilerSend + 'static {
        crate::scene_pass::scene_pipeline_job(
            &self.device,
            self.pipelines.pipeline_cache.clone(),
            (self.pipelines.composition_format, kind, samples),
            self.scene_pipeline_parts(),
        )
    }
}

fn shaded_warm_variant(light: Option<Light>) -> ShadedVariant {
    match light {
        Some(light) if light.shadows && light.size > 0.0 => ShadedVariant::ShadowedSoft,
        Some(light) if light.shadows => ShadedVariant::Shadowed,
        _ => ShadedVariant::Plain,
    }
}
