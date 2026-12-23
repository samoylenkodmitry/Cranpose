// Eligibility and composite wiring for backdrop stages that sample straight
// from the materialized layer page instead of copying into a capture atlas.

use std::{rc::Rc, sync::Arc};

use cranpose_ui_graphics::{BlendMode, SubstrateSpec, is_gradient_blur_shader};

use super::{
    AtlasPlacement, BatchedEffect, CompositeSampleMode, CompositeSource, LayerPass, MAX_SUBSTRATES,
    PendingBackdrop, StageSideRegions, region_tuple, stage_plan::StageLayout,
};
use crate::{
    draw_pass::{ResolvedComposite, ResolvedCompositeKind, SourceContent},
    offscreen::OffscreenTarget,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DirectPageSource {
    None,
    SideBlur,
    TargetBlendedSubstrates,
}

impl DirectPageSource {
    pub(super) fn composite_mode(self, glass_as_blit: bool) -> StageCompositeMode {
        if glass_as_blit {
            StageCompositeMode::GlassAsBlit
        } else if self == Self::TargetBlendedSubstrates {
            StageCompositeMode::TargetBlendedSubstrates
        } else {
            StageCompositeMode::Normal
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StageCompositeMode {
    Normal,
    GlassAsBlit,
    TargetBlendedSubstrates,
}

fn preserves_opaque_alpha(composite: &ResolvedComposite) -> bool {
    match composite.kind {
        ResolvedCompositeKind::Blit { blend_mode, .. }
        | ResolvedCompositeKind::Projective { blend_mode, .. } => {
            blend_mode == BlendMode::SrcOver
                || matches!(composite.content, SourceContent::BakedBackdrop { .. })
        }
        ResolvedCompositeKind::Shader { .. } => true,
    }
}

fn disjoint_visible_rects(
    members: &[(usize, AtlasPlacement)],
    items: &[PendingBackdrop<'_>],
) -> bool {
    for (pos, &(first, _)) in members.iter().enumerate() {
        let rect = items[first].visible;
        if members[pos + 1..]
            .iter()
            .any(|&(other, _)| rect.intersect(items[other].visible).is_some())
        {
            return false;
        }
    }
    true
}

fn target_blended_gradient_blur_member(
    index: usize,
    items: &[PendingBackdrop<'_>],
    layout: &StageLayout,
) -> bool {
    let Some(BatchedEffect::Shader(shader)) = items[index].batched else {
        return false;
    };
    let substrates = &layout.substrates[index];
    is_gradient_blur_shader(shader)
        && !substrates.is_empty()
        && substrates.iter().enumerate().all(|(order, planned)| {
            matches!(planned.spec, SubstrateSpec::Blur { .. })
                && layout.side[index]
                    .substrates
                    .get(order)
                    .copied()
                    .flatten()
                    .is_some()
        })
}

pub(super) fn source_mode(
    pass: &LayerPass<'_>,
    members: &[(usize, AtlasPlacement)],
    items: &[PendingBackdrop<'_>],
    layout: &StageLayout,
) -> DirectPageSource {
    let all_side_blur = members.iter().all(|&(index, _)| {
        items[index].batched.and_then(BatchedEffect::blur).is_some()
            && layout.side[index].blur.is_some()
            && layout.substrates[index]
                .iter()
                .all(|substrate| substrate.atlas_slot.is_none())
    });
    if all_side_blur {
        return DirectPageSource::SideBlur;
    }
    let opaque_base = matches!(pass.beneath.base, wgpu::LoadOp::Clear(color) if color.a >= 1.0);
    if !members.is_empty()
        && opaque_base
        && pass.drawn.iter().all(preserves_opaque_alpha)
        && disjoint_visible_rects(members, items)
        && members
            .iter()
            .all(|&(index, _)| target_blended_gradient_blur_member(index, items, layout))
    {
        return DirectPageSource::TargetBlendedSubstrates;
    }
    DirectPageSource::None
}

// Builds the composite for every member of one stage atlas: target-blended
// gradient blurs read only their downscaled substrates and blend over the
// opaque target page; blurs read their downscaled slot; other shaders read
// their capture region.
pub(super) fn stage_composites_into(
    texture: &Rc<OffscreenTarget>,
    side: Option<&StageSideRegions<'_>>,
    items: &[PendingBackdrop<'_>],
    members: &[(usize, AtlasPlacement)],
    mode: StageCompositeMode,
    out: &mut Vec<ResolvedComposite>,
) {
    out.extend(
        members
            .iter()
            .enumerate()
            .map(|(member, (index, placement))| {
                let item = &items[*index];
                let (capture_width, capture_height) = item.capture_rect.pixel_size();
                let capture_size = (capture_width as f32, capture_height as f32);
                let (source, region, logical_size) =
                    if mode == StageCompositeMode::TargetBlendedSubstrates {
                        let side = side.expect("target-blended stage builds blur substrates");
                        (&side.result, None, Some(capture_size))
                    } else if let Some((blurred, slot)) =
                        side.and_then(|side| side.blurred_slot(member))
                    {
                        (blurred, Some(region_tuple(slot)), Some(capture_size))
                    } else {
                        (
                            texture,
                            Some((
                                placement.x as f32,
                                placement.y as f32,
                                capture_size.0,
                                capture_size.1,
                            )),
                            None,
                        )
                    };
                let substrate_regions =
                    side.map_or([None; MAX_SUBSTRATES], |side| side.substrates[member]);
                let kind = match item.batched.expect("packed items are batched") {
                    _ if mode == StageCompositeMode::GlassAsBlit => ResolvedCompositeKind::Blit {
                        alpha: item.alpha,
                        blend_mode: BlendMode::SrcOver,
                        rounded_mask: item.rounded_mask,
                        sample_mode: CompositeSampleMode::Nearest,
                        source_viewport: region,
                    },
                    BatchedEffect::Blur(_) => ResolvedCompositeKind::Blit {
                        alpha: item.alpha,
                        blend_mode: BlendMode::SrcOver,
                        rounded_mask: item.rounded_mask,
                        sample_mode: CompositeSampleMode::Linear,
                        source_viewport: region,
                    },
                    BatchedEffect::Shader(shader) | BatchedEffect::BlurThenShader(_, shader) => {
                        ResolvedCompositeKind::Shader {
                            shader: Arc::clone(shader),
                            layer_pixel_rect: item.layer_pixel_rect(),
                            source_region: region,
                            source_logical_size: logical_size,
                            substrate_regions,
                            rounded_mask: item.rounded_mask,
                            alpha: item.alpha,
                        }
                    }
                };
                item.slot(CompositeSource {
                    texture: Rc::clone(source),
                    content: SourceContent::Transient,
                })
                .composite(kind)
            }),
    );
}

// `window` filled with a solid pixel source, replacing what it held.
pub(super) fn window_fill_composite(
    source: Rc<OffscreenTarget>,
    window: crate::frame::DeviceRect,
) -> ResolvedComposite {
    ResolvedComposite {
        z_index: 0,
        source,
        content: SourceContent::Transient,
        dest: window.tuple(),
        scissor: Some(window.tuple()),
        kind: ResolvedCompositeKind::Blit {
            alpha: 1.0,
            blend_mode: BlendMode::Src,
            rounded_mask: None,
            sample_mode: CompositeSampleMode::Nearest,
            source_viewport: None,
        },
    }
}
