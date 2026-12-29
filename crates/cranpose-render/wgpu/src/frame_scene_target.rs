// Where a scene's pass draws. A scene of one sample in each pixel draws onto
// the page, over what it holds. A multisampled scene cannot: a pass loads
// what an attachment holds only into an attachment as many samples deep,
// while the page holds one. It draws into targets of its own, several
// samples deep, cleared to transparent. Each pass averages them into a
// texture, which a composite then lays over the page where the scene shows.
// Premultiplied colour laid over transparent and then over the page is the
// colour laid over the page. Glow, which adds colour and keeps alpha, adds
// the same way. The targets take the scene's size, within the page's, so a
// scene that scrolls finds the same targets each frame. They lie over the
// part of the scene the page shows.
//
// A scene of one sample draws apart like that too, into the texture itself,
// where the page is the canvas of WebGL: a pass into the canvas has no depth.
//
// A scene that covers a page which still holds only its transparent clear
// needs no composite: its one pass clears the samples and averages them
// into the page, which that pass replaces. The samples are a transient
// attachment that the pass drops, so a tiled GPU never writes them out: on
// GLES with `GL_EXT_multisampled_render_to_texture` the driver averages in
// tile memory as it writes the page, and on Vulkan the pass resolves in its
// subpass.

use std::rc::Rc;

use cranpose_ui_graphics::{
    BlendMode, Rect,
    space::{Material, Multisample},
};

use super::{
    super::{
        DeviceRect, FrameExecutor, LayerPass, SurfaceRender, composite_z, draw_op_z,
        filtered_ops_in_range, is_transparent_clear,
    },
    PendingMesh, PreparedSurface, ScenePhase, StepPipeline,
    prepass::StepShadow,
};
use crate::{
    collect::SceneDraw,
    draw_pass::{ResolvedComposite, ResolvedCompositeKind, SourceContent},
    effect_renderer::CompositeSampleMode,
    frame_graph::FrameCommandRecorder,
    offscreen::OffscreenTarget,
    scene_pass::{ScenePage, ScenePipeline, VolumeVariant, scene_scissor},
};

// The colour, depth and stencil a scene's passes draw into, the page as its
// shaders see it, and the samples they take.
pub(super) struct SceneTarget {
    pub(super) page: ScenePage,
    pub(super) samples: Multisample,
    depth: wgpu::TextureView,
    // Whether the passes leave their depth in `depth`, which a host reads after the frame
    keeps_depth: bool,
    colour: SceneColour,
}

enum SceneColour {
    // The page itself, which the passes draw over.
    Page(Rc<OffscreenTarget>),
    // A texture of the scene's own, cleared at each pass, which each pass lays
    // over the page at `z`, where `shown`, the pixels of the targets the page
    // shows, lie. It holds the average of `samples`, the colour several samples
    // deep, or what the pass of a scene of one sample draws.
    Apart {
        samples: Option<wgpu::TextureView>,
        z: usize,
        shown: (u32, u32, u32, u32),
    },
    // Colour several samples deep, cleared, that the pass averages into the
    // page whole, which held nothing but its transparent clear.
    Resolving {
        view: wgpu::TextureView,
        page: Rc<OffscreenTarget>,
    },
    // The colour of a pass that writes only depth: cleared, and never stored.
    Placeholder(wgpu::TextureView),
}

impl SceneTarget {
    // The z below which a capture of the page sees what the scene's passes
    // have drawn, for a scene whose first surface lies at `z`.
    pub(super) fn drawn_below(&self, z: usize) -> usize {
        match self.colour {
            SceneColour::Page(_) | SceneColour::Resolving { .. } | SceneColour::Placeholder(_) => z,
            SceneColour::Apart { .. } => z + 1,
        }
    }

    // The depth and stencil the passes draw against, and how they store the depth: a host's
    // view keeps it and notifies `note_host`.
    pub(super) fn depth_for_pass(
        &self,
        note_host: impl FnOnce(),
    ) -> (&wgpu::TextureView, wgpu::StoreOp) {
        let store = if self.keeps_depth {
            note_host();
            wgpu::StoreOp::Store
        } else {
            wgpu::StoreOp::Discard
        };
        (&self.depth, store)
    }

