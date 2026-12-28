//! A scene's mesh surfaces in a layer's render: each surface's content is
//! rendered as an isolated layer's is, then all surfaces of the scene draw
//! over what lies beneath the first of them, depth-tested against each
//! other: first the surfaces that are neither glass nor glow, then those
//! an app's shader colours, then the volumes, then the spaces the scene's
//! portals show inside their windows, then glass over a copy of the page
//! they left, then glow added onto it, then the glow an app's shader
//! colours.

use std::{rc::Rc, sync::Arc};

use cranpose_ui_graphics::{
    Rect,
    space::{Mat4, Material, Multisample, Vec3},
};

use super::{
    CompositeSource, DeviceRect, Event, FrameExecutor, LayerPass, SurfacePlan, SurfaceRender,
    composites_nothing, draws_nothing,
};
use crate::{
    collect::{ChildLayer, MeshChild, MeshChildren, SceneDraw},
    draw_pass::SourceContent,
    frame_graph::{FrameCommandRecorder, UploadAllocatorId},
    offscreen::OffscreenTarget,
    pending_pipelines::RetainedPixels,
    scene_pass::{
        SceneMeshBuffers, ScenePage, ScenePipeline, ShadedVariant, SoftShadowMode, SpaceShading,
        SurfaceShading, VolumeVariant, scene_scissor, scene_shaded_uniform_spec,
        scene_surface_uniform_spec, scene_volume_uniform_spec, shaded_uniforms, surface_uniforms,
        view_depth, volume_uniforms,
    },
};

#[path = "frame_portal.rs"]
mod portals;
#[path = "frame_scene_prepass.rs"]
mod prepass;
#[path = "frame_scene_target.rs"]
mod target;

use self::{
    portals::{PortalPass, PreparedWindows, encode_portals},
    prepass::{
        HostDepth, ResolvedShadow, ShadowMode, SoftSurfacePlan, StepShadow, colour_pass_steps,
        draw_opaque_prepass, draw_opaque_shaded_soft, draw_translucent_soft,
        encode_masked_scene_steps, phase_draws, plan_soft_surfaces, prepare_pass_shadow_groups,
        prepare_shadow_resources, shadow_steps, soft_mask_layout, step_is_empty, step_may_draw,
        writes_soft_mask,
    },
    target::{SceneTarget, glass_backdrop, intersect_scissor, source_region},
};

/// The surfaces of a scene that draw together, in the order the phases
/// draw.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ScenePhase {
    /// The surfaces of the scene's own space that are neither glass nor
    /// glow nor volumes, nor coloured by an app's shader.
    Opaque,
    /// The surfaces of the scene's own space an app's shader colours, each
    /// with its own pipeline.
    Shaded,
    /// Volumes, each drawn with its own shader.
    Volume,
    /// The surfaces in the spaces the scene's portals show, which draw
    /// inside their windows: those that are neither glass nor glow.
    Portal,
    /// Glass in the spaces the scene's portals show.
    PortalGlass,
    /// Glow in the spaces the scene's portals show.
    PortalGlow,
    /// Glass, which reads a copy of the page the opaque surfaces and the
    /// volumes left.
    Glass,
    /// Glow, added onto the page.
    Glow,
    // Glow an app's shader colours, added onto the page, each shader with
    // its own pipeline.
    ShadedGlow,
}

impl ScenePhase {
    /// The phase `mesh` draws in: its material's, in the space the scene's
    /// eye stands in or through a doorway.
    fn of(mesh: &MeshChild) -> Self {
        let through_doorway = mesh.seen != 0;
        match (&mesh.surface.material, through_doorway) {
            (Material::Glass(_), false) => Self::Glass,
            (Material::Glass(_), true) => Self::PortalGlass,
            (Material::Glow, false) => Self::Glow,
            (Material::Glow | Material::ShadedGlow(_), true) => Self::PortalGlow,
            (Material::ShadedGlow(_), false) => Self::ShadedGlow,
            (_, true) => Self::Portal,
            (Material::Volume(_), false) => Self::Volume,
            (Material::Shaded(_), false) => Self::Shaded,
            (Material::Lit | Material::Unlit | Material::Emissive, false) => Self::Opaque,
        }
    }
}

