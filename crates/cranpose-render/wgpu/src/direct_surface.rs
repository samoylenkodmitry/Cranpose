// Centralized direct-render eligibility for the frame's presentable surface
// and its 3D scene passes.
//
// A single-sampled surface renders any frame whose format, usages and size
// match. A multisampled surface (such as a WebGL2 canvas with `antialias: true`)
// takes a frame directly only when the frame has exactly one 3D scene whose
// sample count matches the surface's own, has no glass or page-reading
// backdrop/effect, and draws only linear SrcOver 2D shapes and whole-pixel
// static text alongside that scene. Everything else — pure 2D frames,
// `Multisample::Off` scenes, overlapping scenes, glass, isolated layers and
// mismatched sample counts (such as 2x or 8x) — composes into the
// single-sampled composition target and converts into the surface.

use std::sync::Arc;

use cranpose_ui_graphics::{
    BlendMode, Rect,
    space::{Material, Multisample},
};

use crate::{
    collect::{LayerScene, SceneDraw, direct_translation},
    frame::SharedRects,
    frame_packet::FramePacket,
    offscreen::OffscreenTarget,
    render::{DIRECT_SURFACE_ROOT_USAGES, text_logical_geometry_for_draw},
    scene::{RunDraw, TextDraw, clip_holds},
};

// Real sample count of a 3D scene's multisample setting.
pub(crate) const fn multisample_samples(multisample: Multisample) -> u32 {
    match multisample {
        Multisample::Off => 1,
        Multisample::X4 => 4,
    }
}

// Whether a host (such as OpenXR) supplied a depth texture for the frame.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostDepthState {
    Absent,
    Present,
}

// Whether a 3D scene has already drawn into the current layer pass.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PriorScene {
    None,
    Drawn,
}

// Inputs to the frame-level direct-surface eligibility decision.
#[derive(Clone, Copy)]
pub(crate) struct DirectSurfaceCheck<'a> {
    pub(crate) texture: &'a wgpu::Texture,
    pub(crate) surface_samples: u32,
    pub(crate) composition_format: wgpu::TextureFormat,
    pub(crate) viewport: (u32, u32),
    pub(crate) packet: &'a FramePacket,
    pub(crate) host_depth: HostDepthState,
}

// Inputs to the scene-level direct-page decision.
#[derive(Clone, Copy)]
pub(crate) struct DirectSceneCheck<'a> {
    pub(crate) target: &'a OffscreenTarget,
    pub(crate) scene: &'a SceneDraw,
    pub(crate) page_window: Option<&'a SharedRects>,
    pub(crate) prior_scene: PriorScene,
    pub(crate) host_depth: HostDepthState,
}

// Whether the frame of `check.packet` may render straight into `check.texture`
// instead of composing into the single-sampled composition target first.
pub(crate) fn frame_uses_direct_surface(check: DirectSurfaceCheck<'_>) -> bool {
    let usage = check.texture.usage();
    let surface_ready = check.texture.format().remove_srgb_suffix() == check.composition_format
        && usage.contains(DIRECT_SURFACE_ROOT_USAGES)
        && (!check.packet.reads_page() || usage.contains(wgpu::TextureUsages::TEXTURE_BINDING))
        && (check.texture.width(), check.texture.height()) == check.viewport;
    if !surface_ready {
        return false;
    }
    let samples = check
        .surface_samples
        .max(check.texture.sample_count())
        .max(1);
    if samples <= 1 {
        return true;
    }
    if check.host_depth == HostDepthState::Present || check.packet.reads_page() {
        return false;
    }
    let mut scan = MultisampledScan {
        surface_samples: samples,
        root_scale: check.packet.root_scale,
        scene: None,
    };
    if !scan.visit_layer(&check.packet.root, [0.0, 0.0]) {
        return false;
    }
    if let Some(overlay) = check.packet.overlay.as_deref()
        && !scan.visit_layer(overlay, [0.0, 0.0])
    {
        return false;
    }
    scan.scene.is_some()
}