    // The colour a pass draws into: the page, which keeps what it holds, or
    // `own`, cleared: straight, or as the average of the samples, which the
    // pass drops.
    pub(super) fn colour<'a>(
        &'a self,
        own: Option<&'a OffscreenTarget>,
    ) -> wgpu::RenderPassColorAttachment<'a> {
        let own = own.map(|own| &own.view);
        let (view, resolve_target, ops) = match &self.colour {
            SceneColour::Page(page) => (
                &page.view,
                None,
                wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            ),
            SceneColour::Apart {
                samples: Some(samples),
                ..
            } => (samples, own, cleared_and_dropped()),
            SceneColour::Apart { samples: None, .. } => (
                own.expect("a scene apart has a texture of its own"),
                None,
                wgpu::Operations {
                    store: wgpu::StoreOp::Store,
                    ..cleared_and_dropped()
                },
            ),
            SceneColour::Resolving { view, page } => {
                (view, Some(&page.view), cleared_and_dropped())
            }
            SceneColour::Placeholder(view) => (view, None, cleared_and_dropped()),
        };
        wgpu::RenderPassColorAttachment {
            view,
            resolve_target,
            depth_slice: None,
            ops,
        }
    }

    pub(super) fn visible_rect(&self) -> (u32, u32, u32, u32) {
        match self.colour {
            SceneColour::Apart { shown, .. } => shown,
            SceneColour::Page(_) | SceneColour::Resolving { .. } | SceneColour::Placeholder(_) => {
                (0, 0, self.page.size.0, self.page.size.1)
            }
        }
    }

    // The composite that lays `own`, the texture a pass drew the scene into,
    // over the page where the scene shows.
    pub(super) fn composite(&self, own: Option<Rc<OffscreenTarget>>) -> Option<ResolvedComposite> {
        let (&SceneColour::Apart { z, shown, .. }, Some(source)) = (&self.colour, own) else {
            return None;
        };
        let (x, y, width, height) = (
            shown.0 as f32,
            shown.1 as f32,
            shown.2 as f32,
            shown.3 as f32,
        );
        Some(ResolvedComposite {
            z_index: z,
            source,
            content: SourceContent::Transient,
            dest: (
                self.page.offset[0] + x,
                self.page.offset[1] + y,
                width,
                height,
            ),
            scissor: None,
            kind: ResolvedCompositeKind::Blit {
                alpha: 1.0,
                blend_mode: BlendMode::SrcOver,
                rounded_mask: None,
                sample_mode: CompositeSampleMode::Nearest,
                source_viewport: Some((x, y, width, height)),
            },
        })
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "scene target helpers in their file"
)]
impl LayerPass<'_> {
    fn holds_glass(&self) -> bool {
        self.meshes
            .iter()
            .any(|held| matches!(held.mesh().surface.material, Material::Glass(_)))
    }

    // Whether `scene`, whose first surface lies at `z`, draws in a texture of its own and
    // reads nothing of the page: it holds no glass.
    pub(super) fn draws_apart(&self, scene: &SceneDraw, z: usize) -> bool {
        !draws_onto(&self.page.texture, scene)
            && !self.holds_glass()
            && !self.resolves_into_page(scene, z)
    }

    // Whether `scene`, whose first surface lies at `z`, can average its samples straight into the
    // page: it covers the page whole, the page still holds its transparent clear, and nothing
    // below `z` has drawn or waits to draw. Glass reads the page its scene drew, so a pass of its
    // own follows the first and needs the page the first left. Where a window of the page is
    // drawn again, the rest keeps the frame before's pixels.
    pub(super) fn resolves_into_page(&self, scene: &SceneDraw, z: usize) -> bool {
        let texture = &self.page.texture;
        let size = (texture.width, texture.height);
        let page = ScenePage {
            scale: self.scale,
            offset: self.page.offset,
            size,
        };
        scene.multisample != Multisample::Off
            && !self.holds_glass()
            && self.page.window.is_none()
            && is_transparent_clear(self.load_op)
            && scene_scissor(scene, None, page) == Some((0, 0, size.0, size.1))
            && (scene.rect.x * self.scale - self.page.offset[0]).floor() == 0.0
            && (scene.rect.y * self.scale - self.page.offset[1]).floor() == 0.0
            && self.deferred.iter().all(|op| draw_op_z(op) >= z)
            && self
                .pending
                .iter()
                .all(|composite| composite_z(composite) >= z)
            && self
                .in_place
                .iter()
                .all(|&index| self.layer.children()[index].z_index >= z)
            && filtered_ops_in_range(self.layer.draw_ops(), self.drawn_z, z, self.excluded)
                .is_empty()
    }
}