/// What a step draws its surfaces with.
#[derive(Clone, Copy)]
enum StepPipeline {
    // In-pass opaque interior depth pre-pass, drawn front-to-back before colour.
    OpaqueDepth,
    /// One of the scene pipelines.
    Fixed(ScenePipeline),
    /// Each volume's own pipeline of the variant.
    Volumes(VolumeVariant),
    /// Each shaded surface's own pipeline of the variant, or the lit
    /// pipeline it takes the place of until it builds.
    Shaded(ShadedVariant),
    // Soft-shadowed translucent surfaces drawn after opaque ones.
    TranslucentSoft,
    /// The portals' windows and the spaces they show.
    Portals(PortalPass),
}

/// Whether `mesh` casts a shadow: a volume's mesh only bounds what it
/// shows, so casts none, and a space seen through a doorway casts none into
/// the eye's.
fn casts_shadow(mesh: &MeshChild) -> bool {
    let surface = &mesh.surface;
    mesh.seen == 0 && surface.casts_shadow && !matches!(surface.material, Material::Volume(_))
}

// Whether a shadow can fall on `mesh`: a surface that emits its colour or
// glows takes none, nor does a volume, nor a space seen through a doorway.
fn takes_shadow(mesh: &MeshChild) -> bool {
    mesh.seen == 0
        && !matches!(
            mesh.surface.material,
            Material::Emissive | Material::Glow | Material::ShadedGlow(_) | Material::Volume(_)
        )
}

// The map of `scene`'s light into its shadow map, for the shadows the
// space the eye stands in casts onto itself; `None` without shadows.
fn shadow_projection(scene: &SceneDraw, meshes: &[PendingMesh]) -> Option<Mat4> {
    let light = scene.light.filter(|light| light.shadows)?;
    light.shadow_projection(
        meshes
            .iter()
            .filter(|held| casts_shadow(held.mesh()))
            .map(|held| &held.mesh().surface),
        meshes
            .iter()
            .filter(|held| takes_shadow(held.mesh()))
            .map(|held| &held.mesh().surface),
        (&scene.camera, scene.rect.size()),
    )
}

/// The light and the cut of the space `mesh` lies in, as the scene's eye
/// sees it: a space seen through a doorway shows only past the doorway.
fn space_shading(mesh: &MeshChild) -> SpaceShading {
    let space = &mesh.scene.seen[mesh.seen];
    SpaceShading {
        light: space.light,
        clip: space.door.map_or([0.0; 4], |door| door.clip),
    }
}

/// A mesh surface whose content is rendered, waiting for its scene's pass.
pub(super) struct PendingMesh {
    z: usize,
    /// How far the surface lies from the eye, for drawing far to near.
    depth: f32,
    // The layer's meshes, and which of them this is.
    meshes: MeshChildren,
    index: usize,
    surface: SurfaceRender,
    alpha: f32,
    clip: Option<Rect>,
}

impl PendingMesh {
    pub(super) fn mesh(&self) -> &MeshChild {
        &self.meshes[self.index]
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "3D steps in their files")]
impl<C: FrameCommandRecorder> FrameExecutor<'_, '_, C> {
    // Renders the content of a mesh surface, whole, once, and holds it
    // for its scene's pass on each of its meshes. Out of line: few pages
    // draw in 3D.
    #[inline(never)]
    pub(super) fn resolve_mesh_child(
        &mut self,
        pass: &mut LayerPass<'_>,
        child: &ChildLayer,
    ) -> Result<(), String> {
        let Some(extras) = pass.layer.extras(child) else {
            return Ok(());
        };
        let Some(meshes) = &extras.mesh else {
            return Ok(());
        };
        let owner = &meshes[0];
        let page = ScenePage {
            scale: pass.scale,
            offset: pass.page.offset,
            size: (pass.page.texture.width, pass.page.texture.height),
        };
        if scene_scissor(&owner.scene, None, page).is_none() {
            return Ok(());
        }
        // A volume shows what its shader finds, with or without content.
        let volume = meshes
            .iter()
            .any(|mesh| matches!(mesh.surface.material, Material::Volume(_)));
        let layer = pass.layer;
        if composites_nothing(layer, child) && (child.alpha == 0.0 || !volume) {
            return Ok(());
        }
        // An app's shader colours a mesh whose node draws nothing on its whole surface. The mesh
        // reads one white texel, so no pass renders the empty content.
        let shaded = |mesh: &MeshChild| {
            matches!(
                mesh.surface.material,
                Material::Shaded(_) | Material::ShadedGlow(_)
            )
        };
        let content = layer.content(child);
        let surface = if draws_nothing(content) && meshes.iter().all(shaded) {
            self.solid_white_surface()
        } else {
            let shown = DeviceRect::from_logical(owner.scene.rect, pass.scale);
            let solid = (extras.effect.is_none()
                && extras.backdrop.is_none()
                && child.corner_radii.is_none()
                && content.children().is_empty()
                && content.draw_ops().len() == 1)
                .then(|| {
                    let budget = self.surface_budget();
                    let plan = SurfacePlan::of((layer, child), pass.scale, None, shown, budget)?;
                    crate::opaque_prefix::solid_surface_fill(
                        content,
                        plan.surface_rect,
                        plan.surface_scale,
                    )
                })
                .flatten();
            if let Some(surface) = solid.and_then(|rgba| self.try_solid_surface(rgba)) {
                surface
            } else {
                let Some(surface) =
                    self.render_child_surface(pass, child, child.z_index, None, shown)?
                else {
                    return Ok(());
                };
                surface
            }
        };
        for (index, mesh) in meshes.iter().enumerate() {
            pass.meshes.push(PendingMesh {
                z: child.z_index,
                depth: view_depth(&mesh.scene, &mesh.surface),
                meshes: Arc::clone(meshes),
                index,
                surface: surface.clone(),
                alpha: child.alpha,
                clip: child.clip,
            });
        }
        Ok(())
    }

