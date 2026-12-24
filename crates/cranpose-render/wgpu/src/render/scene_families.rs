// The pipelines a launch with no record builds as its first frame starts:
// those its first scene draws with beyond the stand-ins, the flat solid rect
// and the text on whole pixels its setup built. A walk of the scene names
// each by the choice its draw makes, and skips what only the frame's passes
// decide, so a launch builds nothing its first screen does not draw.

use cranpose_ui_graphics::{BlendMode, ImagePixelFormat};

use super::{GlyphQuads, GpuRenderer, ImageVariant, PassDepth};
use crate::{
    collect::uniform_scale_translation,
    frame::{MAX_RESOLVE_DEPTH, in_place_space, renders_flat},
    frame_packet::FramePacket,
    geometry::SegmentTransform,
    pipeline_compiler::{CompileLane, FrameGuard},
    scenes::SceneView,
};

// A layer composite a scene draws with: the blit of a surface on its
// parent's pixel grid, or the projective blit of a flat surface's whole texels,
// each through a rounded mask or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LayerComposite {
    GridBlit { masked: bool },
    FlatProjective { masked: bool },
}

// A source-over pipeline, without a depth buffer, that a scene draws with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    TurnedText,
    Shadow,
    Image { alpha_mask: bool, rounded: bool },
    Composite(LayerComposite),
}

impl Family {
    const ALL: [Self; 10] = [
        Self::TurnedText,
        Self::Shadow,
        Self::Image {
            alpha_mask: false,
            rounded: false,
        },
        Self::Image {
            alpha_mask: true,
            rounded: false,
        },
        Self::Image {
            alpha_mask: false,
            rounded: true,
        },
        Self::Image {
            alpha_mask: true,
            rounded: true,
        },
        Self::Composite(LayerComposite::GridBlit { masked: false }),
        Self::Composite(LayerComposite::GridBlit { masked: true }),
        Self::Composite(LayerComposite::FlatProjective { masked: false }),
        Self::Composite(LayerComposite::FlatProjective { masked: true }),
    ];

    fn bit(self) -> u16 {
        1 << match self {
            Self::TurnedText => 0,
            Self::Shadow => 1,
            Self::Image {
                alpha_mask,
                rounded,
            } => 2 + u16::from(alpha_mask) + 2 * u16::from(rounded),
            Self::Composite(LayerComposite::GridBlit { masked }) => 6 + u16::from(masked),
            Self::Composite(LayerComposite::FlatProjective { masked }) => 8 + u16::from(masked),
        }
    }
}

// The families a scene draws with.
#[derive(Clone, Copy, Default)]
struct SceneFamilies(u16);

impl SceneFamilies {
    // The families the layers from `root`, drawn at `scale` device pixels a
    // logical pixel, draw with.
    fn of(root: SceneView<'_>, scale: f32) -> Self {
        let mut families = Self::default();
        families.add_layer(root, (SegmentTransform::IDENTITY, scale), 0);
        families
    }

    fn insert(&mut self, family: Family) {
        self.0 |= family.bit();
    }

    fn iter(self) -> impl Iterator<Item = Family> {
        Family::ALL
            .into_iter()
            .filter(move |family| self.0 & family.bit() != 0)
    }

    // Adds the families `layer` draws with at `scale`, its draws moved by
    // `transform`, as the frame's passes choose them.
    fn add_layer(
        &mut self,
        layer: SceneView<'_>,
        (transform, scale): (SegmentTransform, f32),
        depth: usize,
    ) {
        if depth >= MAX_RESOLVE_DEPTH {
            return;
        }
        if !transform.is_identity() && !layer.texts().is_empty() {
            self.insert(Family::TurnedText);
        }
        if !layer.rrect_shadows().is_empty() {
            self.insert(Family::Shadow);
        }
        for image in layer.images() {
            if image.blend_mode == BlendMode::SrcOver {
                self.insert(Family::Image {
                    alpha_mask: matches!(image.image.format(), ImagePixelFormat::Alpha8 { .. }),
                    rounded: image.rounding.is_some() && image.clip.is_some(),
                });
            }
        }
        // A layer with a backdrop or an effect range composites every child.
        let in_place_allowed = !layer.contains_backdrop() && layer.effect_layers().is_empty();
        for child in layer.children() {
            // A mesh child draws in the scene's 3D pass.
            if !layer.mesh(child).is_empty() {
                continue;
            }
            let content = layer.content(child);
            if in_place_allowed
                && child.in_place
                && let Some((own, content_scale)) = in_place_space(child, scale)
            {
                self.add_layer(content, (own.then(transform), content_scale), depth + 1);
                continue;
            }
            let surface = (SegmentTransform::IDENTITY, scale * child.surface_scale);
            self.add_layer(content, surface, depth + 1);
            // An effect, a backdrop or another blend composites otherwise.
            if layer.effect(child).is_some()
                || layer.backdrop(child).is_some()
                || child.blend_mode != BlendMode::SrcOver
            {
                continue;
            }
            let on_grid = uniform_scale_translation(child.transform)
                .is_some_and(|(uniform, _)| (uniform - child.surface_scale).abs() <= 1e-4);
            let masked = child.corner_radii.is_some();
            if on_grid {
                self.insert(Family::Composite(LayerComposite::GridBlit { masked }));
            } else if renders_flat(layer, child) {
                self.insert(Family::Composite(LayerComposite::FlatProjective { masked }));
            }
        }
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the first scene's warm-ups in their file"
)]
impl GpuRenderer {
    // Enters a frame of `packet`. The first frame of a launch with no record
    // first queues, off-frame, the pipelines its scene draws with, which its
    // passes would otherwise ask for only as each starts.
    pub(super) fn enter_frame(&self, packet: &FramePacket) -> FrameGuard {
        if self.drawn_scene_update.is_none() && self.pipelines.device_cache.records.is_empty() {
            let root = packet.scenes.view(packet.root);
            for family in SceneFamilies::of(root, packet.root_scale).iter() {
                self.warm_family(family);
            }
        }
        self.pipelines.compiler.enter_frame()
    }

    fn warm_family(&self, family: Family) {
        let (depth, lane) = (PassDepth::Off, CompileLane::WarmUp);
        let pipelines = &self.pipelines;
        match family {
            Family::TurnedText => pipelines.prefetch_glyph_quads(
                std::iter::once(GlyphQuads::Turned),
                (depth, lane),
                &mut |_| {},
            ),
            Family::Shadow => {
                pipelines.prefetch_shadow_pipeline((depth, lane), &mut |_| {});
            }
            Family::Image {
                alpha_mask,
                rounded,
            } => {
                let variant = ImageVariant {
                    depth,
                    alpha_mask,
                    rounded,
                };
                let blend = BlendMode::SrcOver;
                drop(pipelines.image_pipeline_resource(blend, variant).prefetch(
                    lane,
                    &pipelines.compiler,
                    pipelines.adapter_backend,
                    || pipelines.image_pipeline_job(blend, variant),
                ));
            }
            Family::Composite(composite) => {
                self.effect_renderer.warm_composite(&self.device, composite);
            }
        }
    }
}