// Whether the passes of `scene` draw onto `page` itself, over what it holds.
fn draws_onto(page: &OffscreenTarget, scene: &SceneDraw) -> bool {
    scene.multisample == Multisample::Off && !page.is_webgl_canvas()
}

fn cleared_and_dropped() -> wgpu::Operations<wgpu::Color> {
    wgpu::Operations {
        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        store: wgpu::StoreOp::Discard,
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "3D steps in their files")]
impl<C: FrameCommandRecorder> FrameExecutor<'_, '_, C> {
    // The target the passes of `scene`, whose first surface lies at `z` in
    // `pass`, draw into; `None` when a scene that draws apart covers no pixel
    // of the page.
    pub(super) fn scene_target(
        &mut self,
        pass: &LayerPass<'_>,
        scene: &SceneDraw,
        (z, into_page): (usize, bool),
    ) -> Option<SceneTarget> {
        let texture = &pass.page.texture;
        let page = ScenePage {
            scale: pass.scale,
            offset: pass.page.offset,
            size: (texture.width, texture.height),
        };
        let renderer = &mut *self.renderer;
        let samples = scene.multisample;
        if draws_onto(texture, scene) {
            let (depth, keeps_depth) = renderer.depth_targets.scene(&renderer.device, page.size);
            return Some(SceneTarget {
                page,
                samples,
                depth,
                keeps_depth,
                colour: SceneColour::Page(Rc::clone(texture)),
            });
        }
        if into_page {
            let format = renderer.pipelines.composition_format;
            let (view, depth) = renderer
                .sampled_targets
                .scene(&renderer.device, (page.size, format, samples));
            return Some(SceneTarget {
                page,
                samples,
                depth,
                keeps_depth: false,
                colour: SceneColour::Resolving {
                    view,
                    page: Rc::clone(texture),
                },
            });
        }
        let (left, top, width, height) = scene_scissor(scene, None, page)?;
        let max_dim = renderer.device.limits().max_texture_dimension_2d;
        let (size_x, origin_x, shown_x) = sampled_axis_layout(
            scene.rect.x * pass.scale - page.offset[0],
            scene.rect.width * pass.scale,
            (left, width),
            (page.size.0, max_dim),
        );
        let (size_y, origin_y, shown_y) = sampled_axis_layout(
            scene.rect.y * pass.scale - page.offset[1],
            scene.rect.height * pass.scale,
            (top, height),
            (page.size.1, max_dim),
        );
        let size = (size_x, size_y);
        let (samples_view, depth) = if samples == Multisample::Off {
            (None, renderer.depth_targets.scene(&renderer.device, size).0)
        } else {
            let format = renderer.pipelines.composition_format;
            let (view, depth) = renderer
                .sampled_targets
                .scene(&renderer.device, (size, format, samples));
            (Some(view), depth)
        };
        Some(SceneTarget {
            page: ScenePage {
                scale: page.scale,
                offset: [
                    page.offset[0] + origin_x as f32,
                    page.offset[1] + origin_y as f32,
                ],
                size,
            },
            samples,
            depth,
            keeps_depth: false,
            colour: SceneColour::Apart {
                samples: samples_view,
                z,
                shown: (shown_x, shown_y, width, height),
            },
        })
    }

    // Lets the passes that follow draw into the textures that lie on the page of
    // `pass` already. Only a page beneath no backdrop, as a WebGL canvas, may
    // forget what was drawn on it.
    pub(super) fn reuse_drawn(&mut self, pass: &mut LayerPass<'_>) {
        pass.drawn.clear();
        let mut index = 0;
        while let Some((_, target)) = self.transients.get(index) {
            if Rc::strong_count(target) == 1 {
                let (descriptor, target) = self.transients.swap_remove(index);
                self.recorder
                    .release_transient_offscreen(descriptor, target);
            } else {
                index += 1;
            }
        }
    }

    // The texture that the next pass into `target` leaves the scene in, for a
    // scene that draws apart.
    pub(super) fn scene_texture(&mut self, target: &SceneTarget) -> Option<Rc<OffscreenTarget>> {
        match target.colour {
            SceneColour::Page(_) | SceneColour::Resolving { .. } | SceneColour::Placeholder(_) => {
                None
            }
            SceneColour::Apart { .. } => {
                Some(self.acquire_transient("Scene Apart", target.page.size.0, target.page.size.1))
            }
        }
    }