    // One cached 1x1 white texel for shaded meshes whose node draws nothing.
    fn solid_white_surface(&mut self) -> SurfaceRender {
        let renderer = &*self.renderer;
        let (texture, stats) = renderer
            .scene_pass
            .solid
            .white(&renderer.device, &renderer.queue);
        renderer.frame_stats.record_command_stats(stats);
        solid_texel_render(texture)
    }

    // One cached 1x1 texel of `rgba`, or `None` when the cache already holds
    // its bound of colours used in this frame.
    fn try_solid_surface(&mut self, rgba: [u8; 4]) -> Option<SurfaceRender> {
        let renderer = &*self.renderer;
        let (texture, stats) =
            renderer
                .scene_pass
                .solid
                .solid(&renderer.device, &renderer.queue, rgba)?;
        renderer.frame_stats.record_command_stats(stats);
        Some(solid_texel_render(texture))
    }

    /// Draws the held surfaces before `event`, unless it is another surface
    /// of their scene.
    pub(super) fn end_scene_before<'scene>(
        &mut self,
        pass: &mut LayerPass<'scene>,
        stages: &mut super::ResolveStages<'scene>,
        event: &Event,
    ) -> Result<(), String> {
        let Some(held) = pass.meshes.first() else {
            return Ok(());
        };
        let same_scene = match event {
            Event::Child(index) => pass
                .layer
                .mesh(&pass.layer.children()[*index])
                .first()
                .is_some_and(|mesh| Arc::ptr_eq(&mesh.scene, &held.mesh().scene)),
            Event::Backdrop(_) | Event::Effect(_) | Event::Shadow(_) => false,
        };
        if same_scene {
            return Ok(());
        }
        self.draw_meshes(pass, stages)
    }

    /// Draws the held surfaces of one scene in a pass of their own, over
    /// what the page holds beneath the first of them.
    pub(super) fn draw_meshes<'scene>(
        &mut self,
        pass: &mut LayerPass<'scene>,
        stages: &mut super::ResolveStages<'scene>,
    ) -> Result<(), String> {
        match pass.meshes.first() {
            Some(first) => {
                let first = (first.z, Arc::clone(&first.mesh().scene));
                self.draw_scene(pass, stages, first)
            }
            None => Ok(()),
        }
    }

    // Out of line: only a page with a 3D scene holds surfaces.
    #[inline(never)]
    fn draw_scene<'scene>(
        &mut self,
        pass: &mut LayerPass<'scene>,
        stages: &mut super::ResolveStages<'scene>,
        (first_z, scene): (usize, Arc<SceneDraw>),
    ) -> Result<(), String> {
        self.run_stages(pass, stages)?;
        // A scene that averages its samples into a blank page replaces the page's clear
        let into_page = pass.resolves_into_page(&scene, first_z);
        if !into_page {
            self.flush_page(pass, first_z)?;
            self.start_page(pass)?;
        }
        let mut meshes = std::mem::take(pass.meshes);
        cranpose_ui_graphics::shared_sort::sort_by(&mut meshes, |a, b| b.depth.total_cmp(&a.depth));
        let drew = self.encode_scene_pass(pass, &meshes, (first_z, into_page))?;
        meshes.clear();
        *pass.meshes = meshes;
        if into_page {
            if drew {
                pass.load_op = None;
                pass.drawn_z = pass.drawn_z.max(first_z);
            } else {
                // No pass ran, so the page still owes its clear
                self.flush_page(pass, first_z)?;
                self.start_page(pass)?;
            }
        }
        Ok(())
    }

    // Draws the scene's surfaces; returns whether the pass of the first colour ran.
    fn encode_scene_pass(
        &mut self,
        pass: &mut LayerPass<'_>,
        meshes: &[PendingMesh],
        (first_z, into_page): (usize, bool),
    ) -> Result<bool, String> {
        let Some(first) = meshes.first() else {
            return Ok(false);
        };
        let scene = Arc::clone(&first.mesh().scene);
        let Some(target) = self.scene_target(pass, &scene, (first_z, into_page)) else {
            return Ok(false);
        };
        let full_page = ScenePage {
            scale: pass.scale,
            offset: pass.page.offset,
            size: (pass.page.texture.width, pass.page.texture.height),
        };
        let page = target.page;
        let visible = target.visible_rect();
        let light_projection = shadow_projection(&scene, meshes);
        let backdrop = glass_backdrop(meshes, page, full_page);
        let backdrop_region = backdrop.map_or([0.0; 4], |rect| {
            [
                rect.x - page.offset[0],
                rect.y - page.offset[1],
                rect.width,
                rect.height,
            ]
        });
        let eye = scene.camera.eye();
        let shadow_mode =
            if light_projection.is_some() && scene.light.is_some_and(|light| light.size > 0.0) {
                ShadowMode::Soft
            } else {
                ShadowMode::Hard
            };
        let (mask_size, mask_page) = soft_mask_layout(&scene, page, target.samples, shadow_mode);
        let view = SceneView {
            page,
            visible,
            mask_page,
            eye,
            light_projection,
            backdrop_region,
        };
        let mut draws = Vec::with_capacity(meshes.len());
        for held in meshes {
            if let Some(draw) = self.prepare_surface(held, view) {
                draws.push(draw);
            }
        }
        let shadow_kind = if light_projection.is_some() {
            self.draw_shadow_map(&draws, target.samples, shadow_mode, mask_size)
        } else {
            None
        };
        let host_depth = if self.renderer.depth_targets.has_host(full_page.size) {
            HostDepth::Present
        } else {
            HostDepth::None
        };
        let (step_shadow, opaque, shaded) = shadow_steps(shadow_kind, host_depth);
        let windows = self.prepare_windows(&draws, (&scene, page, visible, eye));
        let Some(backdrop) = backdrop else {
            let steps = colour_pass_steps(opaque, shaded, PortalPass::Colour { glow: true });
            let drawn = self.encode_steps(
                (pass, &target, step_shadow),
                &steps,
                (&draws, windows.as_ref(), None),
            );
            self.write_host_depth(
                (pass, &target, full_page),
                (&steps, drawn.filter(|_| into_page)),
                &draws,
            );
            return Ok(drawn.is_some());
        };
        // Glass reads the page the other surfaces left, so draws in a pass
        // of its own after the copy, over their depth drawn again.
        let steps = colour_pass_steps(opaque, shaded, PortalPass::Colour { glow: false });
        let first = self.encode_steps(
            (pass, &target, step_shadow),
            &steps[..6],
            (&draws, windows.as_ref(), None),
        );
        self.write_host_depth((pass, &target, full_page), (&[], None), &draws);
        let glass_shadow = if shadow_kind.is_some() {
            StepShadow::Hard
        } else {
            StepShadow::None
        };
        self.encode_glass(
            (pass, &target, glass_shadow),
            (&draws, windows.as_ref(), backdrop),
            first_z,
        )?;
        Ok(first.is_some())
    }

    // Draws the scene's glass in a pass of its own, over a copy of the page that the other
    // surfaces left and their depth drawn again.
    fn encode_glass(
        &mut self,
        (pass, target, shadow): (&mut LayerPass<'_>, &SceneTarget, StepShadow),
        (draws, windows, backdrop): (&[PreparedSurface<'_>], Option<&PreparedWindows>, DeviceRect),
        first_z: usize,
    ) -> Result<(), String> {
        if self
            .renderer
            .scene_surface_pipeline(ScenePipeline::Glass, target.samples)
            .is_none()
        {
            return Ok(());
        }
        let below = target.drawn_below(first_z);
        let copy = self.capture(pass, below, backdrop, "Scene Glass Backdrop")?;
        self.encode_steps(
            (pass, target, shadow),
            &[
                (
                    StepPipeline::Fixed(ScenePipeline::Depth),
                    ScenePhase::Opaque,
                ),
                (
                    StepPipeline::Fixed(ScenePipeline::Depth),
                    ScenePhase::Shaded,
                ),
                (
                    StepPipeline::Volumes(VolumeVariant::Depth),
                    ScenePhase::Volume,
                ),
                // Glass beyond the doorways first, then the nearer glass of
                // the eye's own space.
                (StepPipeline::Portals(PortalPass::Glass), ScenePhase::Portal),
                (StepPipeline::Fixed(ScenePipeline::Glass), ScenePhase::Glass),
                (StepPipeline::Fixed(ScenePipeline::Glow), ScenePhase::Glow),
                SHADED_GLOW,
            ],
            (draws, windows, Some(&copy)),
        );
        Ok(())
    }

    // Draws, in one pass into `target`, each step's surfaces with the
    // step's pipeline; a step whose pipeline still compiles is left out,
    // and one without surfaces asks for no pipeline.
    fn encode_steps(
        &mut self,
        (pass, target, shadow): (&mut LayerPass<'_>, &SceneTarget, StepShadow),
        steps: &[(StepPipeline, ScenePhase)],
        (draws, windows, backdrop): (
            &[PreparedSurface<'_>],
            Option<&PreparedWindows>,
            Option<&Rc<OffscreenTarget>>,
        ),
    ) -> Option<u8> {
        let step_ctx = (shadow, windows);
        if !steps
            .iter()
            .any(|&step| step_may_draw(draws, step, step_ctx))
        {
            return None;
        }
        let mut drew = 0_u8;
        let depth = target.depth_for_pass(|| self.renderer.depth_targets.note_host_written());
        let resolved = self.scene_resolved(target);
        let samples = target.samples;
        let renderer = &*self.renderer;
        let soft_plans = if shadow.uses_prepass() {
            let mode = if shadow.mask_size().is_some() {
                SoftShadowMode::Masked
            } else {
                SoftShadowMode::Direct
            };
            plan_soft_surfaces(renderer, draws, samples, mode)
        } else {
            Vec::new()
        };
        let (base_shadow_group, mask_group) =
            prepare_pass_shadow_groups(self.recorder, renderer, shadow, draws, &soft_plans);
        let effects = &renderer.effect_renderer;
        let device = &renderer.device;
        let backdrop = backdrop.map(|texture| {
            texture.get_or_create_bind_group(
                device,
                &effects.effect_texture_bind_group_layout,
                &effects.effect_linear_sampler,
            )
        });
        let colour = target.colour(resolved.as_deref());
        let mut render_pass = self
            .recorder
            .begin_scene_pass("Scene Surfaces", colour, depth);
        render_pass.set_bind_group(2, base_shadow_group, &[]);
        if let Some(mask_group) = mask_group {
            drew = encode_masked_scene_steps(
                &mut render_pass,
                (renderer, samples, shadow),
                steps,
                (draws, &soft_plans, windows, backdrop),
                (base_shadow_group, mask_group),
            );
        } else {
            for (index, &step) in steps.iter().enumerate() {
                if step_is_empty(draws, &soft_plans, step, step_ctx) {
                    continue;
                }
                if encode_scene_step(
                    &mut render_pass,
                    (renderer, samples, shadow),
                    step,
                    (draws, &soft_plans, windows, backdrop),
                ) {
                    drew |= 1 << index;
                }
            }
        }
        drop(render_pass);
        self.recorder.record_pass();
        pass.pending.extend(target.composite(resolved));
        Some(drew)
    }

    /// Draws the scene's shadow casters into the shadow map, as the light
    /// sees them; `None` while the shadow pipelines compile.
    fn draw_shadow_map(
        &mut self,
        draws: &[PreparedSurface<'_>],
        samples: Multisample,
        mode: ShadowMode,
        mask_size: (u32, u32),
    ) -> Option<ResolvedShadow> {
        let resolved = prepare_shadow_resources(self.renderer, draws, samples, mode, mask_size)?;
        let renderer = &*self.renderer;
        let (Some(pipeline), Some(map)) = (
            renderer.scene_surface_pipeline(ScenePipeline::Shadow, Multisample::Off),
            renderer.scene_pass.shadow_map.as_ref(),
        ) else {
            return None;
        };
        let effects = &renderer.effect_renderer;
        let device = &renderer.device;
        let descriptor = wgpu::RenderPassDescriptor {
            label: Some("Scene Shadow Map"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &map.view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        };
        let mut casters = draws
            .iter()
            .filter(|draw| casts_shadow(draw.held.mesh()))
            .peekable();
        if casters.peek().is_none() {
            self.recorder.record_empty_render_pass(&descriptor);
            return Some(resolved);
        }
        let mut shadow_pass = self.recorder.begin_timed_render_pass(&descriptor);
        shadow_pass.set_pipeline(pipeline);
        shadow_pass.set_bind_group(2, renderer.scene_no_shadow(), &[]);
        for draw in casters {
            draw.bind(&mut shadow_pass, (device, effects), None);
            shadow_pass.draw_indexed(0..draw.buffers.index_count, 0, 0..1);
        }
        Some(resolved)
    }

    /// One surface's buffers, uniforms and scissor; `None` when nothing of
    /// it can show.
    fn prepare_surface<'m>(
        &mut self,
        held: &'m PendingMesh,
        view: SceneView,
    ) -> Option<PreparedSurface<'m>> {
        let scene = &held.mesh().scene;
        let surface = &held.mesh().surface;
        let phase = ScenePhase::of(held.mesh());
        let scissor = intersect_scissor(scene_scissor(scene, held.clip, view.page)?, view.visible)?;
        // Note shaded/volume shaders before uniform upload so mask eligibility
        // can reuse the shader slot and skip mask uploads for translucent draws.
        let shaded_index = match &surface.material {
            Material::Volume(volume) => {
                self.renderer.scene_pass.note_volume(&volume.shader);
                None
            }
            Material::Shaded(shaded) | Material::ShadedGlow(shaded) => {
                Some(self.renderer.scene_pass.note_shaded(&shaded.shader))
            }
            _ => None,
        };
        let mask_page = view
            .mask_page
            .filter(|_| writes_soft_mask(self.renderer, phase, held.alpha, shaded_index));
        let space = space_shading(held.mesh());
        let (uniform, mask_uniform) = self.upload_surface_uniforms(held, mask_page, space, view)?;
        let layout = self.renderer.scene_uniform_layout();
        let shaded = match &surface.material {
            Material::Shaded(shaded) | Material::ShadedGlow(shaded) => {
                let values = shaded_uniforms((&surface.transform, shaded), (view.eye, space))?;
                Some(self.recorder.upload_uniform(
                    UploadAllocatorId::SceneShaded,
                    scene_shaded_uniform_spec(),
                    &self.renderer.device,
                    layout,
                    bytemuck::bytes_of(&values),
                ))
            }
            _ => None,
        };
        let (buffers, staged) = self
            .renderer
            .scene_pass
            .mesh_buffers((&self.renderer.device, &mut *self.recorder), &surface.mesh);
        self.renderer.frame_stats.record_command_stats(staged);
        Some(PreparedSurface {
            held,
            phase,
            buffers,
            uniform,
            mask_uniform,
            shaded,
            shaded_index,
            scissor,
        })
    }

    fn upload_surface_uniforms(
        &mut self,
        held: &PendingMesh,
        mask_page: Option<ScenePage>,
        space: SpaceShading,
        view: SceneView,
    ) -> Option<(
        crate::frame_graph::UniformUpload,
        Option<crate::frame_graph::UniformUpload>,
    )> {
        let scene = &held.mesh().scene;
        let surface = &held.mesh().surface;
        let layout = self.renderer.scene_uniform_layout();
        let mut mask_uniform = None;
        let uniform = match &surface.material {
            Material::Volume(volume) => {
                let uniforms = volume_uniforms(
                    scene,
                    (&surface.transform, &surface.mesh, volume),
                    (
                        held.alpha,
                        source_region(&held.surface, held.mesh().content),
                    ),
                    (view.page, view.eye, space),
                )?;
                self.recorder.upload_uniform(
                    UploadAllocatorId::SceneVolume,
                    scene_volume_uniform_spec(),
                    &self.renderer.device,
                    layout,
                    bytemuck::bytes_of(&uniforms),
                )
            }
            material => {
                let shading = SurfaceShading {
                    transform: surface.transform,
                    material,
                    edges: surface.mesh.texture_edges(),
                    alpha: held.alpha,
                    source_region: source_region(&held.surface, held.mesh().content),
                    light_projection: view.light_projection.filter(|_| held.mesh().seen == 0),
                    backdrop_region: view.backdrop_region,
                    space,
                };
                let uniforms = surface_uniforms(scene, &shading, (view.page, view.eye))?;
                if let Some(mp) = mask_page {
                    let mask_u = uniforms.for_page(scene, &surface.transform, mp);
                    mask_uniform = Some(self.recorder.upload_uniform(
                        UploadAllocatorId::SceneSurface,
                        scene_surface_uniform_spec(),
                        &self.renderer.device,
                        layout,
                        bytemuck::bytes_of(&mask_u),
                    ));
                }
                self.recorder.upload_uniform(
                    UploadAllocatorId::SceneSurface,
                    scene_surface_uniform_spec(),
                    &self.renderer.device,
                    layout,
                    bytemuck::bytes_of(&uniforms),
                )
            }
        };
        Some((uniform, mask_uniform))
    }
}

#[derive(Clone, Copy)]
struct SceneView {
    page: ScenePage,
    visible: (u32, u32, u32, u32),
    mask_page: Option<ScenePage>,
    eye: Vec3,
    light_projection: Option<Mat4>,
    backdrop_region: [f32; 4],
}

struct PreparedSurface<'m> {
    held: &'m PendingMesh,
    phase: ScenePhase,
    buffers: SceneMeshBuffers,
    uniform: crate::frame_graph::UniformUpload,
    mask_uniform: Option<crate::frame_graph::UniformUpload>,
    /// For a shaded surface, the values its shader reads.
    shaded: Option<crate::frame_graph::UniformUpload>,
    // Index into `ScenePass::shaded` noted for this frame.
    shaded_index: Option<usize>,
    scissor: (u32, u32, u32, u32),
}

impl PreparedSurface<'_> {
    /// The seen space the surface lies in.
    fn seen(&self) -> usize {
        self.held.mesh().seen
    }

    /// The surface's texture, bound as the scene's shaders read it.
    fn texture(
        &self,
        (device, effects): (&wgpu::Device, &crate::effect_renderer::EffectRenderer),
    ) -> &wgpu::BindGroup {
        self.held.surface.source.texture.get_or_create_bind_group(
            device,
            &effects.effect_texture_bind_group_layout,
            &effects.effect_linear_sampler,
        )
    }

    /// The pipeline of `variant` the shader of a shaded surface built, and
    /// the values it reads, which [`Self::bind_shaded`] binds; `None` for
    /// any other surface, and for a shaded one while its shader builds and
    /// when it does not, which then draws lit.
    fn shaded_pipeline<'r>(
        &self,
        renderer: &'r crate::render::GpuRenderer,
        (variant, samples): (ShadedVariant, Multisample),
    ) -> Option<&'r wgpu::RenderPipeline> {
        self.shaded.as_ref()?;
        renderer.scene_shaded_pipeline(self.shaded_index?, (variant, samples))
    }

    /// Binds the values a shaded surface's shader reads, in the place of
    /// the copy of the page glass reads, after [`Self::bind`].
    fn bind_shaded(&self, pass: &mut wgpu::RenderPass<'_>) {
        if let Some(values) = &self.shaded {
            pass.set_bind_group(3, &values.bind_group, &[values.offset]);
        }
    }

    fn bind_mask(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        (device, effects): (&wgpu::Device, &crate::effect_renderer::EffectRenderer),
    ) {
        let texture = self.texture((device, effects));
        let uniform = self.mask_uniform.as_ref().unwrap_or(&self.uniform);
        pass.set_bind_group(0, texture, &[]);
        pass.set_bind_group(3, texture, &[]);
        pass.set_bind_group(1, &uniform.bind_group, &[uniform.offset]);
        pass.set_vertex_buffer(0, self.buffers.vertices.slice(..));
        pass.set_index_buffer(self.buffers.indices.slice(..), wgpu::IndexFormat::Uint32);
    }

    /// Binds the surface's texture, uniforms and mesh, and the copy of the
    /// page glass reads: a surface that reads none binds its own texture in
    /// the copy's place.
    fn bind(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        (device, effects): (&wgpu::Device, &crate::effect_renderer::EffectRenderer),
        backdrop: Option<&wgpu::BindGroup>,
    ) {
        let texture = self.texture((device, effects));
        pass.set_bind_group(0, texture, &[]);
        pass.set_bind_group(3, backdrop.unwrap_or(texture), &[]);
        pass.set_bind_group(1, &self.uniform.bind_group, &[self.uniform.offset]);
        pass.set_vertex_buffer(0, self.buffers.vertices.slice(..));
        pass.set_index_buffer(self.buffers.indices.slice(..), wgpu::IndexFormat::Uint32);
    }
}

