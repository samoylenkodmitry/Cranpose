// What a scene shows while the pipeline of its own colours compiles: the
// content of each flat surface that faces the eye straight, laid on the page
// where the camera shows it. A screen in a scene then has its text and its
// buttons in the scene's first frame. The surface gets its shadows and what
// stands in front of it with the pipeline.

use cranpose_ui_graphics::{BlendMode, Rect, space::Material};

use super::{
    PreparedSurface, ScenePhase, StepPipeline,
    prepass::{SoftSurfacePlan, StepShadow, phase_draws},
    target::source_region,
};
use crate::{
    draw_pass::{ResolvedComposite, ResolvedCompositeKind},
    effect_renderer::CompositeSampleMode,
    scene_pass::{ScenePage, ScenePipeline},
};

// How far a corner may lie from a straight rectangle, in pixels.
const STRAIGHT: f32 = 0.5;

// The stand-ins of the surfaces of `steps` that did not draw; `drew` has a bit
// for each step that did.
pub(super) fn stand_ins<'d>(
    (steps, drew): (&'d [(StepPipeline, ScenePhase)], u8),
    (draws, soft_plans, shadow): (
        &'d [PreparedSurface<'d>],
        &'d [SoftSurfacePlan<'d>],
        StepShadow,
    ),
    page: ScenePage,
) -> impl Iterator<Item = ResolvedComposite> + 'd {
    steps
        .iter()
        .enumerate()
        .filter(move |&(index, &(kind, phase))| {
            drew & (1 << index) == 0
                && phase == ScenePhase::Opaque
                && matches!(kind, StepPipeline::Fixed(kind) if kind != ScenePipeline::Depth)
        })
        .flat_map(move |(_, &(_, phase))| phase_draws(draws, soft_plans, phase, shadow))
        .filter_map(move |draw| draw.laid_on_page(page))
}

impl PreparedSurface<'_> {
    fn laid_on_page(&self, page: ScenePage) -> Option<ResolvedComposite> {
        let mesh = &*self.held.mesh;
        let own_colours = matches!(mesh.surface.material, Material::Unlit | Material::Emissive);
        if !(own_colours && mesh.surface.mesh.has_flat_texture_plane()) {
            return None;
        }
        let (scene, content) = (&*mesh.scene, mesh.content.size());
        let shown = mesh
            .surface
            .content_transform(&scene.camera, scene.rect.size(), content)?;
        let content = Rect::from_size(content);
        if !shown.rect_in_front(content) {
            return None;
        }
        let device = |[x, y]: [f32; 2]| {
            [
                (scene.rect.x + x) * page.scale,
                (scene.rect.y + y) * page.scale,
            ]
        };
        let [top_left, top_right, bottom_left, bottom_right] = shown.map_rect(content).map(device);
        let level = |a: f32, b: f32| (a - b).abs() < STRAIGHT;
        let straight = level(top_left[1], top_right[1])
            && level(bottom_left[1], bottom_right[1])
            && level(top_left[0], bottom_left[0])
            && level(top_right[0], bottom_right[0]);
        let size = [bottom_right[0] - top_left[0], bottom_right[1] - top_left[1]];
        if !(straight && size[0] > 0.0 && size[1] > 0.0) {
            return None;
        }
        let surface = &self.held.surface;
        let [x, y, width, height] = source_region(surface, mesh.content);
        let scissor = self.scissor;
        Some(ResolvedComposite {
            z_index: self.held.z,
            source: surface.source.texture.clone(),
            content: surface.source.content.clone(),
            dest: (top_left[0], top_left[1], size[0], size[1]),
            scissor: Some((
                page.offset[0] + scissor.0 as f32,
                page.offset[1] + scissor.1 as f32,
                scissor.2 as f32,
                scissor.3 as f32,
            )),
            kind: ResolvedCompositeKind::Blit {
                alpha: self.held.alpha,
                blend_mode: BlendMode::SrcOver,
                rounded_mask: None,
                sample_mode: CompositeSampleMode::Linear,
                source_viewport: Some((x, y, width, height)),
            },
        })
    }
}