    // The target of the pass that writes the host's depth for a scene of several samples: the
    // host's view, cleared and stored, behind a colour that the pass clears and drops, with one
    // sample in each pixel. `None` where the host gave no view of the page's size.
    pub(super) fn host_depth_target(&mut self, page: ScenePage) -> Option<SceneTarget> {
        let renderer = &mut *self.renderer;
        let depth = renderer.depth_targets.host(page.size)?;
        let format = renderer.pipelines.composition_format;
        let colour = renderer
            .depth_targets
            .placeholder(&renderer.device, page.size, format);
        Some(SceneTarget {
            page,
            samples: Multisample::Off,
            depth,
            keeps_depth: true,
            colour: SceneColour::Placeholder(colour),
        })
    }

    // Leaves the host's depth for a scene of several samples, which the pass of the samples cannot
    // store: one wgpu depth attachment holds one sample count, and a depth of four samples per
    // pixel costs four times the bandwidth to store and read back. A second pass with one sample
    // draws the surfaces again with the depth pipelines, so each pixel holds the depth of its
    // centre. The pass draws only the steps that the colour pass drew, so the depth never shows
    // what the picture does not. `drawn` is `None` where the scene did not average into the page
    // whole: the host's depth then holds the far plane, as the clear leaves it. A host with no
    // depth, and a scene of one sample, which stores its depth in its own pass, run nothing.
    pub(super) fn write_host_depth(
        &mut self,
        (pass, target, page): (&mut LayerPass<'_>, &SceneTarget, ScenePage),
        (steps, drawn): (&[(StepPipeline, ScenePhase)], Option<u8>),
        draws: &[PreparedSurface<'_>],
    ) {
        if target.samples == Multisample::Off {
            return;
        }
        if !self.renderer.depth_targets.has_host(page.size) {
            return;
        }
        let mut depth_steps = [(
            StepPipeline::Fixed(ScenePipeline::Depth),
            ScenePhase::Opaque,
        ); 5];
        let mut count = 0;
        let mut has_opaque = false;
        let mut has_shaded = false;
        for (index, &(kind, phase)) in steps.iter().enumerate() {
            if !drawn.is_some_and(|mask| mask & (1 << index) != 0) {
                continue;
            }
            match kind {
                StepPipeline::Fixed(
                    ScenePipeline::Plain
                    | ScenePipeline::Shadowed
                    | ScenePipeline::ShadowedSoft
                    | ScenePipeline::ShadowedSoftMasked,
                ) if !has_opaque => {
                    has_opaque = true;
                    depth_steps[count] = (StepPipeline::Fixed(ScenePipeline::Depth), phase);
                    count += 1;
                }
                StepPipeline::Shaded(variant) if !variant.adds() && !has_shaded => {
                    has_shaded = true;
                    depth_steps[count] = (StepPipeline::Fixed(ScenePipeline::Depth), phase);
                    count += 1;
                }
                StepPipeline::TranslucentSoft => {
                    if !has_opaque {
                        has_opaque = true;
                        depth_steps[count] = (
                            StepPipeline::Fixed(ScenePipeline::Depth),
                            ScenePhase::Opaque,
                        );
                        count += 1;
                    }
                    if !has_shaded {
                        has_shaded = true;
                        depth_steps[count] = (
                            StepPipeline::Fixed(ScenePipeline::Depth),
                            ScenePhase::Shaded,
                        );
                        count += 1;
                    }
                }
                StepPipeline::Volumes(_) => {
                    depth_steps[count] = (StepPipeline::Volumes(VolumeVariant::Depth), phase);
                    count += 1;
                }
                _ => {}
            }
        }
        if count == 0 {
            self.renderer
                .depth_targets
                .clear_host(self.recorder, page.size);
            return;
        }
        let Some(depth) = self.host_depth_target(page) else {
            return;
        };
        let ran = self.encode_steps(
            (pass, &depth, StepShadow::None),
            &depth_steps[..count],
            (draws, None, None),
        );
        if ran.is_none() {
            self.renderer
                .depth_targets
                .clear_host(self.recorder, page.size);
        }
    }
}

pub(super) fn intersect_scissor(
    (x, y, width, height): (u32, u32, u32, u32),
    (bx, by, bwidth, bheight): (u32, u32, u32, u32),
) -> Option<(u32, u32, u32, u32)> {
    let left = x.max(bx);
    let top = y.max(by);
    let right = x.saturating_add(width).min(bx.saturating_add(bwidth));
    let bottom = y.saturating_add(height).min(by.saturating_add(bheight));
    (right > left && bottom > top).then(|| (left, top, right - left, bottom - top))
}

// Anchors an offscreen multisampled target to the scene's own pixel grid so
// integer scrolling keeps projection, 2x2 derivative quads, and half-res shadow
// phase invariant. Returns `(target_size, origin_in_page, shown_start)`.
fn sampled_axis_layout(
    scene_start: f32,
    scene_len: f32,
    (vis_start, vis_len): (u32, u32),
    (page_len, max_dim): (u32, u32),
) -> (u32, i64, u32) {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "scene lengths are positive finite pixel extents clamped by max_dim"
    )]
    let (anchor, span) = (
        scene_start.floor() as i64,
        (scene_len.ceil().max(1.0) as u32 + 1).next_multiple_of(2),
    );
    let max_even = (max_dim & !1).max(2);
    if span <= page_len.saturating_add(2)
        && span <= max_even
        && let Ok(shown_start) = u32::try_from(i64::from(vis_start) - anchor)
        && shown_start.saturating_add(vis_len) <= span
    {
        return (span, anchor, shown_start);
    }
    // Oversized scene: slide an even-aligned window on the scene's 2x2 grid.
    let size = page_len.saturating_add(2).next_multiple_of(2).min(max_even);
    let vis_in_scene = (i64::from(vis_start) - anchor).max(0);
    let origin = anchor + (vis_in_scene & !1);
    if let Ok(shown_start) = u32::try_from(i64::from(vis_start) - origin)
        && shown_start.saturating_add(vis_len) <= size
    {
        return (size, origin, shown_start);
    }
    (vis_len.max(1).min(max_dim), i64::from(vis_start), 0)
}