/// Draws `draws`, a step's surfaces, on the pipeline the step set, or each
/// volume and shaded surface on its own pipeline of the step's variant: a
/// shaded surface whose shader has not built on the lit pipeline.
fn draw_surfaces<'d>(
    render_pass: &mut wgpu::RenderPass<'_>,
    (renderer, kind, samples): (&crate::render::GpuRenderer, StepPipeline, Multisample),
    draws: impl Iterator<Item = &'d PreparedSurface<'d>>,
    (device, backdrop): (&wgpu::Device, Option<&wgpu::BindGroup>),
) {
    let effects = &renderer.effect_renderer;
    for draw in draws {
        let mut shaded = false;
        match (kind, &draw.held.mesh().surface.material) {
            (StepPipeline::Volumes(variant), Material::Volume(volume)) => {
                let pipeline = renderer.scene_volume_pipeline(&volume.shader, (variant, samples));
                let Some(pipeline) = pipeline else {
                    continue;
                };
                render_pass.set_pipeline(pipeline);
            }
            (StepPipeline::Shaded(variant), _) => {
                let own = draw.shaded_pipeline(renderer, (variant, samples));
                shaded = own.is_some();
                // A glowing surface draws nothing until its shader builds,
                // so its first frames show no box of its content's colour
                let lit = || {
                    (!variant.adds())
                        .then(|| renderer.scene_surface_pipeline(variant.lit(), samples))
                        .flatten()
                };
                let Some(pipeline) = own.or_else(lit) else {
                    continue;
                };
                render_pass.set_pipeline(pipeline);
            }
            _ => {}
        }
        let (x, y, width, height) = draw.scissor;
        render_pass.set_scissor_rect(x, y, width, height);
        draw.bind(render_pass, (device, effects), backdrop);
        if shaded {
            draw.bind_shaded(render_pass);
        }
        render_pass.draw_indexed(0..draw.buffers.index_count, 0, 0..1);
    }
}