// Whether a 3D scene pass may render directly into a multisampled `page`
// using the page's built-in hardware antialiasing (no offscreen MSAA resolve).
pub(crate) fn scene_uses_direct_page<'m>(
    check: DirectSceneCheck<'_>,
    materials: impl IntoIterator<Item = &'m Material>,
) -> bool {
    check.target.is_multisampled()
        && check
            .target
            .matches_scene_multisample(check.scene.multisample)
        && check.page_window.is_none()
        && check.prior_scene == PriorScene::None
        && check.host_depth == HostDepthState::Absent
        && materials.into_iter().all(scene_material_allowed)
}

fn scene_material_allowed(material: &Material) -> bool {
    !matches!(material, Material::Glass(_))
}

struct MultisampledScan<'a> {
    surface_samples: u32,
    root_scale: f32,
    scene: Option<&'a Arc<SceneDraw>>,
}

impl<'a> MultisampledScan<'a> {
    fn visit_layer(&mut self, layer: &'a LayerScene, translation: [f32; 2]) -> bool {
        let scene = &layer.scene;
        if !layer_draws_match_direct(scene, self.root_scale, translation) {
            return false;
        }
        layer
            .children
            .iter()
            .all(|child| self.visit_child(child, translation))
    }

    fn visit_child(
        &mut self,
        child: &'a crate::collect::ChildLayer,
        translation: [f32; 2],
    ) -> bool {
        if !child.mesh.is_empty() {
            return self.visit_meshes(&child.mesh);
        }
        if child.alpha == 0.0 {
            return true;
        }
        if !child.in_place
            || child.effect.is_some()
            || child.backdrop.is_some()
            || child.rounded_clip.is_some()
            || child.blend_mode != BlendMode::SrcOver
        {
            return false;
        }
        let Some(delta) = direct_translation(child.transform) else {
            return false;
        };
        let next_translation = [
            translation[0] + delta.x * self.root_scale,
            translation[1] + delta.y * self.root_scale,
        ];
        self.visit_layer(&child.content, next_translation)
    }

    fn visit_meshes(&mut self, meshes: &'a [Arc<crate::collect::MeshChild>]) -> bool {
        for mesh in meshes {
            if !scene_material_allowed(&mesh.surface.material)
                || multisample_samples(mesh.scene.multisample) != self.surface_samples
            {
                return false;
            }
            match self.scene {
                None => self.scene = Some(&mesh.scene),
                Some(existing) if Arc::ptr_eq(existing, &mesh.scene) => {}
                Some(_) => return false,
            }
        }
        true
    }
}

fn layer_draws_match_direct(
    scene: &crate::scene::CompositorScene,
    root_scale: f32,
    translation: [f32; 2],
) -> bool {
    let has_unsupported_layer = scene.backdrop_layers.iter().any(|b| b.alpha != 0.0)
        || !scene.effect_layers.is_empty()
        || !scene.images.is_empty()
        || !scene.shadow_draws.is_empty()
        || !scene.rrect_shadows.is_empty();
    !has_unsupported_layer
        && scene.runs.iter().all(run_is_src_over)
        && scene
            .texts
            .iter()
            .all(|text| text_stays_whole_pixel(text, root_scale, translation))
}

fn run_is_src_over(run: &RunDraw) -> bool {
    run.segment_records()
        .all(|segment| segment.blend == BlendMode::SrcOver)
}

fn whole_pixel(value: f32) -> bool {
    value.is_finite() && value.fract() == 0.0
}

fn rect_is_whole_pixels(rect: Rect, scale: f32) -> bool {
    whole_pixel(rect.x * scale)
        && whole_pixel(rect.y * scale)
        && whole_pixel((rect.x + rect.width) * scale)
        && whole_pixel((rect.y + rect.height) * scale)
}

fn text_stays_whole_pixel(text: &TextDraw, root_scale: f32, translation: [f32; 2]) -> bool {
    let Some((logical_rect, _)) = text_logical_geometry_for_draw(text, root_scale) else {
        return true;
    };
    if !text.text.static_motion() || !whole_pixel(translation[0]) || !whole_pixel(translation[1]) {
        return false;
    }
    let Some(clip) = text.clip else {
        return true;
    };
    clip_holds(clip, text.glyph_reach(logical_rect, text.scale))
        || rect_is_whole_pixels(clip, root_scale)
}