// The device pixels a scene's glass reads behind it: the pixels each glass
// surface covers, widened by half on each side for the rays it bends outward,
// within the scene; the whole scene where a surface reaches behind the eye.
pub(super) fn glass_backdrop(
    meshes: &[PendingMesh],
    page: ScenePage,
    full_page: ScenePage,
) -> Option<DeviceRect> {
    let page_bounds = DeviceRect {
        x: full_page.offset[0],
        y: full_page.offset[1],
        width: full_page.size.0 as f32,
        height: full_page.size.1 as f32,
    };
    let mut covered: Option<DeviceRect> = None;
    for held in meshes {
        if !matches!(held.mesh().surface.material, Material::Glass(_)) {
            continue;
        }
        let scene = &held.mesh().scene;
        let Some((left, top, width, height)) = scene_scissor(scene, held.clip, page) else {
            continue;
        };
        let Some(shown) = (DeviceRect {
            x: left as f32 + page.offset[0],
            y: top as f32 + page.offset[1],
            width: width as f32,
            height: height as f32,
        })
        .intersect(page_bounds) else {
            continue;
        };
        let surface = &held.mesh().surface;
        let reach =
            crate::scene_pass::surface_page_bounds(scene, &surface.transform, &surface.mesh, page)
                .and_then(|[left, top, right, bottom]| {
                    let margin = (right - left).max(bottom - top) * 0.5;
                    DeviceRect {
                        x: left + page.offset[0],
                        y: top + page.offset[1],
                        width: right - left,
                        height: bottom - top,
                    }
                    .expand(margin)
                    .intersect(shown)
                })
                .unwrap_or(shown);
        covered = Some(covered.map_or(reach, |covered| covered.union(reach)));
    }
    covered.map(DeviceRect::snap_out)
}

// The texels of `content`, in the surface's local coordinates, within the
// surface's texture: its top left texel and its size.
pub(super) fn source_region(surface: &SurfaceRender, content: Rect) -> [f32; 4] {
    let (region_x, region_y) = surface
        .region
        .map_or((0.0, 0.0), |region| (region.x, region.y));
    [
        region_x + content.x * surface.scale - surface.rect.x,
        region_y + content.y * surface.scale - surface.rect.y,
        content.width * surface.scale,
        content.height * surface.scale,
    ]
}