// The step that draws the glow an app's shader colours.
const SHADED_GLOW: (StepPipeline, ScenePhase) = (
    StepPipeline::Shaded(ShadedVariant::Glow),
    ScenePhase::ShadedGlow,
);

fn encode_scene_step(
    render_pass: &mut wgpu::RenderPass<'_>,
    (renderer, samples, shadow): (&crate::render::GpuRenderer, Multisample, StepShadow),
    (kind, phase): (StepPipeline, ScenePhase),
    (draws, soft_plans, windows, backdrop): (
        &[PreparedSurface<'_>],
        &[SoftSurfacePlan<'_>],
        Option<&PreparedWindows>,
        Option<&wgpu::BindGroup>,
    ),
) -> bool {
    let device = &renderer.device;
    let effects = &renderer.effect_renderer;
    let fixed = match kind {
        StepPipeline::OpaqueDepth => {
            draw_opaque_prepass(
                render_pass,
                (renderer, samples),
                (draws, soft_plans),
                (device, backdrop),
            );
            return false;
        }
        StepPipeline::TranslucentSoft => {
            draw_translucent_soft(
                render_pass,
                (renderer, samples, shadow.host_depth()),
                (draws, soft_plans),
                (device, backdrop),
            );
            return true;
        }
        StepPipeline::Shaded(ShadedVariant::ShadowedSoft | ShadedVariant::ShadowedSoftMasked)
            if shadow.uses_prepass() =>
        {
            draw_opaque_shaded_soft(
                render_pass,
                renderer,
                (draws, soft_plans),
                (device, backdrop),
            );
            return true;
        }
        StepPipeline::Fixed(kind) => match renderer.scene_surface_pipeline(kind, samples) {
            Some(pipeline) => Some(pipeline),
            None => return false,
        },
        StepPipeline::Volumes(_) | StepPipeline::Shaded(_) => None,
        StepPipeline::Portals(portal_pass) => {
            if let (Some(first), Some(windows)) = (draws.first(), windows) {
                encode_portals(
                    render_pass,
                    renderer,
                    (draws, windows, portal_pass),
                    (0, 0),
                    (device, first.texture((device, effects)), backdrop),
                );
            }
            return true;
        }
    };
    if let Some(pipeline) = fixed {
        render_pass.set_pipeline(pipeline);
    }
    draw_surfaces(
        render_pass,
        (renderer, kind, samples),
        phase_draws(draws, soft_plans, phase, shadow),
        (device, backdrop),
    );
    true
}

fn solid_texel_render(texture: Rc<OffscreenTarget>) -> SurfaceRender {
    SurfaceRender {
        source: CompositeSource {
            texture,
            content: SourceContent::Transient,
        },
        rect: DeviceRect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        },
        scale: 1.0,
        grid_dest: None,
        region: None,
        pixels: RetainedPixels::Final,
        // A mesh samples its surface through its texture coordinates.
        flat: false,
    }
}
